#!/bin/sh
# Build an AppImage for initialxy-text.
#
# Assembles an AppDir from a release build plus the shared-library
# closure found via ldd, then packs it with appimagetool (downloaded
# on first use and cached under dist/.tools/). No FUSE is needed:
# appimagetool is run with --appimage-extract-and-run.
#
# Usage: ./packaging/build-appimage.sh   (or: make appimage)
# Env overrides:
#   APPIMAGETOOL  path to an existing appimagetool (default: PATH, else download)
#   PATCHELF      path to an existing patchelf (default: PATH, else download)
#   SKIP_SMOKE_TEST=1  skip the headless launch check
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

ARCH="${ARCH:-$(uname -m)}"
VERSION="$(awk '/^\[package\]/{f=1} f && /^version *=/{gsub(/[" ]/,"",$3); print $3; exit}' Cargo.toml)"
[ -n "$VERSION" ] || { echo "error: could not read version from Cargo.toml" >&2; exit 1; }

DIST="$ROOT/dist"
TOOLS="$DIST/.tools"
APPDIR="$DIST/AppDir"
OUT="$DIST/initialxy-text-${VERSION}-${ARCH}.AppImage"
mkdir -p "$TOOLS"

die() { echo "error: $*" >&2; exit 1; }
command -v cargo >/dev/null || die "cargo not found"
command -v curl >/dev/null || die "curl not found (needed to fetch appimagetool/patchelf)"

# --- Tool bootstrap (PATH first, then cached download) -------------------
if [ -n "${APPIMAGETOOL:-}" ]; then
    [ -x "$APPIMAGETOOL" ] || die "APPIMAGETOOL=$APPIMAGETOOL is not executable"
elif command -v appimagetool >/dev/null 2>&1; then
    APPIMAGETOOL="$(command -v appimagetool)"
else
    APPIMAGETOOL="$TOOLS/appimagetool-${ARCH}.AppImage"
    if [ ! -x "$APPIMAGETOOL" ]; then
        echo "Fetching appimagetool ..."
        curl -fsSL -o "$APPIMAGETOOL" \
            "https://github.com/AppImage/AppImageKit/releases/download/continuous/appimagetool-${ARCH}.AppImage" \
            || die "appimagetool download failed"
        chmod +x "$APPIMAGETOOL"
    fi
fi

if [ -n "${PATCHELF:-}" ]; then
    [ -x "$PATCHELF" ] || die "PATCHELF=$PATCHELF is not executable"
elif command -v patchelf >/dev/null 2>&1; then
    PATCHELF="$(command -v patchelf)"
else
    PATCHELF="$TOOLS/patchelf"
    if [ ! -x "$PATCHELF" ]; then
        echo "Fetching patchelf ..."
        tmp="$TOOLS/.patchelf-$$"; mkdir -p "$tmp"
        curl -fsSL -o "$tmp/patchelf.tar.gz" \
            "https://github.com/NixOS/patchelf/releases/download/0.19.3/patchelf-0.19.3-${ARCH}.tar.gz" \
            || die "patchelf download failed"
        tar -xzf "$tmp/patchelf.tar.gz" -C "$tmp" --strip-components=1 \
            --wildcards '*/bin/patchelf' || die "patchelf extract failed"
        mv "$tmp/bin/patchelf" "$PATCHELF"
        rm -rf "$tmp"
    fi
fi

# --- Build ---------------------------------------------------------------
cargo build --release

# --- Assemble AppDir -----------------------------------------------------
rm -rf "$APPDIR"
mkdir -p "$APPDIR/usr/bin" "$APPDIR/usr/lib" "$APPDIR/usr/share/applications" \
         "$APPDIR/usr/share/icons/hicolor/512x512/apps"

cp "$ROOT/target/release/initialxy-text" "$APPDIR/usr/bin/initialxy-text"
cp packaging/AppRun "$APPDIR/AppRun"
chmod +x "$APPDIR/AppRun"
cp packaging/org.initialxy.Text.desktop "$APPDIR/"
cp packaging/org.initialxy.Text.desktop "$APPDIR/usr/share/applications/"
cp assets/icon.svg "$APPDIR/usr/share/icons/hicolor/512x512/apps/org.initialxy.Text.svg"
if command -v rsvg-convert >/dev/null 2>&1; then
    rsvg-convert -w 512 -h 512 assets/icon.svg \
        -o "$APPDIR/org.initialxy.Text.png"
    cp "$APPDIR/org.initialxy.Text.png" \
       "$APPDIR/usr/share/icons/hicolor/512x512/apps/org.initialxy.Text.png"
else
    cp assets/icon.svg "$APPDIR/org.initialxy.Text.svg"
    echo "note: rsvg-convert not found; shipping SVG icon only" >&2
fi

if command -v desktop-file-validate >/dev/null 2>&1; then
    desktop-file-validate packaging/org.initialxy.Text.desktop
fi

# Bundle a shared library into usr/lib, then record its own deps.
# Skips the dynamic loader and anything already bundled.
bundled() {
    [ -f "$APPDIR/usr/lib/$(basename "$1")" ]
}
bundle_lib() {
    [ -f "$1" ] || return 0
    bundled "$1" && return 0
    case "$1" in
        */ld-linux*.so.*|*/ld-*.so.*) return 0 ;;
    esac
    cp -L "$1" "$APPDIR/usr/lib/$(basename "$1")"
    bundle_deps "$1"
}
bundle_deps() {
    # ldd output: "libfoo.so.1 => /path/libfoo.so.1 (0x...)"; also handle
    # "statically linked" and "not a dynamic executable".
    ldd "$1" 2>/dev/null | while read -r _ _ path _; do
        case "$path" in
            /*.so|/*.so.*) bundle_lib "$path" ;;
        esac
    done
}
bundle_deps "$APPDIR/usr/bin/initialxy-text"

# Runtime data GTK/GLib look up by absolute path on a normal install.
# Copy the directories; regenerate the caches that embed host paths.
[ -d /usr/share/gtk-4.0 ] && cp -a /usr/share/gtk-4.0 "$APPDIR/usr/share/"
mkdir -p "$APPDIR/usr/share/glib-2.0"
[ -d /usr/share/glib-2.0/schemas ] && cp -a /usr/share/glib-2.0/schemas "$APPDIR/usr/share/glib-2.0/"
if command -v glib-compile-schemas >/dev/null 2>&1; then
    glib-compile-schemas "$APPDIR/usr/share/glib-2.0/schemas"
fi
for theme in Adwaita hicolor; do
    [ -d "/usr/share/icons/$theme" ] && cp -a "/usr/share/icons/$theme" "$APPDIR/usr/share/icons/"
done
[ -d /usr/lib/gio/modules ] && cp -a /usr/lib/gio/modules "$APPDIR/usr/lib/"
[ -d /usr/lib/gtk-4.0 ] && cp -a /usr/lib/gtk-4.0 "$APPDIR/usr/lib/"
[ -d /usr/lib/gdk-pixbuf-2.0 ] && cp -a /usr/lib/gdk-pixbuf-2.0 "$APPDIR/usr/lib/"
# Second pass: deps of the plugin modules themselves (gio, pixbuf, im).
for mod in "$APPDIR"/usr/lib/gio/modules/*.so \
           "$APPDIR"/usr/lib/gdk-pixbuf-2.0/*/loaders/*.so \
           "$APPDIR"/usr/lib/gtk-4.0/*/immodules/*.so; do
    [ -f "$mod" ] && bundle_deps "$mod"
done
if command -v gio-querymodules >/dev/null 2>&1; then
    gio-querymodules "$APPDIR/usr/lib/gio/modules" || rm -f "$APPDIR/usr/lib/gio/modules/giomodule.cache"
else
    rm -f "$APPDIR/usr/lib/gio/modules/giomodule.cache"
fi
LOADERS_DIR="$(find "$APPDIR/usr/lib/gdk-pixbuf-2.0" -type d -name loaders 2>/dev/null | head -n 1)"
if [ -n "$LOADERS_DIR" ] && command -v gdk-pixbuf-query-loaders >/dev/null 2>&1; then
    gdk-pixbuf-query-loaders > "$LOADERS_DIR/loaders.cache" || rm -f "$LOADERS_DIR/loaders.cache"
else
    rm -f "$APPDIR"/usr/lib/gdk-pixbuf-2.0/*/loaders/loaders.cache
fi
# immodules.cache embeds host paths; GTK scans the directory without it.
rm -f "$APPDIR"/usr/lib/gtk-4.0/*/immodules/immodules.cache

# Enchant providers are dlopen'ed, so they are not in the binary's ldd
# closure. Bundle the Hunspell provider used for the required en_US check,
# plus its own shared-library dependencies.
ENCHANT_PROVIDER=""
for dir in /usr/lib/enchant-2 /usr/lib64/enchant-2; do
    [ -f "$dir/enchant_hunspell.so" ] || continue
    ENCHANT_PROVIDER="$dir/enchant_hunspell.so"
    break
done
[ -n "$ENCHANT_PROVIDER" ] || die "Enchant Hunspell provider not found"
mkdir -p "$APPDIR/usr/lib/enchant-2"
cp -L "$ENCHANT_PROVIDER" "$APPDIR/usr/lib/enchant-2/enchant_hunspell.so"
bundle_deps "$ENCHANT_PROVIDER"

# Hunspell looks below each XDG data directory. AppRun points it at the
# bundled usr/share, so ship the exact dictionary rather than relying on
# host paths. Keep the ordering deterministic when only Hunspell is present.
DICTIONARY_DIR=""
for dir in /usr/share/hunspell /usr/share/myspell/dicts /usr/share/myspell; do
    if [ -f "$dir/en_US.aff" ] && [ -f "$dir/en_US.dic" ]; then
        DICTIONARY_DIR="$dir"
        break
    fi
done
[ -n "$DICTIONARY_DIR" ] || die "en_US Hunspell dictionary not found"
mkdir -p "$APPDIR/usr/share/hunspell" "$APPDIR/usr/share/enchant-2"
cp -L "$DICTIONARY_DIR/en_US.aff" "$APPDIR/usr/share/hunspell/en_US.aff"
cp -L "$DICTIONARY_DIR/en_US.dic" "$APPDIR/usr/share/hunspell/en_US.dic"
cat > "$APPDIR/usr/share/enchant-2/enchant.ordering" <<'EOF'
en_US:hunspell
*:hunspell
EOF

# Prefer bundled libraries over the host's for every ELF we ship. The
# nested Enchant provider is one directory below the bundled lib directory.
for elf in "$APPDIR/usr/bin/initialxy-text" "$APPDIR"/usr/lib/*.so*; do
    [ -f "$elf" ] || continue
    "$PATCHELF" --set-rpath '$ORIGIN/../lib' "$elf" 2>/dev/null || true
done
for elf in "$APPDIR"/usr/lib/enchant-2/*.so*; do
    [ -f "$elf" ] || continue
    "$PATCHELF" --set-rpath '$ORIGIN/..' "$elf" 2>/dev/null || true
done

# --- Pack ------------------------------------------------------------------
rm -f "$OUT"
ARCH="$ARCH" "$APPIMAGETOOL" --appimage-extract-and-run "$APPDIR" "$OUT"
chmod +x "$OUT"
grep -a -q $'AI\x02' "$OUT" || die "output is not a valid AppImage: $OUT"
echo "Built $OUT"

# --- Smoke test: it must stay up under a virtual display -------------------
if [ "${SKIP_SMOKE_TEST:-}" != "1" ] && command -v xvfb-run >/dev/null 2>&1; then
    set +e
    timeout 5 xvfb-run -a "$OUT" --appimage-extract-and-run >/dev/null 2>&1
    status=$?
    set -e
    # 124 = timeout killed a still-running app (good); anything else means
    # it exited on its own, which for a GUI app should not happen at once.
    if [ "$status" -eq 124 ]; then
        echo "Smoke test passed (AppImage stayed up under xvfb)"
    else
        die "smoke test: AppImage exited with status $status instead of launching"
    fi
else
    echo "note: smoke test skipped"
fi
