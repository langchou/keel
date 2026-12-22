#!/usr/bin/env bash
set -euo pipefail

# Static sideload & redline compliance verifier for Keel iOS (Spec AC-M3-2)
# Usage:
#   ./apps/ios/scripts/verify-sideload-compliance.sh <path-to-ipa> [--source-json <path>]
# Optional:
#   KEEL_FORBIDDEN_PATTERNS_FILE=/path/to/local-patterns.txt  (external private keywords, never committed)

if [ $# -lt 1 ]; then
  echo "Usage: $0 <path-to-ipa> [--source-json <path>]" >&2
  exit 2
fi

IPA_PATH="$1"
shift
SOURCE_JSON_PATH=""
while [ $# -gt 0 ]; do
  case "$1" in
    --source-json)
      SOURCE_JSON_PATH="${2:-}"
      shift 2
      ;;
    *)
      echo "Unknown argument: $1" >&2
      exit 2
      ;;
  esac
done

IOS_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ENTITLEMENTS_PATH="$IOS_DIR/KeelMobile/KeelSideload.entitlements"
MAX_IPA_BYTES=10485760 # 10 MiB

if [ ! -f "$IPA_PATH" ]; then
  echo "FAIL: IPA not found at $IPA_PATH" >&2
  exit 1
fi

TMP_DIR="$(mktemp -d)"
trap 'rm -rf "$TMP_DIR"' EXIT

# 1. Check .ipa file size (< 10 MiB)
IPA_BYTES="$(stat -f%z "$IPA_PATH")"
if [ "$IPA_BYTES" -ge "$MAX_IPA_BYTES" ]; then
  echo "FAIL: IPA size ${IPA_BYTES} bytes exceeds 10 MiB limit (${MAX_IPA_BYTES})" >&2
  exit 1
fi
IPA_MB="$(awk -v b="$IPA_BYTES" 'BEGIN { printf "%.2f", b / 1048576.0 }')"
echo "[OK] 1/7 IPA size: ${IPA_BYTES} bytes (${IPA_MB} MiB < 10 MiB)"

# Unpack IPA
unzip -q "$IPA_PATH" -d "$TMP_DIR"
APP_BUNDLE="$TMP_DIR/Payload/Keel.app"
if [ ! -d "$APP_BUNDLE" ]; then
  echo "FAIL: Payload/Keel.app not found inside IPA" >&2
  exit 1
fi

# 2. Check zero embedded .framework / .dylib
if [ -d "$APP_BUNDLE/Frameworks" ]; then
  FW_COUNT="$(find "$APP_BUNDLE/Frameworks" -mindepth 1 | wc -l | tr -d ' ')"
  if [ "$FW_COUNT" -ne 0 ]; then
    echo "FAIL: Payload/Keel.app/Frameworks is not empty ($FW_COUNT items)" >&2
    find "$APP_BUNDLE/Frameworks" -mindepth 1 >&2
    exit 1
  fi
fi
echo "[OK] 2/7 Embedded Frameworks/Dylibs: 0"

# 3. Check zero PlugIns (.appex)
if [ -d "$APP_BUNDLE/PlugIns" ]; then
  echo "FAIL: Payload/Keel.app/PlugIns must not exist (0 .appex allowed)" >&2
  exit 1
fi
echo "[OK] 3/7 App Extensions (PlugIns/*.appex): 0"

# 4. Check Mach-O architecture strictly arm64 only & zero APNs registration symbol
MAIN_BIN="$APP_BUNDLE/Keel"
if [ ! -f "$MAIN_BIN" ]; then
  echo "FAIL: Main executable Payload/Keel.app/Keel missing" >&2
  exit 1
fi
LIPO_OUT="$(lipo -info "$MAIN_BIN")"
if ! printf '%s\n' "$LIPO_OUT" | grep -q "arm64"; then
  echo "FAIL: Main binary missing arm64 slice: $LIPO_OUT" >&2
  exit 1
fi
if printf '%s\n' "$LIPO_OUT" | grep -Eq "x86_64|i386"; then
  echo "FAIL: Main binary contains simulator/Intel slice: $LIPO_OUT" >&2
  exit 1
fi
if strings "$MAIN_BIN" | grep -q "registerForRemoteNotifications"; then
  echo "FAIL: Main binary references forbidden APNs registration selector" >&2
  exit 1
fi
echo "[OK] 4/7 Architecture check: $LIPO_OUT (0 APNs registration symbols)"

# 5. Check zero forbidden entitlements in KeelSideload.entitlements, Info.plist, and bundle
FORBIDDEN_ENTITLEMENTS=(
  "aps-environment"
  "com.apple.developer.associated-domains"
  "com.apple.developer.applesignin"
  "com.apple.developer.icloud"
  "com.apple.developer.networking"
  "com.apple.developer.default-data-protection"
  "com.apple.security.application-groups"
  "keychain-access-groups"
)

if [ ! -f "$ENTITLEMENTS_PATH" ]; then
  echo "FAIL: Missing $ENTITLEMENTS_PATH" >&2
  exit 1
fi
plutil -lint "$ENTITLEMENTS_PATH" >/dev/null

ENT_KEY_COUNT="$(python3 -c 'import plistlib, sys; d = plistlib.load(open(sys.argv[1], "rb")); print(len(d))' "$ENTITLEMENTS_PATH")"
if [ "$ENT_KEY_COUNT" -ne 0 ]; then
  echo "FAIL: KeelSideload.entitlements must be empty (<dict/>), found $ENT_KEY_COUNT keys" >&2
  exit 1
fi

INFO_PLIST="$APP_BUNDLE/Info.plist"
INFO_XML="$TMP_DIR/Info.xml.plist"
plutil -convert xml1 -o "$INFO_XML" "$INFO_PLIST"

for key in "${FORBIDDEN_ENTITLEMENTS[@]}"; do
  if grep -q "$key" "$ENTITLEMENTS_PATH" || grep -q "$key" "$INFO_XML"; then
    echo "FAIL: Forbidden entitlement key detected: $key" >&2
    exit 1
  fi
done
if [ -d "$APP_BUNDLE/_CodeSignature" ] || [ -f "$APP_BUNDLE/embedded.mobileprovision" ]; then
  echo "FAIL: Unsigned IPA must not retain _CodeSignature or embedded.mobileprovision" >&2
  exit 1
fi
echo "[OK] 5/7 Entitlements compliance: empty <dict/>, 0 forbidden keys, clean unsigned bundle"

# 6. Check Assets.car non-empty & required Info.plist keys (including UIDeviceFamily == [1])
ASSETS_CAR="$APP_BUNDLE/Assets.car"
if [ ! -s "$ASSETS_CAR" ]; then
  echo "FAIL: Payload/Keel.app/Assets.car is missing or empty" >&2
  exit 1
fi
python3 - "$INFO_PLIST" <<'PY'
import plistlib, sys
plist = plistlib.load(open(sys.argv[1], "rb"))

url_types = plist.get("CFBundleURLTypes") or []
schemes = []
for entry in url_types:
    schemes.extend(entry.get("CFBundleURLSchemes") or [])
assert "keel" in schemes, f"Missing 'keel' in CFBundleURLSchemes: {schemes}"

for k in ("NSCameraUsageDescription", "NSPhotoLibraryUsageDescription", "NSLocalNetworkUsageDescription"):
    val = (plist.get(k) or "").strip()
    assert val, f"Missing required privacy description: {k}"

bid = plist.get("CFBundleIdentifier") or ""
assert bid == "ai.keel.mobile", f"Unexpected CFBundleIdentifier: {bid}"

families = plist.get("UIDeviceFamily") or []
assert families == [1], f"Expected TARGETED_DEVICE_FAMILY=1 (UIDeviceFamily=[1]), got {families}"
PY
echo "[OK] 6/7 Assets.car non-empty & Info.plist (keel scheme, privacy keys, UIDeviceFamily=[1]) verified"

# 7. Generic static source, keychain, IP/secret, and optional source.json hygiene check
python3 - "$IOS_DIR" "$SOURCE_JSON_PATH" <<'PY'
import ipaddress, json, os, re, sys
from pathlib import Path

ios_dir = Path(sys.argv[1])
source_json_path = Path(sys.argv[2]) if len(sys.argv) > 2 and sys.argv[2] else None

forbidden_symbol_re = re.compile(
    r"KeelMobileFFI|KeelMobileClient|MobileEventCallback|KeelMobileError|uniffi|registerForRemoteNotifications"
)
pem_secret_re = re.compile("-" * 5 + r"BEGIN [A-Z0-9 ]*PRIVATE " + "KEY" + "-" * 5)
ipv4_re = re.compile(r"\b(?:[0-9]{1,3}\.){3}[0-9]{1,3}\b")
url_host_re = re.compile(r"https?://([A-Za-z0-9.-]+)")
allowed_domains = {
    "example.com",
    "example.org",
    "example.net",
    "apple.com",
    "w3.org",
    "localhost",
}

def is_allowed_host(host: str) -> bool:
    h = host.lower().rstrip(".")
    if h == "127.0.0.1":
        return True
    for d in allowed_domains:
        if h == d or h.endswith("." + d):
            return True
    return False

def is_public_ipv4(token: str) -> bool:
    try:
        ip = ipaddress.IPv4Address(token)
    except ValueError:
        return False
    return not (ip.is_private or ip.is_loopback or ip.is_link_local or ip.is_reserved or ip.is_multicast or str(ip) == "0.0.0.0")

scan_roots = [
    ios_dir / "KeelMobile",
    ios_dir / "KeelMobileTests",
    ios_dir / "project.yml",
    ios_dir / "scripts",
]
text_exts = {".swift", ".yml", ".yaml", ".plist", ".entitlements", ".sh", ".py", ".json"}
self_script = (ios_dir / "scripts" / "verify-sideload-compliance.sh").resolve()

external_patterns = []
patterns_file = os.environ.get("KEEL_FORBIDDEN_PATTERNS_FILE", "").strip()
if patterns_file and Path(patterns_file).is_file():
    for line in Path(patterns_file).read_text(encoding="utf-8").splitlines():
        line = line.strip()
        if line and not line.startswith("#"):
            external_patterns.append(line)

files_to_scan = []
for root in scan_roots:
    if root.is_file():
        files_to_scan.append(root)
    elif root.is_dir():
        for p in root.rglob("*"):
            if p.is_file() and p.suffix.lower() in text_exts:
                files_to_scan.append(p)

for path in files_to_scan:
    if path.resolve() == self_script:
        continue
    content = path.read_text(encoding="utf-8", errors="ignore")

    if forbidden_symbol_re.search(content):
        raise SystemExit(f"FAIL: Forbidden legacy FFI or APNs symbol found in {path}")
    if pem_secret_re.search(content):
        raise SystemExit(f"FAIL: Embedded PEM private key material found in {path}")

    # Enforce zero kSecAttrAccessGroup in Swift code (non-comment lines)
    if path.suffix.lower() == ".swift":
        for lineno, line in enumerate(content.splitlines(), 1):
            stripped = line.strip()
            if stripped.startswith("//") or stripped.startswith("/*") or stripped.startswith("*"):
                continue
            if "kSecAttrAccessGroup" in line:
                raise SystemExit(f"FAIL: Forbidden kSecAttrAccessGroup usage at {path}:{lineno}")

    # Detect hardcoded public IPv4 literals
    for m in ipv4_re.finditer(content):
        if is_public_ipv4(m.group(0)):
            raise SystemExit(f"FAIL: Hardcoded public IPv4 address {m.group(0)} found in {path}")

    # Detect non-placeholder HTTP(S) domains (allow RFC 2606 example.* and Apple/W3C DTDs)
    if path.suffix.lower() in {".swift", ".yml", ".plist", ".sh", ".py"}:
        for m in url_host_re.finditer(content):
            host = m.group(1)
            if not is_allowed_host(host):
                raise SystemExit(f"FAIL: Unexpected non-example domain '{host}' in {path}")

    for pat in external_patterns:
        if pat in content:
            raise SystemExit(f"FAIL: External forbidden pattern matched in {path}")

if source_json_path is not None:
    if not source_json_path.is_file():
        raise SystemExit(f"FAIL: source.json not found at {source_json_path}")
    raw = source_json_path.read_text(encoding="utf-8")
    data = json.loads(raw)
    assert "marketplaceID" not in raw, "source.json must not contain marketplaceID"
    for m in ipv4_re.finditer(raw):
        if is_public_ipv4(m.group(0)):
            raise SystemExit(f"FAIL: Public IPv4 {m.group(0)} in source.json")
    for app in data.get("apps", []):
        assert "marketplaceID" not in app, "app entry must not contain marketplaceID"
        perms = app.get("appPermissions") or {}
        assert (perms.get("entitlements") or []) == [], "appPermissions.entitlements must be empty"
        versions = app.get("versions") or []
        assert len(versions) >= 1, "versions must not be empty"
        for v in versions:
            assert "build" not in v, "version must not contain EU notarization 'build' key"
            assert re.fullmatch(r"[0-9a-f]{64}", v.get("sha256", "")), "invalid sha256"
            assert isinstance(v.get("size"), int) and v["size"] > 0, "invalid size"
PY
if [ -n "$SOURCE_JSON_PATH" ]; then
  echo "[OK] 7/7 Source, Keychain, IP/secret & SideStore source.json hygiene verified"
else
  echo "[OK] 7/7 Source, Keychain & IP/secret hygiene verified"
fi

echo "PASS: Sideload compliance redline verification succeeded."
