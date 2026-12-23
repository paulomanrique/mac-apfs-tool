#!/bin/sh
set -eu
cd "$(dirname "$0")"
cargo build --locked --release
# The oldest macOS the app runs on. swiftc takes it from the target, not from
# MACOSX_DEPLOYMENT_TARGET.
swift_target=$(uname -m)-apple-macosx14.0
app=target/release/mac-apfs-tool.app
mkdir -p "$app/Contents/MacOS" "$app/Contents/Resources" target/mac-apfs-tool.iconset
swiftc -target "$swift_target" -parse-as-library app/Sources/Store.swift app/Sources/Watch.swift app/Sources/Design.swift app/Tools/Icon.swift -o target/mac-apfs-tool-icon
target/mac-apfs-tool-icon
iconutil -c icns target/mac-apfs-tool.iconset -o "$app/Contents/Resources/mac-apfs-tool.icns"
cp app/Info.plist "$app/Contents/"
cp LICENSE THIRD-PARTY-NOTICES.txt "$app/Contents/Resources/"
cp "$(rustc --print sysroot)/share/doc/rust/COPYRIGHT-library.html" "$app/Contents/Resources/RUST-LIBRARY-NOTICES.html"
for lproj in app/Resources/*.lproj; do
    rm -rf "$app/Contents/Resources/$(basename "$lproj")"
    cp -R "$lproj" "$app/Contents/Resources/"
done
cp target/release/mac-apfs-tool target/mac-apfs-tool-native-next
mv target/mac-apfs-tool-native-next "$app/Contents/MacOS/mac-apfs-tool"
swiftc -target "$swift_target" -parse-as-library -O app/Sources/*.swift -o target/mac-apfs-tool-next
mv target/mac-apfs-tool-next "$app/Contents/MacOS/MacAPFSTool"
./sign.sh
echo "open $app"
