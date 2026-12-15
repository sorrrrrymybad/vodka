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
- Package: hand both programs to upstream's build-release.ps1 -SkipBuild -SkipInstaller,
  which checks that they carry one build ID of this commit and packages them, then add the
  overlay font's license (Noto Sans CJK, SIL OFL 1.1) to the package and its checksum.
- All: all three in one go, for a local build.
- Check: only check that upstream's build steps are still the ones mirrored here (used by
  the scheduled upstream check, .github/workflows/upstream-check.yml).
.PARAMETER Part
Runtime, Launcher, Package, All or Check.
.PARAMETER RunId
Numeric ID shared by the jobs of one CI run. Required for Runtime and Launcher. Defaults to
the current UTC time (yyyyMMddHHmmss) for All.
.PARAMETER TargetDir
Cargo output directory. Defaults to CARGO_TARGET_DIR, then the checkout's target directory.
#>
[CmdletBinding()]
param(
    [Parameter(Mandatory)]
    [ValidateSet('Runtime', 'Launcher', 'Package', 'All', 'Check')]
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
    "RUSTFLAGS = '-C target-cpu=x86-64-v3'"
    "CARGO_PROFILE_RELEASE_LTO = 'fat'"
    "CARGO_PROFILE_RELEASE_CODEGEN_UNITS = '1'"
    'cargo build --release --locked -p larp --target $targetTriple'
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

switch ($Part) {
    { $_ -in 'Runtime', 'Launcher' } {
        if (-not $RunId) { throw "-Part $Part requires -RunId." }
        $commit = (& git -C $repo rev-parse HEAD).Trim()
        $buildId = $commit.Substring(0, 12) + '-' + $RunId.PadLeft(14, '0')
    }
    'Runtime' {
        $dxc = Find-Dxc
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
        Invoke-Step $launcherDir @{ COREPACK_ENABLE_AUTO_PIN = '0' } { & $pnpm[0] @pnpmArgs install --frozen-lockfile }
        Invoke-Step $launcherDir @{ COREPACK_ENABLE_AUTO_PIN = '0' } { & $pnpm[0] @pnpmArgs run build }
        Invoke-Step (Join-Path $launcherDir 'src-tauri') @{
            RUSTFLAGS = $null
            CARGO_ENCODED_RUSTFLAGS = $null
            CARGO_TARGET_DIR = $launcherTargetDir
            VODKA_BUILD_ID = $buildId
        } { cargo build --release --locked }
        Write-Host "larp-launcher.exe built with build ID $buildId"
    }
    'Package' {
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
