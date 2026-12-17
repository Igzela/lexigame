#!/usr/bin/env bash
set -euo pipefail

# Stage LexiGame Linux AppDir and release tarball (and AppImage if appimagetool is provided).
# Usage: packaging/linux/package-linux.sh [--version 0.1.0] [--bin-dir target/release] [--out-dir dist] [--appimagetool /path/to/appimagetool]

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "$SCRIPT_DIR/../.." && pwd)"

VERSION="0.1.0"
BIN_DIR="$REPO_ROOT/target/release"
OUT_DIR="$REPO_ROOT/dist"
APPIMAGETOOL=""

while [[ $# -gt 0 ]]; do
  case "$1" in
    --version)
      VERSION="$2"
      shift 2
      ;;
    --bin-dir)
      BIN_DIR="$2"
      shift 2
      ;;
    --out-dir)
      OUT_DIR="$2"
      shift 2
      ;;
    --appimagetool)
      APPIMAGETOOL="$2"
      shift 2
      ;;
    *)
      echo "Unknown option: $1" >&2
      exit 2
      ;;
  esac
done

APP_BIN_NAME=""
for candidate in "lexigame" "lexigame-app"; do
  if [[ -x "$BIN_DIR/$candidate" ]]; then
    APP_BIN_NAME="$candidate"
    break
  fi
done

if [[ -z "$APP_BIN_NAME" ]]; then
  echo "Error: Could not find lexigame or lexigame-app binary in $BIN_DIR" >&2
  exit 1
fi

if [[ ! -f "$REPO_ROOT/data/lexicon.db" ]]; then
  echo "Error: $REPO_ROOT/data/lexicon.db missing. Run scripts/build_lexicon.py first." >&2
  exit 1
fi

mkdir -p "$OUT_DIR"
APPDIR="$OUT_DIR/LexiGame.AppDir"
TAR_STAGE="$OUT_DIR/lexigame-${VERSION}-linux-x86_64"
rm -rf "$APPDIR" "$TAR_STAGE"

# 1. Populate AppDir layout
mkdir -p \
  "$APPDIR/usr/bin" \
  "$APPDIR/usr/share/applications" \
  "$APPDIR/usr/share/icons/hicolor/scalable/apps" \
  "$APPDIR/usr/share/lexigame/helpers" \
  "$APPDIR/usr/share/lexigame/scripts" \
  "$APPDIR/usr/share/lexigame/data" \
  "$APPDIR/usr/share/doc/lexigame"

cp "$BIN_DIR/$APP_BIN_NAME" "$APPDIR/usr/bin/$APP_BIN_NAME"
chmod 755 "$APPDIR/usr/bin/$APP_BIN_NAME"

if [[ -x "$BIN_DIR/lexigame-ctl" ]]; then
  cp "$BIN_DIR/lexigame-ctl" "$APPDIR/usr/bin/lexigame-ctl"
  chmod 755 "$APPDIR/usr/bin/lexigame-ctl"
fi

cp "$REPO_ROOT/packaging/linux/lexigame-launch.sh" "$APPDIR/usr/bin/lexigame-launch.sh"
chmod 755 "$APPDIR/usr/bin/lexigame-launch.sh"

cp "$REPO_ROOT/helpers/pw_screencast_bridge.py" "$APPDIR/usr/share/lexigame/helpers/pw_screencast_bridge.py"
chmod 755 "$APPDIR/usr/share/lexigame/helpers/pw_screencast_bridge.py"

if [[ -f "$REPO_ROOT/scripts/fetch_ocr_models.py" ]]; then
  cp "$REPO_ROOT/scripts/fetch_ocr_models.py" "$APPDIR/usr/share/lexigame/scripts/fetch_ocr_models.py"
  chmod 755 "$APPDIR/usr/share/lexigame/scripts/fetch_ocr_models.py"
fi

cp "$REPO_ROOT/data/lexicon.db" "$APPDIR/usr/share/lexigame/data/lexicon.db"
cp "$REPO_ROOT/packaging/linux/io.lexigame.LexiGame.desktop" "$APPDIR/usr/share/applications/io.lexigame.LexiGame.desktop"
cp "$REPO_ROOT/packaging/linux/io.lexigame.LexiGame.svg" "$APPDIR/usr/share/icons/hicolor/scalable/apps/io.lexigame.LexiGame.svg"

for doc_file in README.md THIRD_PARTY_NOTICES.md docs/BUILD_AND_COMPATIBILITY.md; do
  if [[ -f "$REPO_ROOT/$doc_file" ]]; then
    cp "$REPO_ROOT/$doc_file" "$APPDIR/usr/share/doc/lexigame/"
  fi
done

# Top-level AppDir entries required by appimagetool (preserving Wayland without GDK_BACKEND=x11)
cp "$APPDIR/usr/share/applications/io.lexigame.LexiGame.desktop" "$APPDIR/io.lexigame.LexiGame.desktop"
cp "$APPDIR/usr/share/icons/hicolor/scalable/apps/io.lexigame.LexiGame.svg" "$APPDIR/io.lexigame.LexiGame.svg"
ln -sf "io.lexigame.LexiGame.svg" "$APPDIR/.DirIcon"

cat > "$APPDIR/AppRun" << 'EOF'
#!/usr/bin/env bash
set -euo pipefail
HERE="$(dirname "$(readlink -f "${0}")")"
export APPDIR="$HERE"
exec "$HERE/usr/bin/lexigame-launch.sh" "$@"
EOF
chmod 755 "$APPDIR/AppRun"

# 2. Populate portable tarball layout
mkdir -p \
  "$TAR_STAGE/bin" \
  "$TAR_STAGE/share/applications" \
  "$TAR_STAGE/share/icons/hicolor/scalable/apps" \
  "$TAR_STAGE/share/lexigame/helpers" \
  "$TAR_STAGE/share/lexigame/scripts" \
  "$TAR_STAGE/share/lexigame/data" \
  "$TAR_STAGE/docs"

cp "$APPDIR/usr/bin/$APP_BIN_NAME" "$TAR_STAGE/bin/$APP_BIN_NAME"
if [[ -x "$APPDIR/usr/bin/lexigame-ctl" ]]; then
  cp "$APPDIR/usr/bin/lexigame-ctl" "$TAR_STAGE/bin/lexigame-ctl"
fi
cp "$APPDIR/usr/bin/lexigame-launch.sh" "$TAR_STAGE/bin/lexigame-launch.sh"
cp "$APPDIR/usr/share/lexigame/helpers/pw_screencast_bridge.py" "$TAR_STAGE/share/lexigame/helpers/pw_screencast_bridge.py"
if [[ -f "$APPDIR/usr/share/lexigame/scripts/fetch_ocr_models.py" ]]; then
  cp "$APPDIR/usr/share/lexigame/scripts/fetch_ocr_models.py" "$TAR_STAGE/share/lexigame/scripts/fetch_ocr_models.py"
fi
cp "$APPDIR/usr/share/lexigame/data/lexicon.db" "$TAR_STAGE/share/lexigame/data/lexicon.db"
cp "$APPDIR/usr/share/applications/io.lexigame.LexiGame.desktop" "$TAR_STAGE/share/applications/io.lexigame.LexiGame.desktop"
cp "$APPDIR/usr/share/icons/hicolor/scalable/apps/io.lexigame.LexiGame.svg" "$TAR_STAGE/share/icons/hicolor/scalable/apps/io.lexigame.LexiGame.svg"

for doc_file in README.md THIRD_PARTY_NOTICES.md; do
  if [[ -f "$REPO_ROOT/$doc_file" ]]; then
    cp "$REPO_ROOT/$doc_file" "$TAR_STAGE/"
  fi
done
if [[ -f "$REPO_ROOT/docs/BUILD_AND_COMPATIBILITY.md" ]]; then
  cp "$REPO_ROOT/docs/BUILD_AND_COMPATIBILITY.md" "$TAR_STAGE/docs/"
fi

cat > "$TAR_STAGE/install-user.sh" << 'EOF'
#!/usr/bin/env bash
set -euo pipefail
PREFIX="${1:-$HOME/.local}"
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"

mkdir -p \
  "$PREFIX/bin" \
  "$PREFIX/share/applications" \
  "$PREFIX/share/icons/hicolor/scalable/apps" \
  "$PREFIX/share/lexigame/helpers" \
  "$PREFIX/share/lexigame/scripts" \
  "$PREFIX/share/lexigame/data"

cp "$ROOT"/bin/* "$PREFIX/bin/"
chmod 755 "$PREFIX"/bin/*
cp "$ROOT/share/lexigame/helpers/pw_screencast_bridge.py" "$PREFIX/share/lexigame/helpers/"
chmod 755 "$PREFIX/share/lexigame/helpers/pw_screencast_bridge.py"
if [[ -f "$ROOT/share/lexigame/scripts/fetch_ocr_models.py" ]]; then
  cp "$ROOT/share/lexigame/scripts/fetch_ocr_models.py" "$PREFIX/share/lexigame/scripts/"
  chmod 755 "$PREFIX/share/lexigame/scripts/fetch_ocr_models.py"
fi
cp "$ROOT/share/lexigame/data/lexicon.db" "$PREFIX/share/lexigame/data/"
cp "$ROOT/share/applications/io.lexigame.LexiGame.desktop" "$PREFIX/share/applications/"
cp "$ROOT/share/icons/hicolor/scalable/apps/io.lexigame.LexiGame.svg" "$PREFIX/share/icons/hicolor/scalable/apps/"

if command -v update-desktop-database >/dev/null 2>&1; then
  update-desktop-database "$PREFIX/share/applications" || true
fi

echo "Installed LexiGame into $PREFIX. Launch via '$PREFIX/bin/lexigame-launch.sh' or your desktop launcher."
EOF
chmod 755 "$TAR_STAGE/install-user.sh"

TAR_PATH="$OUT_DIR/lexigame-${VERSION}-linux-x86_64.tar.gz"
tar -C "$OUT_DIR" -czf "$TAR_PATH" "lexigame-${VERSION}-linux-x86_64"
echo "Created tarball: $TAR_PATH"

# 3. Build AppImage when appimagetool is provided
if [[ -n "$APPIMAGETOOL" ]]; then
  APPIMAGE_PATH="$OUT_DIR/LexiGame-${VERSION}-x86_64.AppImage"
  ARCH=x86_64 APPIMAGE_EXTRACT_AND_RUN=1 "$APPIMAGETOOL" --no-appstream "$APPDIR" "$APPIMAGE_PATH"
  chmod 755 "$APPIMAGE_PATH"
  echo "Created AppImage: $APPIMAGE_PATH"
fi
