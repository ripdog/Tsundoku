# Builds the Tsundoku packages from this working tree, without downloading a release:
# `makepkg` here. The AUR package is packaging/aur/PKGBUILD; this file reuses it and
# changes only where the source comes from and the version.

source "$startdir/packaging/aur/PKGBUILD"

pkgver="$(awk -F'"' '$1 == "version = " { print $2; exit }' "$startdir/Cargo.toml")"
source=()
sha256sums=()

_tree() {
    echo "$startdir"
}
