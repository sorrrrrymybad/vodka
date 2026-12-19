# Created by Sorrymybad
<#
.SYNOPSIS
Builds the VODKA custom portable package around upstream's scripts/build-release.ps1.
.DESCRIPTION
Upstream's build-release.ps1 stays as upstream ships it. This script adds what the custom
branch needs on top of it:

- Runtime / Launcher: compile one of the two programs, for a CI build that runs them in
  parallel jobs. Both get the same build ID, <commit12>-<RunId padded to 14 digits>, which
  stays the same when a failed job is retried. The build steps mirror upstream's; the script
  refuses to run if upstream's steps change, so that this copy is updated with them.
- Shaders: put the official release's shader pack (the shader-replace folder of upstream's
  vodka-win64.zip of this version, checked against its SHA256SUMS.txt) in target\shader-replace.
  The custom branch changes no shader source, and a DXC other than upstream's compiles them
  to other bytes; the launcher accepts one pack only (SHADER_PACK_SHA256, upstream's). With
  upstream's bytes, official and custom files can replace each other in an install and share
  their pipeline caches. Refuses if this commit's shader sources differ from upstream's tag.
- Package: Shaders, then hand both programs to upstream's build-release.ps1 -SkipBuild
  -SkipInstaller, which checks that they carry one build ID of this commit and packages them,
  then add the overlay font's license (Noto Sans CJK, SIL OFL 1.1) to the package and its
  checksum. Needs a checkout with LF line endings (git config core.autocrlf false), as
  upstream's: build-release.ps1 compares the packed shader metadata with the sources.
- All: Runtime, Launcher and Package in one go, for a local build.
- Check: only check that upstream's build steps are still the ones mirrored here (used by
  the scheduled upstream check, .github/workflows/upstream-check.yml).
.PARAMETER Part
Runtime, Launcher, Shaders, Package, All or Check.
.PARAMETER RunId
Numeric ID shared by the jobs of one CI run. Required for Runtime and Launcher. Defaults to
the current UTC time (yyyyMMddHHmmss) for All.
.PARAMETER TargetDir
Cargo output directory. Defaults to CARGO_TARGET_DIR, then the checkout's target directory.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('Runtime', 'Launcher', 'Shaders', 'Package', 'All', 'Check')]
    [string]$Part,
    [ValidatePattern('^[0-9]{1,14}$')]
    [string]$RunId,
    [string]$TargetDir = $env:CARGO_TARGET_DIR
)

$ErrorActionPreference = 'Stop'
Set-StrictMode -Version Latest

$repo = (Get-Item -LiteralPath (Join-Path $PSScriptRoot '..')).FullName
$upstream = Join-Path $PSScriptRoot 'build-release.ps1'
if (-not $TargetDir) { $TargetDir = Join-Path $repo 'target' }
$TargetDir = $ExecutionContext.SessionState.Path.GetUnresolvedProviderPathFromPSPath($TargetDir)
$launcherTargetDir = Join-Path $TargetDir 'launcher'
$launcherDir = Join-Path $repo 'launcher'
$targetTriple = 'x86_64-pc-windows-msvc'

if ($Part -eq 'All') {
    if (-not $RunId) { $RunId = (Get-Date).ToUniversalTime().ToString('yyyyMMddHHmmss') }
    foreach ($step in 'Runtime', 'Launcher', 'Package') {
        & $PSCommandPath -Part $step -RunId $RunId -TargetDir $TargetDir
    }
    return
}

# The build steps below copy upstream's. Stop as soon as upstream's change, rather than
# ship a custom build made differently from upstream's.
$mirrored = @(
    '$flags = @(''-C'', ''target-cpu=x86-64-v3'')'
    'RUSTFLAGS = $flags -join '' '''
    "CARGO_PROFILE_RELEASE_LTO = 'fat'"
    "CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '1'"
    'build --release --locked -p larp --target $targetTriple'
    "`$uiEnv = @{ COREPACK_ENABLE_AUTO_PIN = '0'; COREPACK_ENABLE_DOWNLOAD_PROMPT = '0'; CI = 'true' }"
    'install --frozen-lockfile'
    'run build'
)
$upstreamText = Get-Content -Raw -LiteralPath $upstream
foreach ($line in $mirrored) {
    if (-not $upstreamText.Contains($line)) {
        throw "Upstream's build-release.ps1 no longer has `"$line`". Update the mirrored steps in build-custom.ps1."
    }
}
if ($Part -eq 'Check') {
    Write-Host "Upstream's build-release.ps1 still has the $($mirrored.Count) mirrored build steps."
    return
}

# PowerShell 7 passes $null to SetEnvironmentVariable as "", which Cargo rejects for some
# variables: remove a variable explicitly instead.
function Set-ProcessVariable([string]$Name, $Value) {
    if ($null -eq $Value -or $Value -eq '') {
        Remove-Item -LiteralPath "Env:$Name" -ErrorAction SilentlyContinue
    } else {
        [Environment]::SetEnvironmentVariable($Name, [string]$Value, 'Process')
    }
}

function Invoke-Step([string]$Dir, [hashtable]$Env, [scriptblock]$Command) {
    $previous = @{}
    Push-Location -LiteralPath $Dir
    try {
        foreach ($name in $Env.Keys) {
            $previous[$name] = [Environment]::GetEnvironmentVariable($name, 'Process')
            Set-ProcessVariable $name $Env[$name]
        }
        # Cargo and pnpm write progress to stderr: judge them by the exit code. Clear the
        # previous one, so that a program that could not start fails the step.
        $ErrorActionPreference = 'Continue'
        $global:LASTEXITCODE = $null
        # A program that is not there ends only this statement in Windows PowerShell, which
        # would skip the checks below and go on with the next step: make it fail the step.
        try { & $Command } catch { throw "Build step in '$Dir' could not run: $_" }
        if ($null -eq $global:LASTEXITCODE) { throw "Build step in '$Dir' could not run." }
        if ($global:LASTEXITCODE -ne 0) { throw "Build step in '$Dir' failed with exit code $global:LASTEXITCODE." }
    } finally {
        Pop-Location
        foreach ($name in $previous.Keys) {
            Set-ProcessVariable $name $previous[$name]
        }
    }
}

function Find-Dxc {
    if ($env:DXC) { return (Get-Command -Name $env:DXC -CommandType Application).Source }
    $kits = Join-Path ${env:ProgramFiles(x86)} 'Windows Kits\10\bin'
    $found = Get-ChildItem -LiteralPath $kits -Directory -ErrorAction SilentlyContinue |
        Where-Object Name -Match '^\d+\.\d+(\.\d+){0,2}$' |
        Sort-Object { [version]$_.Name } -Descending |
        ForEach-Object { Join-Path $_.FullName 'x64\dxc.exe' } |
        Where-Object { Test-Path -LiteralPath $_ -PathType Leaf } |
        Select-Object -First 1
    if ($found) { return $found }
    $command = Get-Command -Name dxc.exe -CommandType Application -ErrorAction SilentlyContinue | Select-Object -First 1
    if ($command) { return $command.Source }
    throw 'DXC could not be found. Install the Windows SDK, or set DXC to dxc.exe.'
}

$upstreamRepo = 'skuza-oss/vodka'

# The launcher's version, which is upstream's: the release whose shader pack is shipped.
function Get-UpstreamVersion {
    $toml = Get-Content -Raw -LiteralPath (Join-Path $launcherDir 'src-tauri\Cargo.toml')
    if ($toml -cnotmatch '(?ms)^\[package\][^\[]*?^version\s*=\s*"(\d+\.\d+\.\d+)"\s*$') {
        throw 'Expected a plain x.y.z version in launcher/src-tauri/Cargo.toml.'
    }
    $Matches[1]
}

# The launcher's digest of a shader pack (pcsetup.rs, shader_fingerprint_with): SHA-256 over
# the members sorted by name, each its relative name, a NUL and the SHA-256 of its bytes.
function Get-PackFingerprint([string]$Dir, [string[]]$Names) {
    $sorted = [string[]]$Names.Clone()
    [Array]::Sort($sorted, [StringComparer]::Ordinal)
    $sha = [Security.Cryptography.SHA256]::Create()
    $pack = New-Object IO.MemoryStream
    foreach ($name in $sorted) {
        $bytes = [Text.Encoding]::UTF8.GetBytes($name)
        $pack.Write($bytes, 0, $bytes.Length)
        $pack.WriteByte(0)
        $digest = $sha.ComputeHash([IO.File]::ReadAllBytes((Join-Path $Dir $name)))
        $pack.Write($digest, 0, $digest.Length)
    }
    -join ($sha.ComputeHash($pack.ToArray()) | ForEach-Object { $_.ToString('x2') })
}

function Install-OfficialShaders {
    $version = Get-UpstreamVersion
    $tag = "v$version"

    # Upstream's bytes are right only for upstream's sources.
    $ref = 'refs/vodka/upstream-shaders'
    Invoke-Step $repo @{} { git fetch --quiet --no-tags --depth=1 "https://github.com/$upstreamRepo.git" "+refs/tags/${tag}:$ref" }
    & git -C $repo diff --quiet $ref HEAD -- shaders crates/larp-gpu/src/retired_shaders.rs
    if ($LASTEXITCODE -eq 1) {
        throw "This commit's shaders differ from upstream's ${tag}: its official shader pack does not fit them."
    }
    if ($LASTEXITCODE -ne 0) { throw "git diff against upstream's $tag failed with exit code $LASTEXITCODE." }

    $pin = Get-Content -Raw -LiteralPath (Join-Path $launcherDir 'src-tauri\src\pcsetup.rs')
    if ($pin -cnotmatch 'const SHADER_PACK_SHA256: &str = "([0-9a-f]{64})";') {
        throw 'SHADER_PACK_SHA256 not found in launcher/src-tauri/src/pcsetup.rs.'
    }
    $expected = $Matches[1]

    $download = Join-Path ([IO.Path]::GetTempPath()) ("vodka-official-$tag-" + [guid]::NewGuid().ToString('N'))
    New-Item -ItemType Directory -Path $download | Out-Null
    try {
        [Net.ServicePointManager]::SecurityProtocol = [Net.ServicePointManager]::SecurityProtocol -bor [Net.SecurityProtocolType]::Tls12
        $base = "https://github.com/$upstreamRepo/releases/download/$tag"
        $zip = Join-Path $download 'vodka-win64.zip'
        $sums = Join-Path $download 'SHA256SUMS.txt'
        $ProgressPreference = 'SilentlyContinue'
        Invoke-WebRequest -UseBasicParsing -Uri "$base/vodka-win64.zip" -OutFile $zip
        Invoke-WebRequest -UseBasicParsing -Uri "$base/SHA256SUMS.txt" -OutFile $sums
        $listed = @(Get-Content -LiteralPath $sums | Where-Object { $_ -match '^([0-9a-f]{64})  vodka-win64\.zip$' } | ForEach-Object { $Matches[1] })
        $actual = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
        if ($listed.Count -ne 1 -or $listed[0] -ne $actual) {
            throw "Upstream's $tag vodka-win64.zip does not match its SHA256SUMS.txt."
        }

        # build.rs and build-release.ps1 use target\shader-replace under the checkout.
        $out = Join-Path $repo 'target\shader-replace'
        if (Test-Path -LiteralPath $out) { Remove-Item -LiteralPath $out -Recurse -Force }
        New-Item -ItemType Directory -Path (Join-Path $out 'nvidia-od') -Force | Out-Null
        Add-Type -AssemblyName System.IO.Compression
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $names = New-Object Collections.Generic.List[string]
        $archive = [IO.Compression.ZipFile]::OpenRead($zip)
        try {
            foreach ($entry in $archive.Entries) {
                $name = $entry.FullName.Replace('\', '/')
                if ($name -notmatch '^shader-replace/((?:nvidia-od/)?[0-9a-f]{16}\.(?:compute|pixel|vertex|mesh)\.(?:dxil|views|interface|cbvs|srvs|tsrvs|tuavs))$') {
                    if ($name.StartsWith('shader-replace/') -and $entry.Length -gt 0) { throw "Unexpected '$name' in upstream's $tag pack." }
                    continue
                }
                $relative = $Matches[1]
                # Written now: build-release.ps1 refuses DXIL older than its sources.
                [IO.Compression.ZipFileExtensions]::ExtractToFile($entry, (Join-Path $out $relative), $true)
                (Get-Item -LiteralPath (Join-Path $out $relative)).LastWriteTimeUtc = [DateTime]::UtcNow
                $names.Add($relative)
            }
        } finally {
            $archive.Dispose()
        }

        # The metadata files are the sources themselves; CR LF apart, they must be the same.
        foreach ($name in $names) {
            if ($name.EndsWith('.dxil')) { continue }
            $source = Join-Path $repo "shaders\replace\$name"
            if (-not (Test-Path -LiteralPath $source -PathType Leaf)) { throw "Upstream's $tag pack has $name, which this checkout lacks." }
            $theirs = [IO.File]::ReadAllText((Join-Path $out $name))
            $ours = [IO.File]::ReadAllText($source)
            if ($theirs.Replace("`r`n", "`n") -cne $ours.Replace("`r`n", "`n")) { throw "shaders/replace/$name differs from upstream's $tag pack." }
        }

        $fingerprint = Get-PackFingerprint $out $names.ToArray()
        if ($fingerprint -ne $expected) {
            throw "Upstream's $tag shader pack has fingerprint $fingerprint, the launcher expects $expected (SHADER_PACK_SHA256)."
        }
        Write-Host "Installed upstream's $tag shader pack ($($names.Count) files, fingerprint $fingerprint) in $out"
    } finally {
        Remove-Item -LiteralPath $download -Recurse -Force -ErrorAction SilentlyContinue
    }
}

switch ($Part) {
    { $_ -in 'Runtime', 'Launcher' } {
        if (-not $RunId) { throw "-Part $Part requires -RunId." }
        $commit = (& git -C $repo rev-parse HEAD).Trim()
        $buildId = $commit.Substring(0, 12) + '-' + $RunId.PadLeft(14, '0')
    }
    'Runtime' {
        $dxc = Find-Dxc
        # Upstream's flags without its optional -Toolchain and -PgoProfdata: the default
        # toolchain, no profile.
        Invoke-Step $repo @{
            DXC = $dxc
            RUSTFLAGS = '-C target-cpu=x86-64-v3'
            CARGO_ENCODED_RUSTFLAGS = $null
            CARGO_TARGET_DIR = $TargetDir
            CARGO_PROFILE_RELEASE_LTO = 'fat'
            CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '1'
            VODKA_BUILD_ID = $buildId
        } { cargo build --release --locked -p larp --target $targetTriple }
        Write-Host "vodka.exe built with build ID $buildId"
    }
    'Launcher' {
        # @(...) keeps a one-item answer an array: $pnpm[0] must be 'pnpm', not 'p'.
        $pnpm = @(if (Get-Command pnpm -ErrorAction SilentlyContinue) { 'pnpm' } else { 'corepack'; 'pnpm' })
        $pnpmArgs = @($pnpm | Select-Object -Skip 1)
        if (-not (Get-Command $pnpm[0] -ErrorAction SilentlyContinue)) {
            throw 'The launcher build requires pnpm or Corepack on PATH.'
        }
        # Non-interactive, as upstream's: no Corepack prompt or pin, pnpm in CI mode.
        $uiEnv = @{ COREPACK_ENABLE_AUTO_PIN = '0'; COREPACK_ENABLE_DOWNLOAD_PROMPT = '0'; CI = 'true' }
        Invoke-Step $launcherDir $uiEnv { & $pnpm[0] @pnpmArgs install --frozen-lockfile }
        Invoke-Step $launcherDir $uiEnv { & $pnpm[0] @pnpmArgs run build }
        Invoke-Step (Join-Path $launcherDir 'src-tauri') @{
            RUSTFLAGS = $null
            CARGO_ENCODED_RUSTFLAGS = $null
            CARGO_TARGET_DIR = $launcherTargetDir
            VODKA_BUILD_ID = $buildId
        } { cargo build --release --locked }
        Write-Host "larp-launcher.exe built with build ID $buildId"
    }
    'Shaders' {
        Install-OfficialShaders
    }
    'Package' {
        Install-OfficialShaders
        $dist = Join-Path $repo 'dist'
        $package = 'vodka-win64'
        $licenseName = 'licenses/NotoSansCJK-OFL.txt'
        $license = Join-Path $repo 'third-party\noto-sans-cjk\COPYING'
        if (-not (Test-Path -LiteralPath $license -PathType Leaf)) { throw "Missing '$license'." }
        # Upstream's script accepts only its own files in an earlier release folder.
        $staleLicense = Join-Path $dist "$package\$licenseName"
        if (Test-Path -LiteralPath $staleLicense) { Remove-Item -LiteralPath $staleLicense }

        & $upstream -TargetDir $TargetDir -SkipBuild -SkipInstaller
        if (-not $?) { throw 'build-release.ps1 failed.' }

        $zipName = "$package.zip"
        $zip = Join-Path $dist $zipName
        Add-Type -AssemblyName System.IO.Compression
        Add-Type -AssemblyName System.IO.Compression.FileSystem
        $archive = [IO.Compression.ZipFile]::Open($zip, [IO.Compression.ZipArchiveMode]::Update)
        try {
            if ($archive.GetEntry($licenseName)) { throw "$zipName already has $licenseName." }
            [void][IO.Compression.ZipFileExtensions]::CreateEntryFromFile(
                $archive, $license, $licenseName, [IO.Compression.CompressionLevel]::Optimal)
        } finally {
            $archive.Dispose()
        }
        Copy-Item -LiteralPath $license -Destination (Join-Path $dist "$package\$licenseName")

        # The zip changed: replace its line in the checksums, keep any other.
        $sums = Join-Path $dist 'SHA256SUMS.txt'
        $hash = (Get-FileHash -Algorithm SHA256 -LiteralPath $zip).Hash.ToLowerInvariant()
        $lines = @(Get-Content -LiteralPath $sums | Where-Object { $_ -notmatch "  $([regex]::Escape($zipName))$" })
        Set-Content -LiteralPath $sums -Value (@("$hash  $zipName") + $lines) -Encoding ascii
        Write-Host "Packaged $zip with $licenseName"
    }
}
