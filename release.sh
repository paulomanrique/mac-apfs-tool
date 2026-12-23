#!/bin/sh
# Build the app signed with a Developer ID, have Apple notarize it and attach
# the ticket. The result is target/mac-apfs-tool.zip, ready to hand out.
# With --prebuilt, sign the app already in target/release instead of building.
set -eu
cd "$(dirname "$0")"
: "${MAC_APFS_TOOL_SIGN_IDENTITY:?set it to a Developer ID Application identity (security find-identity -v -p codesigning)}"
: "${MAC_APFS_TOOL_NOTARY_PROFILE:?set it to a profile saved with xcrun notarytool store-credentials}"
export MAC_APFS_TOOL_SIGN_IDENTITY
app=target/release/mac-apfs-tool.app
zip=target/mac-apfs-tool.zip
rm -f "$zip"
if [ "${1-}" = --prebuilt ]; then ./sign.sh; else ./build.sh; fi
codesign --verify --deep --strict "$app"
ditto -c -k --keepParent "$app" target/mac-apfs-tool-upload.zip
xcrun notarytool submit target/mac-apfs-tool-upload.zip \
    --keychain-profile "$MAC_APFS_TOOL_NOTARY_PROFILE" \
    ${MAC_APFS_TOOL_NOTARY_KEYCHAIN:+--keychain "$MAC_APFS_TOOL_NOTARY_KEYCHAIN"} \
    --wait --timeout 30m
# Stapling fails when Apple did not accept the upload.
xcrun stapler staple "$app"
xcrun stapler validate "$app"
spctl --assess --type execute --verbose "$app"
ditto -c -k --keepParent "$app" "$zip"
rm -f target/mac-apfs-tool-upload.zip
echo "$zip"
