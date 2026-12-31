#!/usr/bin/env bash
# Builds gitgui-<version>-x86_64.AppImage in target/appimage.
#
# The result needs a C library at least as new as the one it is built with, so
# releases are built on an old Ubuntu. Needs patchelf, curl and file.
set -euo pipefail
cd "$(dirname "$0")/.."

out=target/appimage
dir=$out/AppDir
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -1)
name=gitgui-$version-x86_64.AppImage

cargo build --release --locked

rm -rf "$dir"
install -Dm755 target/release/gitgui "$dir/usr/bin/gitgui"
strip "$dir/usr/bin/gitgui"
install -Dm644 packaging/gitgui.desktop "$dir/usr/share/applications/gitgui.desktop"
install -Dm644 packaging/gitgui.svg "$dir/usr/share/icons/hicolor/scalable/apps/gitgui.svg"
install -Dm644 packaging/gitgui.png "$dir/usr/share/icons/hicolor/256x256/apps/gitgui.png"
install -Dm644 -t "$dir/usr/share/doc/gitgui" LICENSE assets/fonts/*LICENSE*
ln -s usr/bin/gitgui "$dir/AppRun"
ln -s usr/share/applications/gitgui.desktop "$dir/gitgui.desktop"
ln -s usr/share/icons/hicolor/256x256/apps/gitgui.png "$dir/gitgui.png"
ln -s gitgui.png "$dir/.DirIcon"

# Not every desktop has these. The rest (libxcb, graphics drivers, fontconfig)
# must come from the system. They are found through the program's own search
# path, not LD_LIBRARY_PATH, which git and its hooks would inherit.
for lib in libxkbcommon.so.0 libxkbcommon-x11.so.0 libxcb-xkb.so.1; do
    path=$(ldd target/release/gitgui | awk -v lib="$lib" '$1 == lib { print $3 }')
    install -Dm644 "$path" "$dir/usr/lib/$lib"
    # shellcheck disable=SC2016 # the loader reads $ORIGIN, not the shell
    patchelf --set-rpath '$ORIGIN' "$dir/usr/lib/$lib"
done
# shellcheck disable=SC2016
patchelf --set-rpath '$ORIGIN/../lib' "$dir/usr/bin/gitgui"
if ldd "$dir/usr/bin/gitgui" | grep 'not found'; then
    echo "The packaged program can't find these libraries." >&2
    exit 1
fi

# Fixed versions, checked, because they end up in or build what people run.
fetch() {
    [ -f "$3" ] || curl -sSfL --retry 3 -o "$3" "https://github.com/AppImage/$1"
    echo "$2  $3" | sha256sum -c --quiet
}
fetch appimagetool/releases/download/1.9.1/appimagetool-x86_64.AppImage \
    ed4ce84f0d9caff66f50bcca6ff6f35aae54ce8135408b3fa33abfc3cb384eb0 "$out/appimagetool"
fetch type2-runtime/releases/download/20251108/runtime-x86_64 \
    2fca8b443c92510f1483a883f60061ad09b46b978b2631c807cd873a47ec260d "$out/runtime"
chmod +x "$out/appimagetool"
ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$out/appimagetool" --no-appstream \
    --runtime-file "$out/runtime" "$dir" "$out/$name"
echo "$out/$name"
