#!/bin/sh
# Offline installer tests. Stub only platform detection and the released binary.
set -eu
cd "$(dirname "$0")/.."
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
export HOME="$work/home" LIBSCOPE_RELEASE_API_URL="file://$work/latest"
export LIBSCOPE_RELEASE_DOWNLOAD_BASE="file://$work/releases"
unset LIBSCOPE_VERSION LIBSCOPE_INSTALL_DIR LIBSCOPE_FROM_SOURCE
mkdir -p "$work/bin" "$HOME"
cat > "$work/bin/uname" <<'SH'
#!/bin/sh
case "$1" in
    -s) echo "$OS" ;;
    -m) echo "$ARCH" ;;
esac
SH
chmod +x "$work/bin/uname"
export PATH="$work/bin:$PATH"
make_release() {
    tag=$1
    stem=libscope-$tag-$target
    dir="$work/releases/$tag"
    archive="$stem.tar.gz"
    mkdir -p "$dir/$stem"
    printf '{"tag_name":"%s"}\n' "$tag" > "$work/latest"
    printf '#!/bin/sh\necho "libscope %s"\n' "${2:-${tag#v}}" > "$dir/$stem/libscope"
    (cd "$dir" && tar -czf "$archive" "$stem" && shasum -a 256 "$archive" > SHA256SUMS)
}
reject() {
    if sh install.sh >"$work/log" 2>&1; then echo "unexpected success: $1" >&2; exit 1; fi
    grep -F "$1" "$work/log" || { cat "$work/log"; exit 1; }
    test "$("$HOME/.local/bin/libscope" --version)" = "libscope 0.3.0"
}

export OS=Linux ARCH=x86_64
target=x86_64-unknown-linux-gnu
make_release v0.2.0
sh install.sh
test "$("$HOME/.local/bin/libscope" --version)" = "libscope 0.2.0"
make_release v0.3.0
sh install.sh
LIBSCOPE_INSTALL_DIR="$HOME/bin with spaces" LIBSCOPE_VERSION=v0.2.0 sh install.sh
test "$("$HOME/bin with spaces/libscope" --version)" = "libscope 0.2.0"
make_release v0.4.0
printf 'corrupt' >> "$dir/$archive"
reject 'checksum verification failed'
make_release v0.4.0 0.3.9
reject 'unexpected binary version'
: > "$dir/SHA256SUMS"
reject 'no checksum'
make_release v0.4.0
(cd "$dir" && tar -czf "$archive" SHA256SUMS && shasum -a 256 "$archive" > SHA256SUMS)
reject 'missing executable'
echo '{}' > "$work/latest"
reject 'invalid release version'
ARCH=riscv64
reject 'unsupported platform'
OS=Darwin
for ARCH in arm64 x86_64; do
    case "$ARCH" in
        arm64) target=aarch64-apple-darwin ;;
        x86_64) target=x86_64-apple-darwin ;;
    esac
    make_release v0.3.0
    LIBSCOPE_INSTALL_DIR="$HOME/$ARCH" sh install.sh
    test "$("$HOME/$ARCH/libscope" --version)" = "libscope 0.3.0"
done
test -z "$(find "$HOME" -name '.libscope.*' -print)"
echo 'Installer checks passed'
