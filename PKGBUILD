# Maintainer: ripdog <ripdog@users.noreply.github.com>
#
# Builds the Tsundoku packages from this working tree, in place: run `makepkg -si` here.
# Nothing is downloaded or copied; cargo builds into ./target, as a normal release build
# would, so uncommitted changes are included. The AUR package, which builds a release tag,
# is packaging/aur/PKGBUILD; keep the package_*() functions of both files in step.

pkgbase=tsundoku
pkgname=(tsundoku tsundoku-desktop tsundoku-relay)
# The workspace version, read in plain bash (namcap has no awk).
while IFS= read -r _line; do
    if [[ $_line =~ ^version\ =\ \"([^\"]+)\" ]]; then
        pkgver=${BASH_REMATCH[1]}
        break
    fi
done < Cargo.toml
pkgrel=1
pkgdesc="Japanese and Korean web novel downloader and translator"
arch=('x86_64' 'aarch64')
url="https://github.com/ripdog/Tsundoku"
license=('GPL-3.0-or-later')
makedepends=('cargo' 'cmake' 'clang' 'qt6-base' 'qt6-declarative' 'kirigami')
source=()
sha256sums=()

_cargo_env() {
    cd "$startdir"
    export RUSTUP_TOOLCHAIN=stable
    # Absolute: cxx-qt's build script resolves it from the crate's own folder.
    export CARGO_TARGET_DIR="$startdir/target"
    # makepkg's flags break aws-lc-sys's build.
    unset CFLAGS CXXFLAGS LDFLAGS
    # Keep the checkout's path out of cxx-qt's C++ (an assert message).
    export CXXFLAGS="-ffile-prefix-map=$startdir=."
}

prepare() {
    _cargo_env
    cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
    _cargo_env
    cargo build --frozen --release -p tsundoku-cli -p tsundoku-relay -p tsundoku-desktop
}

check() {
    _cargo_env
    # Keep the tests away from the system keyring.
    export TSUNDOKU_KEYRING=0
    cargo test --frozen --release --workspace
}

package_tsundoku() {
    pkgdesc="Japanese and Korean web novel downloader and translator (command line)"
    depends=('glibc' 'libgcc')
    cd "$startdir"
    install -Dm755 target/release/tsundoku "$pkgdir/usr/bin/tsundoku"
    local shell
    for shell in bash fish zsh; do
        target/release/tsundoku --generate-completions "$shell" > "$srcdir/completion.$shell"
    done
    install -Dm644 "$srcdir/completion.bash" "$pkgdir/usr/share/bash-completion/completions/tsundoku"
    install -Dm644 "$srcdir/completion.fish" "$pkgdir/usr/share/fish/vendor_completions.d/tsundoku.fish"
    install -Dm644 "$srcdir/completion.zsh" "$pkgdir/usr/share/zsh/site-functions/_tsundoku"
    install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}

package_tsundoku-desktop() {
    pkgdesc="Reader and translation job manager for Tsundoku (Qt/Kirigami)"
    depends=('glibc' 'libgcc' 'libstdc++' 'hicolor-icon-theme' 'qt6-base' 'qt6-declarative' 'kirigami')
    optdepends=('qqc2-desktop-style: native look outside Plasma')
    cd "$startdir"
    install -Dm755 target/release/tsundoku-desktop "$pkgdir/usr/bin/tsundoku-desktop"
    install -Dm644 packaging/linux/nz.tsundoku.Tsundoku.desktop \
        "$pkgdir/usr/share/applications/nz.tsundoku.Tsundoku.desktop"
    install -Dm644 packaging/linux/nz.tsundoku.Tsundoku.svg \
        "$pkgdir/usr/share/icons/hicolor/scalable/apps/nz.tsundoku.Tsundoku.svg"
    install -Dm644 packaging/linux/nz.tsundoku.Tsundoku.metainfo.xml \
        "$pkgdir/usr/share/metainfo/nz.tsundoku.Tsundoku.metainfo.xml"
    install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}

package_tsundoku-relay() {
    pkgdesc="Sync relay for Tsundoku: stores and forwards end-to-end encrypted data"
    depends=('glibc' 'libgcc')
    cd "$startdir"
    install -Dm755 target/release/tsundoku-relay "$pkgdir/usr/bin/tsundoku-relay"
    install -Dm644 packaging/linux/tsundoku-relay.service \
        "$pkgdir/usr/lib/systemd/system/tsundoku-relay.service"
    install -Dm644 packaging/linux/tsundoku-relay.sysusers \
        "$pkgdir/usr/lib/sysusers.d/tsundoku-relay.conf"
    install -Dm644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
}
