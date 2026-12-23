#!/bin/sh
# Sign the built app. Ad hoc by default. With an identity, sign what
# notarization requires: the bundled CLI on its own, the hardened runtime and a
# secure timestamp.
set -eu
cd "$(dirname "$0")"
app=target/release/mac-apfs-tool.app
identity=${MAC_APFS_TOOL_SIGN_IDENTITY:--}
if [ "$identity" = - ]; then
    codesign --force --sign - "$app"
else
    codesign --force --options runtime --timestamp --sign "$identity" \
        --identifier io.github.paulomanrique.mac-apfs-tool.cli "$app/Contents/MacOS/mac-apfs-tool"
    codesign --force --options runtime --timestamp --sign "$identity" "$app"
fi
