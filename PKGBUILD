# Maintainer: maslokaputt <maslokaput@proton.me>
pkgname=rotium
pkgver=0.1.0
pkgrel=1
pkgdesc="Lightweight pixel-styled terminal music client powered by YouTube Music, yt-dlp, and mpv"
arch=('x86_64' 'aarch64')
url="https://github.com/maslokaputt/Rotium"
license=('MIT')
options=('!lto')
depends=('mpv' 'yt-dlp' 'ffmpeg' 'gcc-libs')
makedepends=('cargo')
source=("$pkgname-$pkgver.tar.gz::$url/archive/refs/tags/v$pkgver.tar.gz")
sha256sums=('bb3243dd09d311ed2993e51b0fc77ed343799a28294957db1c43ed1aec0ad7bf')

prepare() {
  cd "Rotium-$pkgver"
  export RUSTUP_TOOLCHAIN=stable
  cargo fetch --locked --target "$(rustc -vV | sed -n 's/host: //p')"
}

build() {
  cd "Rotium-$pkgver"
  export RUSTUP_TOOLCHAIN=stable
  export CARGO_TARGET_DIR=target
  cargo build --frozen --release --all-features
}

package() {
  cd "Rotium-$pkgver"
  install -Dm0755 -t "$pkgdir/usr/bin/" "target/release/$pkgname"
  install -Dm0644 LICENSE "$pkgdir/usr/share/licenses/$pkgname/LICENSE"
  install -Dm0644 README.md "$pkgdir/usr/share/doc/$pkgname/README.md"
}
