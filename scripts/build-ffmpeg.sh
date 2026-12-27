#!/usr/bin/env bash
# Build only the portable FFmpeg tool, with software H.264 and AAC encoding.
set -euo pipefail

destination="$(mkdir -p "$1" && cd "$1" && pwd)"
script="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)/$(basename "${BASH_SOURCE[0]}")"
jobs="${JOBS:-4}"
work="$(mktemp -d)"
trap 'rm -rf "$work"' EXIT
cd "$work"

fetch() {
    local filename="$1" digest="$2" url="$3"
    if [[ -n "${LAA_FFMPEG_SOURCES:-}" ]]; then
        cp "$LAA_FFMPEG_SOURCES/$filename" "$filename"
    else
        curl --fail --silent --show-error --location --proto '=https' --retry 3 "$url" -o "$filename"
    fi
    if command -v sha256sum >/dev/null; then
        printf '%s  %s\n' "$digest" "$filename" | sha256sum -c -
    else
        printf '%s  %s\n' "$digest" "$filename" | shasum -a 256 -c -
    fi
}

x264_commit=31e19f92f00c7003fa115047ce50978bc98c3a0d
fetch ffmpeg-9.1.tar.xz 1a4d394ae63d190a526cd052eb4415c156b5c5e2df37efab41a7de0b8fde2433 \
    https://ffmpeg.org/releases/ffmpeg-9.1.tar.xz
fetch x264.tar.gz d053c9d86988d6bc78237ca5205865c5ddf99c98ef4cd9927eec8f6d388f6dd9 \
    "https://codeload.github.com/mirror/x264/tar.gz/$x264_commit"
tar -xf ffmpeg-9.1.tar.xz
tar -xf x264.tar.gz

x264_options=()
ffmpeg_options=()
executable=ffmpeg
if [[ "${MSYSTEM:-}" == UCRT64 ]]; then
    executable=ffmpeg.exe
    ffmpeg_options+=(--extra-ldflags=-static)
fi
if [[ -n "${LAA_OSX_ARCH:-}" ]]; then
    export zig="${LAA_ZIG:-zig}" LAA_OSX_ARCH LAA_OSX_SDK
    export CC="$zig cc -target $LAA_OSX_ARCH-macos.14.0 -isysroot $LAA_OSX_SDK"
    export AR="$zig ar" RANLIB="$zig ranlib"
    cat > "$work/zig-macos-link" <<'LINK'
#!/usr/bin/env bash
args=()
for option in "$@"; do
    [[ "$option" == -Wl,-dynamic,-search_paths_first ]] || args+=("$option")
done
exec "$zig" cc -target "$LAA_OSX_ARCH-macos.14.0" -isysroot "$LAA_OSX_SDK" "${args[@]}"
LINK
    chmod +x "$work/zig-macos-link"
    x264_options+=(--host="$LAA_OSX_ARCH-apple-darwin")
    ffmpeg_options+=(--enable-cross-compile --disable-stripping --target-os=darwin --arch="$LAA_OSX_ARCH"
        --cc="$CC" --ld="$work/zig-macos-link" --ar="$AR" --ranlib="$RANLIB")
fi

cd "$work/x264-$x264_commit"
./configure --prefix="$work/codec" --enable-static --disable-cli --disable-asm --bit-depth=8 "${x264_options[@]}" ||
    { tail -n 40 config.log; exit 1; }
make -j"$jobs"
make install-lib-static

cd "$work/ffmpeg-9.1"
PKG_CONFIG_PATH="$work/codec/lib/pkgconfig" ./configure \
    --enable-gpl --enable-version3 --enable-libx264 --enable-static --disable-shared \
    --disable-autodetect --disable-network --disable-doc --disable-debug \
    --disable-ffplay --disable-ffprobe --disable-asm \
    --disable-encoders --enable-encoder=libx264,aac,rawvideo,pcm_f32le,wrapped_avframe \
    --pkg-config-flags=--static "${ffmpeg_options[@]}" ||
    { tail -n 40 ffbuild/config.log; exit 1; }
make -j"$jobs" "$executable"
install -m 755 "$executable" "$destination/$executable"
mkdir -p "$destination/source"
cp "$work/ffmpeg-9.1.tar.xz" "$work/x264.tar.gz" COPYING.GPLv3 "$destination/source/"
cp "$script" "$destination/source/build-ffmpeg.sh"
