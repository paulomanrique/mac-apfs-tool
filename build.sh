#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --locked --release
# Scope the app deployment target to Swift, leaving Rust host macros on their default target.
export MACOSX_DEPLOYMENT_TARGET=14.0
app=target/release/mac-apfs-tool.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" target/mac-apfs-tool.iconset
swiftc -parse-as-library app/Sources/Store.swift app/Sources/Watch.swift app/Sources/Design.swift app/Tools/Icon.swift -o target/mac-apfs-tool-icon
target/mac-apfs-tool-icon
iconutil -c icns target/mac-apfs-tool.iconset -o "$app/Contents/Resources/mac-apfs-tool.icns"
cp app/Info.plist "$app/Contents/"
cp LICENSE THIRD-PARTY-NOTICES.txt "$app/Contents/Resources/"
for lproj in app/Resources/*.lproj; do
    rm -rf "$app/Contents/Resources/$(basename "$lproj")"
    cp -R "$lproj" "$app/Contents/Resources/"
done
cp target/release/mac-apfs-tool target/mac-apfs-tool-native-next
mv target/mac-apfs-tool-native-next "$app/Contents/MacOS/mac-apfs-tool"
swiftc -parse-as-library -O app/Sources/*.swift -o target/mac-apfs-tool-next
mv target/mac-apfs-tool-next "$app/Contents/MacOS/MacAPFSTool"
# Ad hoc by default. With an identity, sign what notarization requires: the
# bundled CLI on its own, the hardened runtime and a secure timestamp.
identity=${MAC_APFS_TOOL_SIGN_IDENTITY:--}
if [ "$identity" = - ]; then
    codesign --force --sign - "$app"
else
    codesign --force --options runtime --timestamp --sign "$identity" \
        --identifier io.github.paulomanrique.mac-apfs-tool.cli "$app/Contents/MacOS/mac-apfs-tool"
    codesign --force --options runtime --timestamp --sign "$identity" "$app"
fi
echo "open $app"
