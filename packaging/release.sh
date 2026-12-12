#!/usr/bin/env bash
# Releases a new version: sets it everywhere it is written down, runs the tests, commits,
# tags vX.Y.Z, pushes master and the tag, then waits for the Release workflow to publish
# the GitHub release (binaries, the signed APK, the relay image) and checks it.
#
# Usage: packaging/release.sh [--dry-run] [--skip-tests] X.Y.Z
#   --dry-run     make the commit and tag locally, show them, then undo both; push nothing
#   --skip-tests  don't run `cargo test` first
#
# Run it from master, or from a branch that fast-forwards origin/master: that commit is
# what gets released, and master is moved to it.
set -euo pipefail

dry_run=false
skip_tests=false
version=
for arg in "$@"; do
    case $arg in
        --dry-run) dry_run=true ;;
        --skip-tests) skip_tests=true ;;
        -h|--help) sed -n '2,11s/^# \{0,1\}//p' "$0"; exit 0 ;;
        -*) echo "Unknown option $arg" >&2; exit 2 ;;
        *) version=$arg ;;
    esac
done

fail() { echo "release: $*" >&2; exit 1; }
step() { printf '\n\033[1m==> %s\033[0m\n' "$*"; }

[[ $version =~ ^[0-9]+\.[0-9]+\.[0-9]+$ ]] || fail "give the version as X.Y.Z (see --help)"
tag=v$version
cd "$(git rev-parse --show-toplevel)"

for tool in git cargo gh; do
    command -v "$tool" >/dev/null || fail "needs $tool"
done

step "Checking the repository"
[ -z "$(git status --porcelain --untracked-files=no)" ] || fail "commit or stash your changes first"
git fetch --quiet --tags origin
git merge-base --is-ancestor origin/master HEAD \
    || fail "HEAD doesn't fast-forward origin/master: merge or rebase first"
git rev-parse -q --verify "refs/tags/$tag" >/dev/null && fail "$tag already exists"
current=$(awk -F'"' '$1 == "version = " { print $2; exit }' Cargo.toml)
[ "$current" != "$version" ] || fail "the version is already $version"
newest=$(printf '%s\n%s\n' "$current" "$version" | sort -V | tail -1)
[ "$newest" = "$version" ] || fail "$version is older than the current version $current"
$dry_run || gh auth status >/dev/null 2>&1 || fail "log in with 'gh auth login' first"
echo "Releasing $current → $version from $(git rev-parse --short HEAD)"

if ! $skip_tests; then
    step "Running the tests"
    TSUNDOKU_KEYRING=0 cargo test --quiet
fi

step "Setting the version to $version"
start=$(git rev-parse HEAD)
sed -i "0,/^version = \"$current\"/s//version = \"$version\"/" Cargo.toml
cargo update --workspace --quiet
sed -i -e "s/^pkgver=.*/pkgver=$version/" -e "s/^pkgrel=.*/pkgrel=1/" packaging/aur/PKGBUILD
metainfo=packaging/linux/nz.tsundoku.Tsundoku.metainfo.xml
sed -i "s|^\(\s*\)<releases>|&\n\1  <release version=\"$version\" date=\"$(date +%F)\"/>|" "$metainfo"
grep -q "<release version=\"$version\"" "$metainfo" || fail "couldn't add the release to $metainfo"
git --no-pager diff --stat

git commit --quiet -am "Version $version"
git tag -a "$tag" -m "Tsundoku $version"

if $dry_run; then
    step "Dry run: this is what would be pushed"
    git --no-pager log --oneline -1 "$tag"
    git --no-pager diff "$start" "$tag" -- Cargo.toml packaging
    git tag -d "$tag" >/dev/null
    git reset --quiet --hard "$start"
    echo "Undone; nothing was pushed."
    exit 0
fi

step "Pushing master and $tag"
git push --atomic origin HEAD:master "$tag"
if [ "$(git branch --show-current)" != master ]; then
    git branch -f master HEAD
fi

step "Waiting for the Release workflow"
run=
for _ in $(seq 30); do
    run=$(gh run list --workflow release.yml --branch "$tag" --limit 1 --json databaseId -q '.[0].databaseId')
    [ -n "$run" ] && break
    sleep 5
done
[ -n "$run" ] || fail "the Release workflow didn't start for $tag; check the Actions page"
gh run watch "$run" --exit-status --interval 30 >/dev/null \
    || fail "the Release workflow failed: gh run view $run --log-failed"

step "Checking the release"
assets=$(gh release view "$tag" --json assets -q '.assets[].name')
echo "$assets"
grep -qx "tsundoku-$version.apk" <<<"$assets" || fail "the release has no APK"
grep -qx SHA256SUMS <<<"$assets" || fail "the release has no SHA256SUMS"
echo
echo "Released: $(gh release view "$tag" --json url -q .url)"
