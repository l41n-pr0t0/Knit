#!/bin/sh
# Builds the Windows download that install.ps1 fetches: dist/knit-x86_64-windows.zip and its
# .sha256 (knit.exe, the window; bin/knit.exe, the terminal command; klink.exe, the service; klink-relay.exe;
# knit_unlock.dll, the lock screen add-on, and display/, the second monitor's signed driver, both unused
# until they are turned on). Cross-built with MinGW.
set -eu
ROOT=$(cd "$(dirname "$0")/.." && pwd)
VERSION=$(sed -n 's/^version *= *"\(.*\)"/\1/p' "$ROOT/desktop/klink/Cargo.toml" | head -1)
T=x86_64-pc-windows-gnu
NAME=knit-x86_64-windows
# The Virtual Display Driver (MIT), as its project signed it (ADR-075).
VDD=https://github.com/VirtualDrivers/Virtual-Display-Driver
VDD_VERSION=26.12.3
VDD_SHA256=9238068c6288e05445381e7bfb111d71e1a554d44f5f9293d5156d181c83c066
STAGE=$ROOT/dist/$NAME

# Makes the download about a third of what a plain release build gives.
export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1

(cd "$ROOT/desktop/klink" && cargo build --release --locked --target $T)
(cd "$ROOT/desktop/klink-unlock" && cargo build --release --locked --target $T)
(cd "$ROOT/desktop/knit" && cargo build --release --locked --target $T)
rm -rf "$STAGE" && mkdir -p "$STAGE/bin"
cp "$ROOT/desktop/klink/target/$T/release/klink.exe" "$ROOT/desktop/klink/target/$T/release/klink-relay.exe" \
    "$ROOT/desktop/knit/target/$T/release/knit.exe" \
    "$ROOT/desktop/klink-unlock/target/$T/release/knit_unlock.dll" "$STAGE/"
cp "$ROOT/desktop/knit/target/$T/release/knit-cli.exe" "$STAGE/bin/knit.exe"
x86_64-w64-mingw32-strip "$STAGE"/*.exe "$STAGE"/bin/*.exe "$STAGE"/*.dll
curl -fsSL -o "$ROOT/dist/vdd.zip" "$VDD/releases/download/$VDD_VERSION/VirtualDisplayDriver-x64.Driver.Only.zip"
echo "$VDD_SHA256  $ROOT/dist/vdd.zip" | sha256sum -c - >/dev/null
unzip -q "$ROOT/dist/vdd.zip" MttVDD.inf MttVDD.cat MttVDD.dll vdd_settings.xml -d "$STAGE/display"
cp "$ROOT/LICENSES/Virtual-Display-Driver-MIT.txt" "$STAGE/display/LICENSE.txt"
echo "$VERSION" > "$STAGE/VERSION"
rm -f "$ROOT/dist/$NAME.zip" && (cd "$ROOT/dist" && zip -9qr "$NAME.zip" "$NAME" && sha256sum "$NAME.zip" > "$NAME.zip.sha256")
echo "built dist/$NAME.zip ($VERSION)"
