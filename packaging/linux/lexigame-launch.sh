#!/usr/bin/env bash
set -euo pipefail

# Pure-Rust egui/sctk companion launcher (ADR-001).
# Note: No NVIDIA WEBKIT_DISABLE_DMABUF_RENDERER workaround is required here
# because LexiGame uses native Rust windowing/rendering rather than WebKitGTK.

SCRIPT_PATH="$(readlink -f "${BASH_SOURCE[0]}")"
SCRIPT_DIR="$(dirname "$SCRIPT_PATH")"

# Preserve native Wayland by default so zwlr_layer_shell_v1 and wp_fractional_scale_v1
# activate on KDE Plasma and wlroots compositors. Only switch to XWayland if explicitly asked.
PASSTHROUGH_ARGS=()
FORCE_XWAYLAND=0
for arg in "$@"; do
  case "$arg" in
    --xwayland)
      FORCE_XWAYLAND=1
      ;;
    *)
      PASSTHROUGH_ARGS+=("$arg")
      ;;
  esac
done

if [[ "$FORCE_XWAYLAND" -eq 1 ]]; then
  unset WAYLAND_DISPLAY
  export XDG_SESSION_TYPE="x11"
  export LEXIGAME_FORCE_X11=1
fi

# Standardize XDG base directories and Seam 5 data layout ($XDG_DATA_HOME/lexigame/).
export XDG_DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
export XDG_CONFIG_HOME="${XDG_CONFIG_HOME:-$HOME/.config}"
export XDG_CACHE_HOME="${XDG_CACHE_HOME:-$HOME/.cache}"
export LEXIGAME_DATA_DIR="${LEXIGAME_DATA_DIR:-$XDG_DATA_HOME/lexigame}"
export LEXIGAME_MODELS_DIR="${LEXIGAME_MODELS_DIR:-$LEXIGAME_DATA_DIR/models}"

mkdir -p \
  "$LEXIGAME_DATA_DIR" \
  "$LEXIGAME_DATA_DIR/media/screenshots" \
  "$LEXIGAME_DATA_DIR/media/audio" \
  "$LEXIGAME_MODELS_DIR"

# Locate installation root (AppImage, FHS /usr prefix, portable tarball, or repo checkout).
PREFIX_CANDIDATES=()
if [[ -n "${APPDIR:-}" ]]; then
  PREFIX_CANDIDATES+=("$APPDIR/usr")
fi
PREFIX_CANDIDATES+=(
  "$(dirname "$SCRIPT_DIR")"
  "$(dirname "$(dirname "$SCRIPT_DIR")")"
  "$SCRIPT_DIR"
  "/usr"
  "/usr/local"
)

find_first_existing() {
  local rel_path
  for prefix in "${PREFIX_CANDIDATES[@]}"; do
    for rel_path in "$@"; do
      if [[ -e "$prefix/$rel_path" ]]; then
        readlink -f "$prefix/$rel_path"
        return 0
      fi
    done
  done
  return 1
}

find_first_executable() {
  local rel_path
  for prefix in "${PREFIX_CANDIDATES[@]}"; do
    for rel_path in "$@"; do
      if [[ -f "$prefix/$rel_path" && -x "$prefix/$rel_path" ]]; then
        readlink -f "$prefix/$rel_path"
        return 0
      fi
    done
  done
  return 1
}

# Resolve PipeWire ScreenCast GStreamer bridge helper (requires system PyGObject /usr/bin/python3).
if [[ -z "${LEXIGAME_PW_BRIDGE:-}" ]]; then
  if bridge_path="$(find_first_existing \
    "share/lexigame/helpers/pw_screencast_bridge.py" \
    "helpers/pw_screencast_bridge.py" \
    "../helpers/pw_screencast_bridge.py")"; then
    export LEXIGAME_PW_BRIDGE="$bridge_path"
  fi
fi

if [[ -z "${LEXIGAME_PYTHON:-}" && -x "/usr/bin/python3" ]]; then
  export LEXIGAME_PYTHON="/usr/bin/python3"
fi

# Resolve lexicon.db (prefer user-upgraded database in $LEXIGAME_DATA_DIR, else bundled read-only DB).
if [[ -z "${LEXIGAME_LEXICON_DB:-}" ]]; then
  if [[ -f "$LEXIGAME_DATA_DIR/lexicon.db" ]]; then
    export LEXIGAME_LEXICON_DB="$LEXIGAME_DATA_DIR/lexicon.db"
  elif bundled_db="$(find_first_existing \
    "share/lexigame/data/lexicon.db" \
    "data/lexicon.db" \
    "../data/lexicon.db")"; then
    export LEXIGAME_LEXICON_DB="$bundled_db"
  fi
fi

# Resolve ONNX Runtime shared library if downloaded into LEXIGAME_MODELS_DIR or bundled.
if [[ -z "${LEXIGAME_ORT_LIB:-}" ]]; then
  for ort_candidate in \
    "$LEXIGAME_MODELS_DIR/libonnxruntime.so" \
    "$SCRIPT_DIR/../lib/libonnxruntime.so" \
    "/usr/lib64/libonnxruntime.so" \
    "/usr/lib/x86_64-linux-gnu/libonnxruntime.so"; do
    if [[ -f "$ort_candidate" ]]; then
      export LEXIGAME_ORT_LIB="$ort_candidate"
      break
    fi
  done
fi

# Ensure bundled bin directory (including lexigame-ctl) is on PATH.
export PATH="$SCRIPT_DIR:$PATH"

APP_BIN=""
for candidate_name in "lexigame" "lexigame-app"; do
  if [[ -x "$SCRIPT_DIR/$candidate_name" ]]; then
    APP_BIN="$SCRIPT_DIR/$candidate_name"
    break
  fi
done

if [[ -z "$APP_BIN" ]]; then
  if resolved="$(find_first_executable \
    "bin/lexigame" \
    "bin/lexigame-app" \
    "target/release/lexigame" \
    "target/release/lexigame-app" \
    "target/debug/lexigame" \
    "target/debug/lexigame-app")"; then
    APP_BIN="$resolved"
  fi
fi

if [[ -z "$APP_BIN" ]]; then
  for candidate_name in "lexigame" "lexigame-app"; do
    if command -v "$candidate_name" >/dev/null 2>&1; then
      APP_BIN="$(command -v "$candidate_name")"
      break
    fi
  done
fi

if [[ -z "$APP_BIN" ]]; then
  echo "Error: Could not locate LexiGame executable (tried lexigame and lexigame-app)." >&2
  exit 1
fi

exec "$APP_BIN" "${PASSTHROUGH_ARGS[@]}"
