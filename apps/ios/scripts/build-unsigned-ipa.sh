#!/usr/bin/env bash
set -euo pipefail

# Build an unsigned arm64 Release .ipa for SideStore / LiveContainer distribution
# and enforce verify-sideload-compliance.sh automatically (Spec AC-M3-2).

IOS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BUILD_DIR="$IOS_DIR/build"
DERIVED_DATA="$BUILD_DIR/DerivedData"

echo "==> Generating Xcode project via xcodegen..."
(
  cd "$IOS_DIR"
  xcodegen generate
)

echo "==> Building KeelMobile (Release, iphoneos, unsigned arm64)..."
rm -rf "$BUILD_DIR/Payload"
mkdir -p "$BUILD_DIR"

xcodebuild build \
  -project "$IOS_DIR/KeelMobile.xcodeproj" \
  -scheme KeelMobile \
  -configuration Release \
  -sdk iphoneos \
  -destination "generic/platform=iOS" \
  -derivedDataPath "$DERIVED_DATA" \
  CODE_SIGNING_REQUIRED=NO \
  CODE_SIGNING_ALLOWED=NO \
  CODE_SIGN_IDENTITY="" \
  DEVELOPMENT_TEAM=""

APP_PRODUCT="$DERIVED_DATA/Build/Products/Release-iphoneos/Keel.app"
if [ ! -d "$APP_PRODUCT" ]; then
  echo "FAIL: Expected build product not found at $APP_PRODUCT" >&2
  exit 1
fi

INFO_PLIST="$APP_PRODUCT/Info.plist"
VERSION="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleShortVersionString' "$INFO_PLIST")"
BUILD_NUM="$(/usr/libexec/PlistBuddy -c 'Print :CFBundleVersion' "$INFO_PLIST")"
IPA_NAME="Keel-${VERSION}-b${BUILD_NUM}-unsigned.ipa"
IPA_PATH="$BUILD_DIR/$IPA_NAME"

echo "==> Packaging $IPA_NAME..."
mkdir -p "$BUILD_DIR/Payload"
cp -R "$APP_PRODUCT" "$BUILD_DIR/Payload/Keel.app"
rm -rf "$BUILD_DIR/Payload/Keel.app/_CodeSignature"
rm -f "$BUILD_DIR/Payload/Keel.app/embedded.mobileprovision"
rm -f "$IPA_PATH"

(
  cd "$BUILD_DIR"
  zip -qr "$IPA_NAME" Payload
)

echo "==> Running sideload compliance gate..."
"$IOS_DIR/scripts/verify-sideload-compliance.sh" "$IPA_PATH"

echo "==> Unsigned IPA ready: $IPA_PATH"
