#!/usr/bin/env bash
# One-time setup of the Flutter app on a developer machine:
#   1. generates the platform folders (android, ios, linux, macos, windows),
#   2. adds the cargokit glue that builds the Rust library for each platform,
#   3. patches manifests/plists for background audio, media buttons, Android Auto,
#   4. generates the Dart <-> Rust bindings.
# Re-run step 4 alone after changing app/rust/src/api: `cd app && flutter_rust_bridge_codegen generate`.
set -euo pipefail

FRB_VERSION="2.13.0"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
APP="$ROOT/app"

need() { command -v "$1" >/dev/null 2>&1 || { echo "error: '$1' not found. $2" >&2; exit 1; }; }
need flutter "Install Flutter 3.27 or newer: https://docs.flutter.dev/get-started/install"
need cargo "Install Rust: https://rustup.rs"
need python3 "Python 3 is needed for the platform setup script."

if ! flutter_rust_bridge_codegen --version 2>/dev/null | grep -q "$FRB_VERSION"; then
  echo "Installing flutter_rust_bridge_codegen $FRB_VERSION…"
  cargo install flutter_rust_bridge_codegen --version "$FRB_VERSION" --locked
fi

cd "$APP"

echo "== Platform folders"
flutter create --org dev.waveline --project-name waveline \
  --platforms android,ios,linux,macos,windows . >/dev/null
# The template's sample test references a counter app that doesn't exist here.
rm -f test/widget_test.dart

if [ ! -d rust_builder ]; then
  echo "== Cargokit glue (rust_builder)"
  TMP="$(mktemp -d)"
  (
    cd "$TMP"
    flutter create --org dev.waveline --project-name waveline waveline >/dev/null
    cd waveline
    flutter_rust_bridge_codegen integrate >/dev/null
  )
  cp -R "$TMP/waveline/rust_builder" ./rust_builder
  rm -rf "$TMP"
fi

echo "== Platform setup"
python3 "$ROOT/scripts/platform_setup.py"

echo "== Dart packages"
flutter pub get

echo "== Rust <-> Dart bindings"
flutter_rust_bridge_codegen generate

cat <<EOF

Done. Run the app with one of:
  cd app && flutter run -d linux
  cd app && flutter run -d windows
  cd app && flutter run -d macos
  cd app && flutter run -d <android-device-id>
  cd app && flutter run -d <ios-device-id>
Linux needs: sudo apt install libasound2-dev clang cmake ninja-build pkg-config libgtk-3-dev
EOF
