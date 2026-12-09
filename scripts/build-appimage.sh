#!/usr/bin/env bash
set -euo pipefail

readonly HEIMDALL_VERSION="v1.4.2"
readonly QUICK_SHARUN_COMMIT="502d9891fb18ba458862928bf0e167369b76d21e"
readonly QUICK_SHARUN_URL="https://raw.githubusercontent.com/pkgforge-dev/Anylinux-AppImages/${QUICK_SHARUN_COMMIT}/useful-tools/quick-sharun.sh"

ROOT_DIR="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.." && pwd)"
OUTPUT_DIR="${OUTPUT_DIR:-$ROOT_DIR/dist}"
APP_VERSION="${APP_VERSION:-$(sed -n 's/^version = "\([^"]*\)"/\1/p' "$ROOT_DIR/Cargo.toml" | head -n 1)}"
if [[ "${GITHUB_REF_TYPE:-}" == "tag" && -n "${GITHUB_REF_NAME:-}" ]]; then
  APP_VERSION="${GITHUB_REF_NAME#v}"
fi
if [[ ! "$APP_VERSION" =~ ^[0-9]+(\.[0-9]+){1,2}([+-][0-9A-Za-z.-]+)?$ ]]; then
  printf 'Invalid GUI/AppImage version: %s\n' "$APP_VERSION" >&2
  exit 1
fi
WORK_DIR="$(mktemp -d)"
APPDIR="$WORK_DIR/AppDir"

cleanup() {
  rm -rf -- "$WORK_DIR"
}
trap cleanup EXIT

for command in cargo cmake c++ make curl tar xvfb-run; do
  if ! command -v "$command" >/dev/null 2>&1; then
    printf 'Missing required build command: %s\n' "$command" >&2
    exit 1
  fi
done

if [[ "$(uname -m)" != "x86_64" ]]; then
  printf 'This build currently supports x86_64 only (found %s).\n' "$(uname -m)" >&2
  exit 1
fi

mkdir -p -- "$OUTPUT_DIR" "$WORK_DIR/output"

source_archive="$WORK_DIR/heimdall.tar.gz"
curl --fail --location --retry 3 \
  "https://github.com/Benjamin-Dobell/Heimdall/archive/refs/tags/${HEIMDALL_VERSION}.tar.gz" \
  --output "$source_archive"
tar -xzf "$source_archive" -C "$WORK_DIR"
source_dir="$(find "$WORK_DIR" -mindepth 1 -maxdepth 1 -type d -name 'Heimdall-*' -print -quit)"
if [[ -z "$source_dir" ]]; then
  printf 'Could not find extracted Heimdall %s source.\n' "$HEIMDALL_VERSION" >&2
  exit 1
fi

cmake -S "$source_dir" -B "$WORK_DIR/build" \
  -DCMAKE_BUILD_TYPE=Release \
  -DDISABLE_FRONTEND=ON
cmake --build "$WORK_DIR/build" --parallel "$(nproc)"

export CARGO_TARGET_DIR="$WORK_DIR/cargo-target"
HEIMDALL_GUI_VERSION="$APP_VERSION" cargo test --locked --manifest-path "$ROOT_DIR/Cargo.toml"
HEIMDALL_GUI_VERSION="$APP_VERSION" cargo build --locked --manifest-path "$ROOT_DIR/Cargo.toml" --release

if [[ ! -x "$WORK_DIR/build/bin/heimdall" ]]; then
  printf 'Expected CLI build output is missing: %s\n' "$WORK_DIR/build/bin/heimdall" >&2
  exit 1
fi
if [[ ! -x "$WORK_DIR/cargo-target/release/heimdall-gui" ]]; then
  printf 'Expected Rust GUI build output is missing.\n' >&2
  exit 1
fi

mkdir -p -- \
  "$APPDIR/bin" \
  "$APPDIR/share/applications" \
  "$APPDIR/share/icons/hicolor/256x256/apps" \
  "$APPDIR/share/licenses/heimdall"
install -m 755 "$WORK_DIR/build/bin/heimdall" "$APPDIR/bin/heimdall"
install -m 755 "$WORK_DIR/cargo-target/release/heimdall-gui" "$APPDIR/bin/heimdall-gui"
install -m 644 "$source_dir/LICENSE" "$APPDIR/share/licenses/heimdall/LICENSE"
install -m 644 "$ROOT_DIR/assets/heimdall-frontend.png" "$APPDIR/heimdall-frontend.png"
install -m 644 "$ROOT_DIR/assets/heimdall-frontend.png" "$APPDIR/.DirIcon"
install -m 644 "$ROOT_DIR/assets/heimdall-frontend.png" \
  "$APPDIR/share/icons/hicolor/256x256/apps/heimdall-gui.png"

cat > "$APPDIR/heimdall-gui.desktop" <<EOF
[Desktop Entry]
Type=Application
Name=Heimdall
Comment=Flash Samsung Galaxy devices with Heimdall
Exec=heimdall-gui
TryExec=heimdall-gui
Icon=heimdall-gui
Version=$APP_VERSION
X-AppVersion=$APP_VERSION
Categories=Utility;
Terminal=false
EOF
install -m 644 "$APPDIR/heimdall-gui.desktop" "$APPDIR/share/applications/heimdall-gui.desktop"

curl --fail --location --retry 3 "$QUICK_SHARUN_URL" \
  --output "$WORK_DIR/quick-sharun"
chmod 755 "$WORK_DIR/quick-sharun"

# Sharun places AppDir/bin on PATH so the GUI can find the bundled CLI.
ICON="$ROOT_DIR/assets/heimdall-frontend.png" APPDIR="$APPDIR" \
  MAIN_BIN=heimdall-gui DEPLOY_OPENGL=1 \
  "$WORK_DIR/quick-sharun" \
  "$APPDIR/bin/heimdall-gui" "$APPDIR/bin/heimdall"

ICON="$ROOT_DIR/assets/heimdall-frontend.png" APPDIR="$APPDIR" \
  VERSION="$APP_VERSION" OUTPATH="$WORK_DIR/output" \
  "$WORK_DIR/quick-sharun" --make-appimage

appimage="$(find "$WORK_DIR/output" -maxdepth 1 -type f -name '*.AppImage' -print -quit)"
if [[ -z "$appimage" ]]; then
  printf 'Sharun did not produce an AppImage.\n' >&2
  exit 1
fi
versioned_appimage="$WORK_DIR/output/Heimdall-${APP_VERSION}-x86_64.AppImage"
if [[ "$appimage" != "$versioned_appimage" ]]; then
  mv -- "$appimage" "$versioned_appimage"
  if [[ -f "${appimage}.zsync" ]]; then
    mv -- "${appimage}.zsync" "${versioned_appimage}.zsync"
  fi
  appimage="$versioned_appimage"
fi
mv -- "$appimage" "$OUTPUT_DIR/"
appimage="$OUTPUT_DIR/${appimage##*/}"
if [[ -f "${versioned_appimage}.zsync" ]]; then
  mv -- "${versioned_appimage}.zsync" "$OUTPUT_DIR/${appimage##*/}.zsync"
fi

if [[ "${SKIP_GUI_SMOKE_TEST:-0}" != "1" ]]; then
  if ! command -v xvfb-run >/dev/null 2>&1; then
    printf 'xvfb-run is required for the GUI smoke test; install xvfb or set SKIP_GUI_SMOKE_TEST=1.\n' >&2
    exit 1
  fi
  "$WORK_DIR/quick-sharun" --test "$appimage"
fi

printf 'Built AppImage: %s\n' "$appimage"
