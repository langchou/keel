#!/usr/bin/env bash
# ==============================================================================
# Keel Headless Server (keel-server) — One-Line Installer, Enroller & Daemonizer
# ==============================================================================
# Installs `keel-server` (zero-GUI Tier-2 Super-Node), initializes its identity,
# optionally enrolls it into your Keel Connect Personal Mesh using a one-time
# EnrollTicketV2 URI, starts it as a background service (systemd or daemon),
# and verifies `/healthz`.
#
# Quick one-liner (GitHub public default, 0 API rate-limit):
#   curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \
#     | KEEL_ENROLL_TICKET='keel://enroll?v=2&t=...' bash
#
# Or with flags:
#   curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \
#     | bash -s -- --enroll 'keel://enroll?v=2&t=...' --host-name my-linux-box
#
# Self-hosted Gitea compatible:
#   curl -fsSL https://git.example.com/owner/keel/raw/branch/main/scripts/install-keel-server.sh \
#     | KEEL_GITEA_URL='https://git.example.com' KEEL_REPO='owner/keel' KEEL_ENROLL_TICKET='...' bash
# ==============================================================================

set -euo pipefail

main() {
SOURCE="${KEEL_SOURCE:-}"
SOURCE_EXPLICIT="false"
if [ -n "$SOURCE" ]; then
  SOURCE_EXPLICIT="true"
fi

GITHUB_URL="${KEEL_GITHUB_URL:-https://github.com}"
GITEA_URL="${KEEL_GITEA_URL:-}"
REPO="${KEEL_REPO:-${KEEL_GITEA_REPO:-langchou/keel}}"
VERSION="${KEEL_SERVER_VERSION:-latest}"
ENROLL_TICKET="${KEEL_ENROLL_TICKET:-}"
HOST_NAME="${KEEL_HOST_NAME:-}"
DATA_DIR="${KEEL_SERVER_DATA_DIR:-}"
LISTEN_ADDR="${KEEL_SERVER_LISTEN:-127.0.0.1:8790}"
RELAY_URL="${KEEL_RELAY_URL:-}"
PRIVACY_MODE="${KEEL_PRIVACY_MODE:-auto}"
BLOB_QUOTA_MB="${KEEL_BLOB_QUOTA_MB:-10240}"
LOCAL_BINARY="${KEEL_SERVER_BINARY:-}"
GITHUB_TOKEN_VAL="${KEEL_GITHUB_TOKEN:-}"
GITEA_TOKEN="${KEEL_GITEA_TOKEN:-}"
FORCE_USER_MODE="false"
NO_START="false"
FORCE_REINSTALL="false"
NO_SOURCE_FALLBACK="false"
SKIP_VERIFY="false"

log() {
  printf '[keel-install] %s\n' "$*"
}

warn() {
  printf '[keel-install] WARN: %s\n' "$*" >&2
}

die() {
  printf '[keel-install] ERROR: %s\n' "$*" >&2
  exit 1
}

usage() {
  cat <<'EOF'
Keel Server One-Line Installer & Enroller

Usage:
  curl -fsSL https://github.com/langchou/keel/releases/latest/download/install-keel-server.sh \
    | KEEL_ENROLL_TICKET='keel://enroll?v=2&t=...' bash

Options:
  --enroll, --ticket <URI>   One-time EnrollTicketV2 URI (or set KEEL_ENROLL_TICKET)
  --host-name <NAME>         Display name for this server (default: hostname)
  --data-dir <PATH>          Data directory (default: /var/lib/keel-server or ~/.keel-server)
  --listen <ADDR>            Loopback HTTP ops API address (default: 127.0.0.1:8790)
  --relay-url <URL>          Optional private iroh-relay HTTPS URL
  --privacy-mode <MODE>      auto | prefer-private-relay | direct-or-private-relay | lan-only
  --blob-quota-mb <MIB>      Encrypted hub blob quota in MiB (default: 10240)
  --source <github|gitea>    Release source protocol (default: github; auto-switches to gitea with --gitea-url)
  --version <TAG>            Release tag (e.g. v0.4.23) or 'latest' (default: latest)
  --github-url <URL>         GitHub base or mirror prefix URL (default: https://github.com)
  --gitea-url <URL>          Self-hosted Gitea base URL (e.g. https://git.example.com)
  --repo <OWNER/REPO>        Repository path (default: langchou/keel)
  --binary <PATH>            Install from a local prebuilt keel-server binary
  --user                     Install in non-root user mode (~/.local/bin + ~/.keel-server)
  --no-start                 Install, init & enroll without starting the daemon/service
  --force                    Reinstall binary even if keel-server is already present
  --no-source-fallback       Fail instead of building from source if prebuilt asset is missing
  --no-verify                Allow installing a release asset without SHA256SUMS.txt verification
  -h, --help                 Show this help message
EOF
}

while [ $# -gt 0 ]; do
  case "$1" in
    --enroll|--ticket)
      [ $# -ge 2 ] || die "$1 requires a value"
      ENROLL_TICKET="$2"
      shift 2
      ;;
    --host-name)
      [ $# -ge 2 ] || die "$1 requires a value"
      HOST_NAME="$2"
      shift 2
      ;;
    --data-dir)
      [ $# -ge 2 ] || die "$1 requires a value"
      DATA_DIR="$2"
      shift 2
      ;;
    --listen)
      [ $# -ge 2 ] || die "$1 requires a value"
      LISTEN_ADDR="$2"
      shift 2
      ;;
    --relay-url)
      [ $# -ge 2 ] || die "$1 requires a value"
      RELAY_URL="$2"
      shift 2
      ;;
    --privacy-mode)
      [ $# -ge 2 ] || die "$1 requires a value"
      PRIVACY_MODE="$2"
      shift 2
      ;;
    --blob-quota-mb)
      [ $# -ge 2 ] || die "$1 requires a value"
      BLOB_QUOTA_MB="$2"
      shift 2
      ;;
    --source)
      [ $# -ge 2 ] || die "$1 requires a value"
      SOURCE="$2"
      SOURCE_EXPLICIT="true"
      shift 2
      ;;
    --version)
      [ $# -ge 2 ] || die "$1 requires a value"
      VERSION="$2"
      shift 2
      ;;
    --github-url)
      [ $# -ge 2 ] || die "$1 requires a value"
      GITHUB_URL="$2"
      shift 2
      ;;
    --gitea-url)
      [ $# -ge 2 ] || die "$1 requires a value"
      GITEA_URL="$2"
      if [ "$SOURCE_EXPLICIT" != "true" ]; then
        SOURCE="gitea"
      fi
      shift 2
      ;;
    --repo)
      [ $# -ge 2 ] || die "$1 requires a value"
      REPO="$2"
      shift 2
      ;;
    --binary)
      [ $# -ge 2 ] || die "$1 requires a value"
      LOCAL_BINARY="$2"
      shift 2
      ;;
    --user)
      FORCE_USER_MODE="true"
      shift
      ;;
    --no-start)
      NO_START="true"
      shift
      ;;
    --force)
      FORCE_REINSTALL="true"
      shift
      ;;
    --no-source-fallback)
      NO_SOURCE_FALLBACK="true"
      shift
      ;;
    --no-verify)
      SKIP_VERIFY="true"
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      die "Unknown option: $1 (use --help for usage)"
      ;;
  esac
done

if [ -z "$SOURCE" ]; then
  if [ -n "$GITEA_URL" ]; then
    SOURCE="gitea"
  else
    SOURCE="github"
  fi
fi

case "$SOURCE" in
  github|gitea) ;;
  *) die "Invalid --source '${SOURCE}' (expected 'github' or 'gitea')" ;;
esac

GITHUB_URL="${GITHUB_URL%/}"
GITEA_URL="${GITEA_URL%/}"
REPO="${REPO#/}"
REPO="${REPO%/}"

reject_newlines() {
  local label="$1"
  local val="$2"
  case "$val" in
    *$'\n'*|*$'\r'*)
      die "${label} must not contain newline or carriage return characters"
      ;;
  esac
}

reject_newlines "source" "$SOURCE"
reject_newlines "github-url" "$GITHUB_URL"
reject_newlines "gitea-url" "$GITEA_URL"
reject_newlines "repo" "$REPO"
reject_newlines "version" "$VERSION"
reject_newlines "host-name" "$HOST_NAME"
reject_newlines "data-dir" "$DATA_DIR"
reject_newlines "listen" "$LISTEN_ADDR"
reject_newlines "relay-url" "$RELAY_URL"
reject_newlines "privacy-mode" "$PRIVACY_MODE"
reject_newlines "github-token" "$GITHUB_TOKEN_VAL"
reject_newlines "gitea-token" "$GITEA_TOKEN"

if ! printf '%s' "$REPO" | grep -Eq '^[A-Za-z0-9_.-]+/[A-Za-z0-9_.-]+$' || [[ "$REPO" == *".."* ]]; then
  die "Invalid --repo '${REPO}' (expected owner/repo)"
fi

if [ "$VERSION" != "latest" ]; then
  if ! printf '%s' "$VERSION" | grep -Eq '^[A-Za-z0-9._-]+$' || [[ "$VERSION" == -* ]] || [[ "$VERSION" == *".."* ]]; then
    die "Invalid --version '${VERSION}'"
  fi
fi

if [ "$SOURCE" = "gitea" ]; then
  [ -n "$GITEA_URL" ] || die "--source gitea requires --gitea-url <URL> or KEEL_GITEA_URL"
  case "$GITEA_URL" in
    http://*|https://*) ;;
    *) die "Invalid --gitea-url '${GITEA_URL}' (expected http:// or https://)" ;;
  esac
else
  [ -n "$GITHUB_URL" ] || GITHUB_URL="https://github.com"
  case "$GITHUB_URL" in
    http://*|https://*) ;;
    *) die "Invalid --github-url '${GITHUB_URL}' (expected http:// or https://)" ;;
  esac
fi

if [ -z "$HOST_NAME" ]; then
  HOST_NAME="$(hostname 2>/dev/null || uname -n 2>/dev/null || echo 'keel-linux-server')"
fi

# 1. Detect OS and CPU architecture
OS_RAW="$(uname -s)"
ARCH_RAW="$(uname -m)"

case "$OS_RAW" in
  Linux) OS="linux" ;;
  Darwin)
    OS="darwin"
    if [ -z "$LOCAL_BINARY" ]; then
      warn "Detected macOS (Darwin); prebuilt keel-server releases target Linux, will fall back to source build if needed."
    fi
    ;;
  *)
    die "Unsupported OS: ${OS_RAW}. keel-server targets Linux hosts."
    ;;
esac

case "$ARCH_RAW" in
  x86_64|amd64)
    ARCH="amd64"
    MANIFEST_ARCH="x86_64"
    ;;
  aarch64|arm64)
    ARCH="arm64"
    MANIFEST_ARCH="aarch64"
    ;;
  *)
    die "Unsupported CPU architecture: ${ARCH_RAW} (supported: x86_64/amd64, aarch64/arm64)"
    ;;
esac

# 2. Decide system vs user mode WITHOUT ever blocking on interactive sudo prompt
INSTALL_MODE="user"
SUDO=""
if [ "$FORCE_USER_MODE" != "true" ] && [ "$OS" = "linux" ]; then
  if [ "$(id -u)" -eq 0 ]; then
    INSTALL_MODE="system"
    SUDO=""
  elif [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1 && command -v sudo >/dev/null 2>&1 && sudo -n true 2>/dev/null; then
    INSTALL_MODE="system"
    SUDO="sudo -n"
  fi
fi

if [ "$INSTALL_MODE" = "system" ]; then
  BIN_DIR="/usr/local/bin"
  [ -n "$DATA_DIR" ] || DATA_DIR="/var/lib/keel-server"
else
  BIN_DIR="${HOME}/.local/bin"
  [ -n "$DATA_DIR" ] || DATA_DIR="${HOME}/.keel-server"
fi
BIN_PATH="${BIN_DIR}/keel-server"

run_priv() {
  if [ -n "$SUDO" ]; then
    $SUDO "$@"
  else
    "$@"
  fi
}

# HTTP helpers (curl / python3 / wget) — strictly enforce URL scheme/HTTPS downgrade
# protection, hide tokens from process argv, and NEVER forward Authorization cross-origin.
active_origin_url() {
  if [ "$SOURCE" = "gitea" ]; then
    printf '%s' "$GITEA_URL"
  else
    printf '%s' "$GITHUB_URL"
  fi
}

validate_safe_name() {
  local label="$1"
  local val="$2"
  if [ -z "$val" ]; then
    die "Missing required ${label} in release metadata"
  fi
  if ! printf '%s' "$val" | grep -Eq '^[A-Za-z0-9._-]+$' || [[ "$val" == -* ]] || [[ "$val" == .* ]] || [[ "$val" == *".."* ]]; then
    die "Unsafe ${label} '${val}' rejected"
  fi
}

validate_http_url() {
  local url="$1"
  local allow_http_override="${2:-false}"
  reject_newlines "url" "$url"
  case "$url" in
    *" "*|*$'\t'*|-*)
      die "Unsafe URL rejected: ${url}"
      ;;
  esac
  local origin
  origin="$(active_origin_url)"
  if [ "$allow_http_override" != "true" ]; then
    case "$origin" in
      https://*)
        case "$url" in
          https://*) ;;
          *) die "Refusing non-HTTPS URL when HTTPS source is configured: ${url}" ;;
        esac
        return 0
        ;;
    esac
  fi
  case "$url" in
    https://*|http://*) return 0 ;;
    *) die "Unsupported URL scheme rejected: ${url}" ;;
  esac
}

is_gitea_url() {
  [ -n "$GITEA_URL" ] || return 1
  case "$1" in
    "${GITEA_URL}"/*) return 0 ;;
    *) return 1 ;;
  esac
}

is_github_origin_url() {
  [ -n "$GITHUB_URL" ] || return 1
  case "$1" in
    "${GITHUB_URL}"/*) return 0 ;;
    *) return 1 ;;
  esac
}

rewrite_github_mirror_url() {
  local raw_url="$1"
  if [ "$GITHUB_URL" = "https://github.com" ] || [ -z "$raw_url" ]; then
    printf '%s' "$raw_url"
    return
  fi
  case "$raw_url" in
    https://github.com/*)
      local rest="${raw_url#https://github.com}"
      printf '%s%s' "$GITHUB_URL" "$rest"
      ;;
    http://github.com/*)
      local rest="${raw_url#http://github.com}"
      printf '%s%s' "$GITHUB_URL" "$rest"
      ;;
    *)
      printf '%s' "$raw_url"
      ;;
  esac
}

# Safe Python HTTP transport fallback (used when curl is absent so wget never leaks Authorization across redirects)
python_safe_fetch() {
  local url="$1"
  local dest="$2"
  local auth_header="$3"
  local origin
  origin="$(active_origin_url)"
  KEEL_HTTP_AUTH_HEADER="$auth_header" python3 - "$url" "$dest" "$origin" <<'PYEOF'
import os, sys, urllib.parse, urllib.request

url, dest, origin_url = sys.argv[1], sys.argv[2], sys.argv[3]
auth_header = os.environ.get("KEEL_HTTP_AUTH_HEADER", "")
origin = urllib.parse.urlparse(origin_url)
require_https = origin.scheme.lower() == "https" or urllib.parse.urlparse(url).scheme.lower() == "https"

def same_origin(target):
    u = urllib.parse.urlparse(target)
    return (
        u.scheme.lower() == origin.scheme.lower()
        and (u.hostname or "").lower() == (origin.hostname or "").lower()
        and (u.port or (443 if u.scheme.lower() == "https" else 80))
        == (origin.port or (443 if origin.scheme.lower() == "https" else 80))
    )

def check_url(target):
    u = urllib.parse.urlparse(target)
    if u.scheme.lower() not in ("http", "https"):
        raise SystemExit(f"Unsafe URL scheme: {u.scheme}")
    if require_https and u.scheme.lower() != "https":
        raise SystemExit("Refusing HTTPS -> HTTP redirect downgrade")

class SafeRedirect(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, req, fp, code, msg, headers, newurl):
        resolved = urllib.parse.urljoin(req.full_url, newurl)
        check_url(resolved)
        new_req = super().redirect_request(req, fp, code, msg, headers, resolved)
        if new_req is not None and not same_origin(resolved):
            new_req.remove_header("Authorization")
        return new_req

check_url(url)
opener = urllib.request.OpenerDirector()
opener.add_handler(urllib.request.HTTPHandler())
opener.add_handler(urllib.request.HTTPSHandler())
opener.add_handler(SafeRedirect())
opener.add_handler(urllib.request.HTTPErrorProcessor())

req = urllib.request.Request(url, headers={"User-Agent": "keel-server-installer/1.0"})
if auth_header and same_origin(url):
    req.add_header("Authorization", auth_header)

with opener.open(req, timeout=120) as resp:
    if dest == "-":
        while True:
            chunk = resp.read(65536)
            if not chunk:
                break
            sys.stdout.buffer.write(chunk)
    else:
        with open(dest, "wb") as out:
            while True:
                chunk = resp.read(1048576)
                if not chunk:
                    break
                out.write(chunk)
PYEOF
}

resolve_auth_header_for_url() {
  local url="$1"
  if [ "$SOURCE" = "gitea" ] && [ -n "$GITEA_TOKEN" ] && is_gitea_url "$url"; then
    printf 'token %s' "$GITEA_TOKEN"
  elif [ "$SOURCE" = "github" ] && [ -n "$GITHUB_TOKEN_VAL" ] && is_github_origin_url "$url"; then
    printf 'Bearer %s' "$GITHUB_TOKEN_VAL"
  fi
}

run_curl_request() {
  local url="$1"
  local dest="$2"
  local auth_header="$3"
  local origin
  origin="$(active_origin_url)"
  local proto_spec="=http,https"
  case "$origin" in
    https://*) proto_spec="=https" ;;
  esac
  case "$url" in
    https://*) proto_spec="=https" ;;
  esac

  local curl_args=(-fsSL --proto "$proto_spec" --proto-redir "$proto_spec")
  if [ -n "$dest" ]; then
    curl_args+=(-o "$dest")
  fi

  if [ -n "$auth_header" ]; then
    local cfg_file="${TMP_DIR}/curl-auth.$$.cfg"
    (
      umask 077
      local escaped="${auth_header//\\/\\\\}"
      escaped="${escaped//\"/\\\"}"
      printf 'header = "Authorization: %s"\n' "$escaped" > "$cfg_file"
    )
    local rc=0
    curl "${curl_args[@]}" -K "$cfg_file" -- "$url" || rc=$?
    rm -f "$cfg_file"
    return "$rc"
  fi

  curl "${curl_args[@]}" -- "$url"
}

run_wget_request() {
  local url="$1"
  local dest="$2"
  local auth_header="$3"
  local wget_args=()
  if [ -n "$dest" ]; then
    wget_args=(-qO "$dest")
  else
    wget_args=(-qO-)
  fi

  local need_https="false"
  case "$(active_origin_url)" in
    https://*) need_https="true" ;;
  esac
  case "$url" in
    https://*) need_https="true" ;;
  esac

  if [ "$need_https" = "true" ]; then
    # Capture help output first to avoid SIGPIPE under `set -euo pipefail`.
    local wget_help=""
    wget_help="$(wget --help 2>&1 || true)"
    case "$wget_help" in
      *--https-only*) wget_args+=(--https-only) ;;
    esac
  fi

  if [ -n "$auth_header" ]; then
    # Never allow wget to replay Authorization across redirects.
    wget_args+=(--max-redirect=0 --header="Authorization: ${auth_header}")
  fi

  wget "${wget_args[@]}" -- "$url"
}

http_get_stdout() {
  local url="$1"
  validate_http_url "$url"
  local auth_header
  auth_header="$(resolve_auth_header_for_url "$url")"
  if command -v curl >/dev/null 2>&1; then
    run_curl_request "$url" "" "$auth_header"
  elif [ -n "$auth_header" ] && command -v python3 >/dev/null 2>&1; then
    python_safe_fetch "$url" "-" "$auth_header"
  elif command -v wget >/dev/null 2>&1; then
    run_wget_request "$url" "" "$auth_header"
  else
    die "Neither curl nor wget is installed. Please install curl first."
  fi
}

http_download() {
  local url="$1"
  local dest="$2"
  validate_http_url "$url"
  local auth_header
  auth_header="$(resolve_auth_header_for_url "$url")"
  if command -v curl >/dev/null 2>&1; then
    run_curl_request "$url" "$dest" "$auth_header"
  elif [ -n "$auth_header" ] && command -v python3 >/dev/null 2>&1; then
    python_safe_fetch "$url" "$dest" "$auth_header"
  elif command -v wget >/dev/null 2>&1; then
    run_wget_request "$url" "$dest" "$auth_header"
  else
    die "Neither curl nor wget is installed."
  fi
}

sha256_file() {
  local file="$1"
  if command -v sha256sum >/dev/null 2>&1; then
    sha256sum "$file" | awk '{print tolower($1)}'
  elif command -v shasum >/dev/null 2>&1; then
    shasum -a 256 "$file" | awk '{print tolower($1)}'
  else
    echo ""
  fi
}

TMP_DIR="$(mktemp -d 2>/dev/null || mktemp -d -t keel-server-install)"
cleanup() {
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

install_binary_file() {
  local src="$1"
  [ -f "$src" ] || die "Binary not found at: $src"
  run_priv mkdir -p "$BIN_DIR"
  if command -v install >/dev/null 2>&1; then
    run_priv install -m 0755 "$src" "$BIN_PATH"
  else
    run_priv cp "$src" "$BIN_PATH"
    run_priv chmod 0755 "$BIN_PATH"
  fi
  log "Installed keel-server -> ${BIN_PATH}"
}

build_from_source() {
  local ref="$1"
  if [ "$NO_SOURCE_FALLBACK" = "true" ]; then
    die "No prebuilt keel-server binary found for ${OS}-${ARCH} and --no-source-fallback was set."
  fi

  log "Falling back to building keel-server from source (source=${SOURCE}, ref=${ref})..."

  # Ensure C toolchain exists (needed by bundled sqlite3 / ring)
  if ! command -v cc >/dev/null 2>&1 && ! command -v gcc >/dev/null 2>&1; then
    if [ "$INSTALL_MODE" = "system" ] && command -v apt-get >/dev/null 2>&1; then
      log "Installing build-essential & pkg-config via apt-get..."
      run_priv apt-get update -qq
      run_priv env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends build-essential pkg-config ca-certificates
    else
      die "C compiler (gcc/cc) is required to build keel-server from source. Install build-essential / gcc and retry."
    fi
  fi

  # Ensure Cargo/Rust toolchain exists
  export PATH="${HOME}/.cargo/bin:${PATH}"
  if ! command -v cargo >/dev/null 2>&1; then
    log "Rust toolchain not found; installing minimal rustup stable..."
    http_get_stdout "https://sh.rustup.rs" | sh -s -- -y --profile minimal --default-toolchain stable
    export PATH="${HOME}/.cargo/bin:${PATH}"
  fi
  command -v cargo >/dev/null 2>&1 || die "cargo still unavailable after rustup install."

  local src_tar="${TMP_DIR}/keel-src.tar.gz"
  if [ "$SOURCE" = "github" ]; then
    local src_url
    if [ "$ref" = "main" ]; then
      src_url="${GITHUB_URL}/${REPO}/archive/refs/heads/main.tar.gz"
    else
      src_url="${GITHUB_URL}/${REPO}/archive/refs/tags/${ref}.tar.gz"
    fi
    log "Downloading GitHub source archive: ${src_url}"
    if ! http_download "$src_url" "$src_tar"; then
      log "Tag archive ${ref} unavailable; trying main branch archive..."
      http_download "${GITHUB_URL}/${REPO}/archive/refs/heads/main.tar.gz" "$src_tar"
    fi
  else
    local src_url="${GITEA_URL}/${REPO}/archive/${ref}.tar.gz"
    log "Downloading Gitea source archive: ${src_url}"
    if ! http_download "$src_url" "$src_tar"; then
      log "Tag archive ${ref} unavailable; trying main branch archive..."
      http_download "${GITEA_URL}/${REPO}/archive/main.tar.gz" "$src_tar"
    fi
  fi

  mkdir -p "${TMP_DIR}/src"
  tar -xzf "$src_tar" -C "${TMP_DIR}/src"
  local manifest
  manifest="$(find "${TMP_DIR}/src" -maxdepth 4 -path '*/crates/keel-server/Cargo.toml' | head -n 1)"
  [ -n "$manifest" ] || die "Could not locate crates/keel-server/Cargo.toml in source archive."

  log "Compiling keel-server (release, headless, zero GUI deps) — this takes 1-3 minutes..."
  CARGO_PROFILE_RELEASE_DEBUG=0 CARGO_INCREMENTAL=0 \
    cargo build --release --manifest-path "$manifest" --bin keel-server

  local built_bin
  built_bin="$(dirname "$manifest")/target/release/keel-server"
  [ -x "$built_bin" ] || die "Compiled keel-server binary not found at ${built_bin}"
  install_binary_file "$built_bin"
}

verify_and_extract_tarball() {
  local tar_path="$1"
  local asset_name="$2"
  local tag_name="$3"
  local sums_url="$4"
  local manifest_sha="$5"

  if [ "$SKIP_VERIFY" = "true" ]; then
    warn "--no-verify set; skipping SHA256 verification for ${asset_name}."
  else
    local expected=""
    if [ -n "$sums_url" ]; then
      local sums_path="${TMP_DIR}/SHA256SUMS.txt"
      http_download "$sums_url" "$sums_path" || die "Failed to download SHA256SUMS.txt for integrity verification (${sums_url})."
      expected="$(awk -v name="$asset_name" '{
        h = tolower($1);
        f = $2;
        sub(/^\*/, "", f);
        sub(/^\.\//, "", f);
        n = split(f, parts, "/");
        base = parts[n];
        if (base == name) { print h; exit }
      }' "$sums_path")"
      [ -n "$expected" ] || die "SHA256SUMS.txt did not contain an entry for ${asset_name}."
      if [ -n "$manifest_sha" ]; then
        local manifest_lower
        manifest_lower="$(printf '%s' "$manifest_sha" | tr '[:upper:]' '[:lower:]')"
        if [ "$manifest_lower" != "$expected" ]; then
          die "SHA256 mismatch between latest.json (${manifest_lower}) and SHA256SUMS.txt (${expected}) for ${asset_name}!"
        fi
      fi
    else
      die "Release ${tag_name:-unknown} is missing SHA256SUMS.txt; refusing unverified binary (pass --no-verify to override)."
    fi

    local actual
    actual="$(sha256_file "$tar_path")"
    if [ -n "$actual" ]; then
      if [ "$expected" != "$actual" ]; then
        die "SHA256 verification failed for ${asset_name}! expected=${expected} actual=${actual}"
      fi
      log "SHA256 verified (${actual:0:16}...)"
    else
      die "Neither sha256sum nor shasum found; pass --no-verify to bypass checksum verification."
    fi
  fi

  mkdir -p "${TMP_DIR}/bin"
  tar -xzf "$tar_path" -C "${TMP_DIR}/bin"
  local extracted="${TMP_DIR}/bin/keel-server"
  [ -f "$extracted" ] || extracted="$(find "${TMP_DIR}/bin" -type f -name 'keel-server' | head -n 1)"
  [ -f "$extracted" ] || die "Archive ${asset_name} did not contain a keel-server binary."
  install_binary_file "$extracted"
}

check_already_installed_version() {
  local tag_name="$1"
  if [ "$FORCE_REINSTALL" != "true" ] && [ -x "$BIN_PATH" ] && [ -n "$tag_name" ]; then
    local clean_tag="${tag_name#v}"
    local installed_ver
    installed_ver="$("$BIN_PATH" --version 2>/dev/null || true)"
    local installed_num
    installed_num="$(printf '%s' "$installed_ver" | awk '{print $NF}')"
    if [ "$installed_num" = "$clean_tag" ] || [ "$installed_num" = "v${clean_tag}" ]; then
      log "keel-server ${clean_tag} is already installed at ${BIN_PATH} (skipping download; pass --force to reinstall)."
      return 0
    fi
  fi
  return 1
}

resolve_and_install_github() {
  local tag_name=""
  local asset_name=""
  local asset_url=""
  local sums_url=""
  local manifest_sha=""

  if [ "$VERSION" = "latest" ]; then
    # Static latest.json download: 0 GitHub API calls, 0 rate-limit consumption.
    local manifest_url="${GITHUB_URL}/${REPO}/releases/latest/download/latest.json"
    log "Querying GitHub static release manifest: ${manifest_url}"
    local manifest_json=""
    if ! manifest_json="$(http_get_stdout "$manifest_url" 2>/dev/null)"; then
      warn "Could not fetch static latest.json at ${manifest_url}."
      build_from_source "main"
      return
    fi

    if command -v python3 >/dev/null 2>&1; then
      local manifest_file="${TMP_DIR}/latest.json"
      printf '%s' "$manifest_json" > "$manifest_file"
      local parsed
      parsed="$(python3 - "$OS" "$ARCH" "$MANIFEST_ARCH" "$manifest_file" <<'PYEOF'
import json, os, sys
os_name, arch, manifest_arch, json_path = sys.argv[1], sys.argv[2], sys.argv[3], sys.argv[4]
with open(json_path, "r", encoding="utf-8") as fh:
    data = json.load(fh)
ver = str(data.get("version") or "").strip().lstrip("vV")
tag = str(data.get("tag") or "").strip() or (f"v{ver}" if ver else "")
platforms = data.get("platforms") or {}
entry = None
for key in (f"{os_name}-{manifest_arch}", f"{os_name}-{arch}"):
    cand = platforms.get(key)
    if isinstance(cand, dict) and cand.get("url"):
        entry = cand
        break
if entry is None:
    target_suffix = f"-{os_name}-{arch}.tar.gz"
    for cand in platforms.values():
        if not isinstance(cand, dict):
            continue
        name = str(cand.get("name") or "")
        url = str(cand.get("url") or "")
        if (name.startswith("keel-server-") and name.endswith(target_suffix)) or url.endswith(target_suffix):
            entry = cand
            break
matched_name, matched_url, matched_sha = "", "", ""
if entry:
    matched_url = str(entry.get("url") or "").strip()
    matched_name = str(entry.get("name") or "").strip() or os.path.basename(matched_url.split("?", 1)[0])
    matched_sha = str(entry.get("sha256") or "").strip().lower()
for field in (tag, matched_name, matched_url, matched_sha):
    if "\n" in field or "\r" in field:
        raise SystemExit("Unsafe newline in latest.json metadata field")
print(tag)
print(matched_name)
print(matched_url)
print(matched_sha)
PYEOF
)"
      tag_name="$(printf '%s\n' "$parsed" | sed -n '1p')"
      asset_name="$(printf '%s\n' "$parsed" | sed -n '2p')"
      asset_url="$(printf '%s\n' "$parsed" | sed -n '3p')"
      manifest_sha="$(printf '%s\n' "$parsed" | sed -n '4p')"
    else
      # Pure shell fallback when python3 is unavailable
      tag_name="$(printf '%s' "$manifest_json" | grep -oE '"tag"[[:space:]]*:[[:space:]]*"[^"]+"' | head -n 1 | sed -E 's/.*"([^"]+)"$/\1/' || true)"
      if [ -z "$tag_name" ]; then
        local ver_only
        ver_only="$(printf '%s' "$manifest_json" | grep -oE '"version"[[:space:]]*:[[:space:]]*"[^"]+"' | head -n 1 | sed -E 's/.*"([^"]+)"$/\1/' || true)"
        [ -n "$ver_only" ] && tag_name="v${ver_only#v}"
      fi
      asset_url="$(printf '%s' "$manifest_json" | grep -oE '"url"[[:space:]]*:[[:space:]]*"[^"]*keel-server-[^"]*-'"${OS}"'-'"${ARCH}"'\.tar\.gz(\?[^"]*)?"' | head -n 1 | sed -E 's/.*"([^"]+)"$/\1/' || true)"
      if [ -n "$asset_url" ]; then
        asset_name="${asset_url%%\?*}"
        asset_name="${asset_name##*/}"
      fi
    fi

    if [ -n "$tag_name" ]; then
      validate_safe_name "release tag" "$tag_name"
    fi
    if [ -n "$asset_url" ]; then
      validate_safe_name "asset filename" "$asset_name"
      asset_url="$(rewrite_github_mirror_url "$asset_url")"
      validate_http_url "$asset_url"
    fi
    if [ -n "$tag_name" ]; then
      sums_url="${GITHUB_URL}/${REPO}/releases/download/${tag_name}/SHA256SUMS.txt"
    else
      sums_url="${GITHUB_URL}/${REPO}/releases/latest/download/SHA256SUMS.txt"
    fi

    if check_already_installed_version "$tag_name"; then
      return
    fi

    if [ -n "$asset_url" ]; then
      local tar_path="${TMP_DIR}/release-asset.tar.gz"
      log "Downloading prebuilt binary ${asset_name} (${tag_name:-latest})..."
      http_download "$asset_url" "$tar_path"
      verify_and_extract_tarball "$tar_path" "$asset_name" "$tag_name" "$sums_url" "$manifest_sha"
    else
      warn "Prebuilt binary keel-server-*-${OS}-${ARCH}.tar.gz not found in latest.json (${tag_name:-unknown})."
      build_from_source "${tag_name:-main}"
    fi
  else
    # Explicit version tag: direct GitHub Release asset URL (0 API calls).
    tag_name="$VERSION"
    local clean_ver="${VERSION#v}"
    asset_name="keel-server-${clean_ver}-${OS}-${ARCH}.tar.gz"
    asset_url="${GITHUB_URL}/${REPO}/releases/download/${tag_name}/${asset_name}"
    sums_url="${GITHUB_URL}/${REPO}/releases/download/${tag_name}/SHA256SUMS.txt"

    if check_already_installed_version "$tag_name"; then
      return
    fi

    local tar_path="${TMP_DIR}/release-asset.tar.gz"
    log "Downloading prebuilt binary directly: ${asset_url}"
    if http_download "$asset_url" "$tar_path" 2>/dev/null; then
      verify_and_extract_tarball "$tar_path" "$asset_name" "$tag_name" "$sums_url" ""
    else
      warn "Prebuilt binary ${asset_name} unavailable at ${asset_url}."
      build_from_source "$tag_name"
    fi
  fi
}

resolve_and_install_gitea() {
  local api_url
  if [ "$VERSION" = "latest" ]; then
    api_url="${GITEA_URL}/api/v1/repos/${REPO}/releases/latest"
  else
    api_url="${GITEA_URL}/api/v1/repos/${REPO}/releases/tags/${VERSION}"
  fi

  log "Querying Gitea release metadata: ${api_url}"
  local rel_json=""
  if rel_json="$(http_get_stdout "$api_url" 2>/dev/null)"; then
    :
  else
    warn "Could not query release metadata at ${api_url}."
    build_from_source "$([ "$VERSION" = "latest" ] && echo "main" || echo "$VERSION")"
    return
  fi

  local tag_name=""
  local asset_name=""
  local asset_url=""
  local sums_url=""

  if command -v python3 >/dev/null 2>&1; then
    local rel_json_file="${TMP_DIR}/release.json"
    printf '%s' "$rel_json" > "$rel_json_file"
    local parsed
    parsed="$(python3 - "$OS" "$ARCH" "$rel_json_file" <<'PYEOF'
import json, sys
os_name, arch, json_path = sys.argv[1], sys.argv[2], sys.argv[3]
with open(json_path, "r", encoding="utf-8") as fh:
    data = json.load(fh)
tag = data.get("tag_name", "")
assets = data.get("assets") or []
target_suffix = f"-{os_name}-{arch}.tar.gz"
matched_name, matched_url, sums_url = "", "", ""
for a in assets:
    name = a.get("name") or ""
    url = a.get("browser_download_url") or ""
    if name == "SHA256SUMS.txt":
        sums_url = url
    if name.startswith("keel-server-") and name.endswith(target_suffix):
        matched_name, matched_url = name, url
for field in (tag, matched_name, matched_url, sums_url):
    if "\n" in field or "\r" in field:
        raise SystemExit("Unsafe newline in release.json metadata field")
print(tag)
print(matched_name)
print(matched_url)
print(sums_url)
PYEOF
)"
    tag_name="$(printf '%s\n' "$parsed" | sed -n '1p')"
    asset_name="$(printf '%s\n' "$parsed" | sed -n '2p')"
    asset_url="$(printf '%s\n' "$parsed" | sed -n '3p')"
    sums_url="$(printf '%s\n' "$parsed" | sed -n '4p')"
  else
    # Pure shell fallback when python3 is unavailable
    tag_name="$(printf '%s' "$rel_json" | grep -oE '"tag_name"[[:space:]]*:[[:space:]]*"[^"]+"' | head -n 1 | sed -E 's/.*"([^"]+)"$/\1/' || true)"
    asset_url="$(printf '%s' "$rel_json" | grep -oE '"browser_download_url"[[:space:]]*:[[:space:]]*"[^"]*keel-server-[^"]*-'"${OS}"'-'"${ARCH}"'\.tar\.gz(\?[^"]*)?"' | head -n 1 | sed -E 's/.*"([^"]+)"$/\1/' || true)"
    if [ -n "$asset_url" ]; then
      asset_name="${asset_url%%\?*}"
      asset_name="${asset_name##*/}"
    fi
    sums_url="$(printf '%s' "$rel_json" | grep -oE '"browser_download_url"[[:space:]]*:[[:space:]]*"[^"]*SHA256SUMS\.txt(\?[^"]*)?"' | head -n 1 | sed -E 's/.*"([^"]+)"$/\1/' || true)"
  fi

  if [ -n "$tag_name" ]; then
    validate_safe_name "release tag" "$tag_name"
  fi
  if [ -n "$asset_url" ]; then
    validate_safe_name "asset filename" "$asset_name"
    validate_http_url "$asset_url"
  fi
  if [ -n "$sums_url" ]; then
    validate_http_url "$sums_url"
  fi

  if check_already_installed_version "$tag_name"; then
    return
  fi

  if [ -n "$asset_url" ]; then
    local tar_path="${TMP_DIR}/release-asset.tar.gz"
    log "Downloading prebuilt binary ${asset_name} (${tag_name})..."
    http_download "$asset_url" "$tar_path"
    verify_and_extract_tarball "$tar_path" "$asset_name" "$tag_name" "$sums_url" ""
  else
    warn "Prebuilt binary keel-server-*-${OS}-${ARCH}.tar.gz not found in release ${tag_name:-unknown}."
    build_from_source "${tag_name:-main}"
  fi
}

resolve_and_install_binary() {
  if [ -n "$LOCAL_BINARY" ]; then
    log "Installing from local binary: ${LOCAL_BINARY}"
    install_binary_file "$LOCAL_BINARY"
    return
  fi

  if [ "$FORCE_REINSTALL" != "true" ] && [ -x "$BIN_PATH" ] && [ "$VERSION" = "latest" ]; then
    local existing_ver
    existing_ver="$("$BIN_PATH" --version 2>/dev/null || true)"
    if [ -n "$existing_ver" ]; then
      log "Existing binary detected (${existing_ver}); checking latest release..."
    fi
  fi

  if [ "$SOURCE" = "github" ]; then
    resolve_and_install_github
  else
    resolve_and_install_gitea
  fi
}

log "Target: source=${SOURCE} repo=${REPO} os=${OS} arch=${ARCH} mode=${INSTALL_MODE} host=${HOST_NAME} data_dir=${DATA_DIR}"

# 3. Install binary
resolve_and_install_binary

# 4. Prepare data directory and service user (system + systemd mode)
USE_SYSTEMD="false"
if [ "$INSTALL_MODE" = "system" ] && [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
  USE_SYSTEMD="true"
fi

SERVICE_USER=""
if [ "$USE_SYSTEMD" = "true" ]; then
  if id -u keel >/dev/null 2>&1; then
    SERVICE_USER="keel"
  elif command -v useradd >/dev/null 2>&1; then
    run_priv useradd --system --home-dir "$DATA_DIR" --shell /usr/sbin/nologin keel 2>/dev/null || true
    if id -u keel >/dev/null 2>&1; then
      SERVICE_USER="keel"
    fi
  fi
fi

case "$DATA_DIR" in
  ""|"/"|"/etc"|"/usr"|"/var"|"/bin"|"/sbin"|"/root"|"$HOME")
    die "Refusing unsafe --data-dir path: '${DATA_DIR}' (use a dedicated subdirectory such as /var/lib/keel-server or ~/.keel-server)"
    ;;
esac

if [ "$INSTALL_MODE" = "system" ]; then
  run_priv mkdir -p "$DATA_DIR" /etc/keel-server
  if [ -n "$SERVICE_USER" ]; then
    run_priv chown -R "${SERVICE_USER}:${SERVICE_USER}" "$DATA_DIR"
  fi
  run_priv chmod 0700 "$DATA_DIR"
else
  mkdir -p "$DATA_DIR"
  chmod 0700 "$DATA_DIR"
fi

run_as_service_user() {
  if [ "$INSTALL_MODE" = "system" ] && [ -n "$SERVICE_USER" ]; then
    if [ "$(id -u)" -eq 0 ]; then
      if command -v runuser >/dev/null 2>&1; then
        runuser -u "$SERVICE_USER" -- "$@"
      else
        su -s /bin/sh "$SERVICE_USER" -c 'exec "$@"' sh "$@"
      fi
    else
      sudo -n -u "$SERVICE_USER" "$@"
    fi
  elif [ "$INSTALL_MODE" = "system" ] && [ -n "$SUDO" ]; then
    $SUDO "$@"
  else
    "$@"
  fi
}

# 5. Initialize keel-server (idempotent)
log "Initializing keel-server identity & SQLite hub..."
INIT_ARGS=(--data-dir "$DATA_DIR" init --host-name "$HOST_NAME" --listen "$LISTEN_ADDR" --privacy-mode "$PRIVACY_MODE" --blob-quota-mb "$BLOB_QUOTA_MB")
if [ -n "$RELAY_URL" ]; then
  INIT_ARGS+=(--relay-url "$RELAY_URL")
fi
run_as_service_user "$BIN_PATH" "${INIT_ARGS[@]}"

# 6. Enroll into Personal Mesh if a ticket was provided (via stdin, never CLI argv)
if [ -n "$ENROLL_TICKET" ]; then
  log "Enrolling Super-Node into Personal Mesh..."
  printf '%s\n' "$ENROLL_TICKET" | run_as_service_user "$BIN_PATH" --data-dir "$DATA_DIR" enroll --ticket-stdin --host-name "$HOST_NAME" --privacy-mode "$PRIVACY_MODE"
  # Clear sensitive one-time ticket from script memory immediately
  ENROLL_TICKET=""
  unset KEEL_ENROLL_TICKET || true
else
  warn "No enrollment ticket supplied (set KEEL_ENROLL_TICKET or pass --enroll <uri>). Skipping enroll step."
fi

# 7. Start & persist service
SERVICE_MGR="none"

start_nohup_daemon() {
  local pid_file="${DATA_DIR}/keel-server.pid"
  local log_file="${DATA_DIR}/keel-server.log"

  if [ -f "$pid_file" ]; then
    local old_pid
    old_pid="$(cat "$pid_file" 2>/dev/null || true)"
    if [ -n "$old_pid" ] && kill -0 "$old_pid" 2>/dev/null; then
      local old_comm
      old_comm="$(ps -p "$old_pid" -o comm= 2>/dev/null || true)"
      if printf '%s' "$old_comm" | grep -qi 'keel'; then
        log "Stopping previous keel-server process (pid=${old_pid})..."
        kill "$old_pid" 2>/dev/null || true
        sleep 1
      else
        warn "Ignoring stale pid file (${old_pid} belongs to '${old_comm:-unknown}', not keel-server)."
      fi
    fi
  fi

  local run_args=(--data-dir "$DATA_DIR" run --listen "$LISTEN_ADDR" --privacy-mode "$PRIVACY_MODE")
  if [ -n "$RELAY_URL" ]; then
    run_args+=(--relay-url "$RELAY_URL")
  fi

  nohup "$BIN_PATH" "${run_args[@]}" >> "$log_file" 2>&1 < /dev/null &
  local new_pid=$!
  printf '%s\n' "$new_pid" > "$pid_file"
  SERVICE_MGR="nohup (pid=${new_pid}, log=${log_file})"
  log "Started keel-server background daemon (pid=${new_pid}, log=${log_file})"
}

if [ "$NO_START" = "true" ]; then
  log "--no-start set; skipping daemon startup."
elif [ ! -f "${DATA_DIR}/super_node_cert.json" ] && [ ! -f "${DATA_DIR}/cert_bundle.json" ] && ! run_as_service_user test -f "${DATA_DIR}/super_node_cert.json" 2>/dev/null && ! run_as_service_user test -f "${DATA_DIR}/cert_bundle.json" 2>/dev/null; then
  warn "Super-Node is not enrolled yet (missing ${DATA_DIR}/super_node_cert.json). Enroll first before starting daemon."
else
  if [ "$INSTALL_MODE" = "system" ] && [ -d /run/systemd/system ] && command -v systemctl >/dev/null 2>&1; then
    UNIT_PATH="/etc/systemd/system/keel-server.service"
    UNIT_TMP="${TMP_DIR}/keel-server.service"
    SVC_USER_LINE=""
    if [ -n "$SERVICE_USER" ]; then
      SVC_USER_LINE="$(printf 'User=%s\nGroup=%s' "$SERVICE_USER" "$SERVICE_USER")"
    fi
    RELAY_ENV_LINE=""
    if [ -n "$RELAY_URL" ]; then
      RELAY_ENV_LINE="Environment=KEEL_RELAY_URL=${RELAY_URL}"
    fi
    cat > "$UNIT_TMP" <<EOF
[Unit]
Description=Keel Tier-2 Headless Super-Node (Hub Mailbox, Lease Witness, Shared BOTs)
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
${SVC_USER_LINE}
WorkingDirectory=${DATA_DIR}
EnvironmentFile=-/etc/keel-server/env
Environment=RUST_LOG=keel_server=info,keel_mesh=info
Environment=KEEL_SERVER_DATA_DIR=${DATA_DIR}
Environment=KEEL_PRIVACY_MODE=${PRIVACY_MODE}
${RELAY_ENV_LINE}
ExecStart=${BIN_PATH} --data-dir ${DATA_DIR} run --listen ${LISTEN_ADDR}
Restart=on-failure
RestartSec=5
LimitNOFILE=65536
NoNewPrivileges=yes
PrivateTmp=yes

[Install]
WantedBy=multi-user.target
EOF
    run_priv install -m 0644 "$UNIT_TMP" "$UNIT_PATH"
    run_priv systemctl daemon-reload
    run_priv systemctl enable keel-server.service >/dev/null 2>&1 || true
    run_priv systemctl restart keel-server.service
    SERVICE_MGR="systemd (keel-server.service)"
    log "Enabled and started systemd service: keel-server.service"
  elif [ "$INSTALL_MODE" = "user" ] && command -v systemctl >/dev/null 2>&1 && systemctl --user status >/dev/null 2>&1; then
    USER_UNIT_DIR="${HOME}/.config/systemd/user"
    mkdir -p "$USER_UNIT_DIR"
    RELAY_ENV_LINE=""
    if [ -n "$RELAY_URL" ]; then
      RELAY_ENV_LINE="Environment=KEEL_RELAY_URL=${RELAY_URL}"
    fi
    cat > "${USER_UNIT_DIR}/keel-server.service" <<EOF
[Unit]
Description=Keel Tier-2 Headless Super-Node (User Service)
After=network-online.target

[Service]
Type=simple
WorkingDirectory=${DATA_DIR}
Environment=RUST_LOG=keel_server=info,keel_mesh=info
Environment=KEEL_SERVER_DATA_DIR=${DATA_DIR}
Environment=KEEL_PRIVACY_MODE=${PRIVACY_MODE}
${RELAY_ENV_LINE}
ExecStart=${BIN_PATH} --data-dir ${DATA_DIR} run --listen ${LISTEN_ADDR}
Restart=on-failure
RestartSec=5

[Install]
WantedBy=default.target
EOF
    systemctl --user daemon-reload
    systemctl --user enable keel-server.service >/dev/null 2>&1 || true
    systemctl --user restart keel-server.service
    if command -v loginctl >/dev/null 2>&1; then
      local current_user="${USER:-$(id -un 2>/dev/null || true)}"
      if [ -n "$current_user" ]; then
        loginctl enable-linger "$current_user" >/dev/null 2>&1 || true
      fi
    fi
    SERVICE_MGR="systemd --user (keel-server.service)"
    log "Enabled and started user systemd service: keel-server.service"
  else
    start_nohup_daemon
  fi

  # 8. Health check on loopback /healthz (bypass any HTTP_PROXY env var)
  HEALTH_URL="http://${LISTEN_ADDR}/healthz"
  HEALTH_OK="false"
  for _ in 1 2 3 4 5 6 7 8 9 10; do
    if command -v curl >/dev/null 2>&1; then
      if curl -fsS --noproxy '*' --max-time 2 "$HEALTH_URL" >/dev/null 2>&1; then
        HEALTH_OK="true"
        break
      fi
    elif command -v wget >/dev/null 2>&1; then
      if wget -qO- --no-proxy -T 2 "$HEALTH_URL" >/dev/null 2>&1; then
        HEALTH_OK="true"
        break
      fi
    fi
    sleep 1
  done

  if [ "$HEALTH_OK" = "true" ]; then
    log "Health check OK: ${HEALTH_URL}"
  else
    warn "keel-server did not answer ${HEALTH_URL} within 10s. Check service logs."
  fi
fi

# 9. Print concise final status summary
echo ""
log "=== Keel Server Summary ==="
log "  Source      : ${SOURCE} (${REPO})"
log "  Binary      : ${BIN_PATH}"
log "  Data Dir    : ${DATA_DIR}"
log "  Service     : ${SERVICE_MGR}"
run_as_service_user "$BIN_PATH" --data-dir "$DATA_DIR" status || true
if [ "$INSTALL_MODE" = "user" ] && ! printf '%s' ":${PATH}:" | grep -Fq ":${BIN_DIR}:"; then
  log "Tip: add ${BIN_DIR} to your PATH (export PATH=\"${BIN_DIR}:\$PATH\")"
fi
}

main "$@"
