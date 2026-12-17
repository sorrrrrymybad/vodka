#!/usr/bin/env bash
# Created by Sorrymybad
#
# Merges upstream (skuza-oss/vodka) into the current branch one release at a time, oldest
# first, then upstream main if it has moved past its last release. Small merges keep each
# conflict small, and git rerere replays a conflict resolved before (in an earlier attempt,
# or by `git rerere` from a merge that was aborted), so the same hunk is solved once.
#
#   scripts/merge-upstream.sh            merge everything not merged yet
#   scripts/merge-upstream.sh v0.7.6     merge up to and including v0.7.6 only
#
# On a conflict the script stops with the merge in progress: resolve the files, `git add`
# them, `git commit --no-edit`, and run the script again to go on with the next release.
#
# Where the custom branch touches upstream files (keep these when resolving):
#   - crates/larp-hle/src/modules/gameinput/mnk.rs: the `phone::` hooks and the RS/DpadUp
#     defaults (`RS = C`, `DpadUp = Up, Mouse3`); the code is in mnk/phone.rs.
#   - crates/larp-hle/src/native_actions.rs: the `wheel::` hooks; the code is in
#     native_actions/wheel.rs.
#   - crates/larp-hle/src/settings/menu.rs: the translation at the top of `fn wrap`.
#   - crates/larp-gpu/src/overlay.rs: `localized(panel)` at the top of `raster`.
#   - crates/larp-gpu/src/vendor.rs: the overlay's glyph tables (overlay/font/zh_*.rs) in the
#     files the vendor policy test skips.
#   - launcher/src-tauri/src/pcsetup.rs: SHADER_PACK_SHA256, while upstream's lags behind the
#     shader pack it publishes (v0.7.7 still pins v0.7.6's).
#   - launcher/src-tauri/src/process/environment.rs: VODKA_OVERLAY_LANG.
#   - launcher/src-tauri/src/bindings.rs: the RS/DpadUp defaults and their migration.
#   - launcher/src/controls.ts and launcher/src/locales/*.ts: Look Behind's description without
#     "(C or Middle Click)" (middle click opens the phone); a locale upstream adds needs it too.
#   - .github/workflows/windows-portable.yml: the build-custom.ps1 calls and the LF checkout.
#   - .github/workflows/check.yml: the LF checkout and the steps with upstream's shader pack.
# Keep upstream's shader files as they are, and SHADER_PACK_SHA256 (launcher pcsetup.rs) the
# fingerprint of the pack upstream publishes: custom packages ship upstream's shader pack
# (build-custom.ps1 -Part Shaders), which refuses a pack the pin does not match.
# After the merges, scripts/i18n-coverage.py lists translations whose English upstream
# changed, and build-custom.ps1 -Part Check whether upstream's build steps changed.
set -euo pipefail

UPSTREAM_URL=https://github.com/skuza-oss/vodka.git
repo=$(git rev-parse --show-toplevel)
cd "$repo"

if [[ -e "$(git rev-parse --git-path MERGE_HEAD)" ]]; then
    echo "A merge is in progress: resolve it and commit first (git status shows what is left)." >&2
    exit 1
fi
if [[ -n "$(git status --porcelain --untracked-files=no)" ]]; then
    echo "The working tree has uncommitted changes: commit or stash them first." >&2
    exit 1
fi

git config rerere.enabled true
git config rerere.autoupdate true
git remote get-url upstream >/dev/null 2>&1 || git remote add upstream "$UPSTREAM_URL"
git fetch --quiet --tags upstream main

stop=${1:-}
if [[ -n "$stop" ]] && ! git rev-parse --verify --quiet "$stop^{commit}" >/dev/null; then
    echo "Unknown upstream release '$stop'." >&2
    exit 1
fi

targets=()
while IFS= read -r tag; do
    git merge-base --is-ancestor "$tag" HEAD || targets+=("$tag")
    [[ "$tag" == "$stop" ]] && break
done < <(git tag --merged upstream/main --sort=v:refname --list 'v*')
if [[ -z "$stop" ]] && ! git merge-base --is-ancestor upstream/main HEAD; then
    # macOS's bash 3.2: no negative array index, and an empty array is unset under -u.
    last=
    if [[ ${#targets[@]} -gt 0 ]]; then last=${targets[${#targets[@]}-1]}; fi
    if [[ -z "$last" ]] || [[ "$(git rev-parse "$last^{commit}")" != "$(git rev-parse upstream/main)" ]]; then
        targets+=(upstream/main)
    fi
fi

if [[ ${#targets[@]} -eq 0 ]]; then
    echo "Already up to date with upstream."
else
    for target in "${targets[@]}"; do
        echo "== Merging $target ($(git rev-list --count HEAD.."$target") new commits)"
        if ! git merge --no-ff --no-edit -m "Merge upstream $target" "$target"; then
            # rerere.autoupdate stages files it resolved from an earlier resolution.
            left=$(git diff --name-only --diff-filter=U)
            if [[ -z "$left" ]]; then
                echo "rerere resolved every conflict from earlier resolutions; check them, then commit." >&2
            else
                echo >&2
                echo "Conflicts merging $target in:" >&2
                echo "$left" | sed 's/^/  /' >&2
            fi
            echo >&2
            echo "Resolve, git add, git commit --no-edit, then run this script again." >&2
            exit 1
        fi
    done
fi

echo
echo "== Translations"
python3 scripts/i18n-coverage.py || true
if command -v pwsh >/dev/null 2>&1; then
    echo
    echo "== Mirrored build steps"
    pwsh -NoProfile -File scripts/build-custom.ps1 -Part Check || true
fi
