#!/bin/sh
# Install or update Libscope from a GitHub release. See README for overrides.
set -eu

fail() {
    printf 'libscope: %s\n' "$*" >&2
    exit 1
}

download_binary() {
    curl -fsSL --retry 2 -o "$tmp/sums" "$base/SHA256SUMS" || fail "cannot download SHA256SUMS for $tag"
    expected=$(awk -v file="$archive" '$2 == file || $2 == "*" file { print $1 }' "$tmp/sums")
    [ -n "$expected" ] || fail "no checksum for $archive. Check the release assets or install from source with cargo install --locked --git https://github.com/$repo --tag $tag"
    case "$expected" in *[!0-9a-fA-F]*) fail "invalid or duplicate checksum for $archive" ;; esac
    [ "${#expected}" = 64 ] || fail "invalid checksum for $archive"
    curl -fsSL --retry 2 -o "$tmp/archive" "$base/$archive" || fail "cannot download $archive"
    if command -v sha256sum >/dev/null 2>&1; then
        digest=$(sha256sum < "$tmp/archive")
    elif command -v shasum >/dev/null 2>&1; then
        digest=$(shasum -a 256 < "$tmp/archive")
    else
        fail "install sha256sum or shasum to verify the archive"
    fi
    [ "${digest%% *}" = "$expected" ] || fail "checksum verification failed for $archive"

    tar -xzOf "$tmp/archive" "$stem/libscope" > "$stage" || fail "missing executable in $archive"
}

main() {
    repo=kharlamenkodev/libscope
    dest=${LIBSCOPE_INSTALL_DIR:-"$HOME/.local/bin"}
    api=${LIBSCOPE_RELEASE_API_URL:-"https://api.github.com/repos/$repo/releases/latest"}
    downloads=${LIBSCOPE_RELEASE_DOWNLOAD_BASE:-"https://github.com/$repo/releases/download"}
    case "$dest" in /*) ;; *) fail "LIBSCOPE_INSTALL_DIR must be an absolute path" ;; esac

    platform="$(uname -s)/$(uname -m)"
    case "$platform" in
        Linux/x86_64) target=x86_64-unknown-linux-gnu ;;
        Darwin/arm64|Darwin/aarch64) target=aarch64-apple-darwin ;;
        Darwin/x86_64) target=x86_64-apple-darwin ;;
        *) fail "unsupported platform: $platform" ;;
    esac
    for cmd in curl tar mktemp awk sed grep; do
        command -v "$cmd" >/dev/null 2>&1 || fail "missing required command: $cmd"
    done
    tmp=$(mktemp -d "${TMPDIR:-/tmp}/libscope.XXXXXXXX")
    stage=
    trap 'rm -rf "$tmp"; if [ -n "$stage" ]; then rm -f "$stage"; fi' EXIT
    trap 'exit 1' HUP INT TERM

    tag=${LIBSCOPE_VERSION:-}
    if [ -z "$tag" ]; then
        curl -fsSL --retry 2 -o "$tmp/release.json" "$api" || fail "cannot read latest release metadata"
        tag=$(sed -n 's/.*"tag_name"[[:space:]]*:[[:space:]]*"\([^"]*\)".*/\1/p' "$tmp/release.json")
    fi
    case "$tag" in ''|*[!v0-9.]*) fail "invalid release version: $tag" ;; esac
    printf '%s\n' "$tag" | grep -Eq '^v[0-9]+\.[0-9]+\.[0-9]+$' || fail "expected a tag such as v0.3.0"
    stem="libscope-$tag-$target"
    archive="$stem.tar.gz"
    base="$downloads/$tag"
    printf 'Installing Libscope %s for %s\n' "$tag" "$target"
    mkdir -p "$dest"
    [ ! -d "$dest/libscope" ] || fail "$dest/libscope is a directory"
    stage=$(mktemp "$dest/.libscope.XXXXXXXX")
    case "${LIBSCOPE_FROM_SOURCE:-0}" in
        0) download_binary ;;
        1)
            command -v cargo >/dev/null 2>&1 || fail "a source build requires Rust and Cargo"
            cargo install --locked --git "https://github.com/$repo" --tag "$tag" --root "$tmp/source" libscope
            cat "$tmp/source/bin/libscope" > "$stage"
            ;;
        *) fail "LIBSCOPE_FROM_SOURCE must be 0 or 1" ;;
    esac
    [ -s "$stage" ] || fail "empty executable in $archive"
    chmod 755 "$stage"
    version=$("$stage" --version) || fail "cannot run the downloaded binary on $platform"
    [ "$version" = "libscope ${tag#v}" ] || fail "unexpected binary version: $version"
    mv -f "$stage" "$dest/libscope"
    stage=
    printf 'Installed %s in %s\n' "$version" "$dest"
    case ":${PATH:-}:" in
        *":$dest:"*) ;;
        *)
            quoted=$(printf '%s' "$dest" | sed "s/'/'\\\\''/g")
            printf "Add to your shell profile: export PATH='%s':\"\$PATH\"\n" "$quoted" ;;
    esac
    printf 'Run libscope --help to get started. Re-run the installer to update.\n'
}

main "$@"
