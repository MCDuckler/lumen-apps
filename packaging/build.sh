#!/bin/bash
# Builds Photoshopper3000 and packs it: an AppImage, and a tar.zst with the same files for
# distribution packages. Run it on the oldest system it should work on (CI: Ubuntu 24.04).
#   packaging/build.sh OUT_DIR [LOOKS_PACK]
# LOOKS_PACK: film-looks.tar.zst, the RawTherapee film simulation LUTs (see NOTICE.md).
set -euo pipefail
here="$(cd "$(dirname "$0")/.." && pwd)"
out="$(mkdir -p "$1" && cd "$1" && pwd)"; looks="${2:-}"
target="${CARGO_TARGET_DIR:-$here/target}"
version="$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/photos/Cargo.toml" | head -1)"
runtime_url=https://github.com/AppImage/type2-runtime/releases/download/20251108/runtime-x86_64
runtime_sum=2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d

(cd "$here" && cargo build --release -p lumen-photos -p photoshopper-engine)

app="$(mktemp -d)/Photoshopper3000.AppDir"
install -Dm755 "$target/release/lumen-photos" "$app/usr/bin/photoshopper3000"
install -Dm755 "$target/release/photoshopper-engine" "$app/usr/bin/photoshopper-engine"
strip "$app"/usr/bin/*
share="$app/usr/share"
mkdir -p "$share/photoshopper3000"
cp -r "$here"/data/looks/* "$share/photoshopper3000/"
[ -z "$looks" ] || tar --zstd -xf "$looks" -C "$share/photoshopper3000/luts"
install -Dm644 "$here/data/icons/dev.lumen.Photos.svg" "$share/icons/hicolor/scalable/apps/dev.lumen.Photos.svg"
sed 's|@BIN@/lumen-photos|photoshopper3000|' "$here/data/dev.lumen.Photos.desktop" | install -Dm644 /dev/stdin "$share/applications/dev.lumen.Photos.desktop"
install -Dm644 "$here/LICENSE" "$share/licenses/photoshopper3000/LICENSE"
install -Dm644 "$here/NOTICE.md" "$share/licenses/photoshopper3000/NOTICE.md"
tar --zstd --owner=0 --group=0 -cf "$out/photoshopper3000-$version-x86_64.tar.zst" -C "$app" usr

# From here on only the AppImage: libraries a desktop may not have, found through RUNPATH so
# that programs started from the app (ffmpeg, the file manager) keep using the system's.
mkdir -p "$app/usr/lib"
for bin in "$app"/usr/bin/*; do
    ldd "$bin" | awk '$3 ~ /^\// {print $3}' | while read -r lib; do
        case "$(basename "$lib")" in
            libc.so*|libm.so*|libdl.so*|libpthread.so*|librt.so*|libresolv.so*|libgcc_s.so*|libstdc++.so*|libfontconfig*|libfreetype*|libexpat*|libwayland-*|libvulkan*|libGL*|libdrm*) ;;
            *) [ -e "$app/usr/lib/$(basename "$lib")" ] || cp -L "$lib" "$app/usr/lib/" ;;
        esac
    done
    patchelf --set-rpath '$ORIGIN/../lib' "$bin"
done
for lib in "$app"/usr/lib/*; do patchelf --set-rpath '$ORIGIN' "$lib"; done
for db in /var/lib/lensfun-updates/version_1 /usr/share/lensfun/version_1; do [ ! -d "$db" ] || break; done
mkdir -p "$share/lensfun" && cp -rL "$db" "$share/lensfun/version_1"
for p in libraw liblensfun liblcms2 libgomp libglib2 libpcre2 libjpeg libxkbcommon libxcb libxau libxdmcp zlib1g; do
    for f in /usr/share/doc/$p*/copyright; do [ -e "$f" ] && install -Dm644 "$f" "$share/licenses/$(basename "$(dirname "$f")")/copyright"; done
done
cat > "$app/AppRun" <<'RUN'
#!/bin/sh
here="$(dirname "$(readlink -f "$0")")"
if [ "$1" = --engine ]; then shift; exec "$here/usr/bin/photoshopper-engine" "$@"; fi
exec "$here/usr/bin/photoshopper3000" "$@"
RUN
chmod +x "$app/AppRun"
cp "$share/applications/dev.lumen.Photos.desktop" "$share/icons/hicolor/scalable/apps/dev.lumen.Photos.svg" "$app/"
ln -s dev.lumen.Photos.svg "$app/.DirIcon"

tmp="$(mktemp -d)"
curl -sfL "$runtime_url" -o "$tmp/runtime"
echo "$runtime_sum  $tmp/runtime" | sha256sum -c --quiet
mksquashfs "$app" "$tmp/fs" -root-owned -noappend -comp zstd -Xcompression-level 19 -quiet -no-progress
image="$out/Photoshopper3000-$version-x86_64.AppImage"
cat "$tmp/runtime" "$tmp/fs" > "$image" && chmod +x "$image"
ls -la "$out"
