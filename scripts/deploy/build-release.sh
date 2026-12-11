#!/usr/bin/env bash
set -euo pipefail

if [[ -n "${BASH_SOURCE[0]:-}" ]]; then
  REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
else
  # Windows runs the script from stdin after changing to the checkout in WSL.
  REPO_ROOT="$PWD"
fi
APP_BIN_NAME="auto_backup_pgsql_to_ftp-cli"

TARGET="auto"
REMOTE_ARCH=""
REMOTE_GLIBC=""
OUT_DIR="$REPO_ROOT/dist"
SKIP_FRONTEND=0

usage() {
  cat <<'EOF'
Usage: ./scripts/deploy/build-release.sh [OPTIONS]

Build a reproducible local release tarball (binary + config/production.yaml + frontend/dist)
for deploying to a Linux VPS without installing Rust or Node.js on the server.

Options:
  --target <triple|auto>      Rust target triple or 'auto' (default: auto)
  --remote-arch <arch>        Remote VPS uname -m (x86_64 | aarch64) for auto target selection
  --remote-glibc <ver>        Remote VPS glibc version (e.g. 2.35) to guard binary compatibility
  --out-dir <path>            Output directory for release tarball (default: ./dist)
  --skip-frontend             Reuse existing frontend/dist without rebuilding
  -h, --help                  Show this help message
EOF
}

log() { printf '[build-release] %s\n' "$*" >&2; }
die() { printf '[build-release] ERROR: %s\n' "$*" >&2; exit 1; }

while (($# > 0)); do
  case "$1" in
    --target)
      (($# >= 2)) || die "--target requires a value"
      TARGET="$2"
      shift 2
      ;;
    --remote-arch)
      (($# >= 2)) || die "--remote-arch requires a value"
      REMOTE_ARCH="$2"
      shift 2
      ;;
    --remote-glibc)
      (($# >= 2)) || die "--remote-glibc requires a value"
      REMOTE_GLIBC="$2"
      shift 2
      ;;
    --out-dir)
      (($# >= 2)) || die "--out-dir requires a value"
      OUT_DIR="$2"
      shift 2
      ;;
    --skip-frontend) SKIP_FRONTEND=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1 (see --help)" ;;
  esac
done

normalize_arch() {
  case "$1" in
    x86_64|amd64) echo "x86_64" ;;
    aarch64|arm64) echo "aarch64" ;;
    *) die "unsupported VPS architecture: '$1' (expected x86_64 or aarch64)" ;;
  esac
}

version_gt() {
  local a="$1" b="$2"
  [[ "$a" != "$b" ]] && [[ "$(printf '%s\n%s\n' "$a" "$b" | sort -V | tail -n1)" == "$a" ]]
}

detect_host_glibc() {
  local libc
  libc="$(getconf GNU_LIBC_VERSION 2>/dev/null)" || libc=""
  printf '%s\n' "${libc#glibc }" | awk '/^[0-9]+\.[0-9]+$/ { print; found=1 } END { if (!found) print "0.0" }'
}

select_target() {
  local host_arch target_arch host_glibc
  host_arch="$(normalize_arch "$(uname -m)")"
  target_arch="${REMOTE_ARCH:+$(normalize_arch "$REMOTE_ARCH")}"
  target_arch="${target_arch:-$host_arch}"

  if [[ "$TARGET" != "auto" ]]; then
    echo "$TARGET"
    return 0
  fi

  host_glibc="$(detect_host_glibc)"
  if [[ "$target_arch" != "$host_arch" ]]; then
    log "Cross-arch target detected (host=$host_arch -> vps=$target_arch); selecting musl target."
    echo "${target_arch}-unknown-linux-musl"
    return 0
  fi

  if [[ -n "$REMOTE_GLIBC" ]] && version_gt "$host_glibc" "$REMOTE_GLIBC"; then
    log "Host glibc ($host_glibc) is newer than VPS glibc ($REMOTE_GLIBC); selecting static musl target."
    echo "${target_arch}-unknown-linux-musl"
    return 0
  fi

  echo "${target_arch}-unknown-linux-gnu"
}

command -v cargo >/dev/null 2>&1 || die "cargo not found."
command -v tar >/dev/null 2>&1 || die "tar not found."
command -v sha256sum >/dev/null 2>&1 || die "sha256sum not found."

SELECTED_TARGET="$(select_target)"
log "Building release for target: $SELECTED_TARGET"

if command -v rustup >/dev/null 2>&1; then
  if ! rustup target list --installed | grep -qx "$SELECTED_TARGET"; then
    log "Installing rustup target '$SELECTED_TARGET'..."
    rustup target add "$SELECTED_TARGET"
  fi
fi

# 1. Build Vue 3 dashboard frontend
if ((SKIP_FRONTEND == 0)); then
  command -v node >/dev/null 2>&1 || die "node not found."
  command -v npm >/dev/null 2>&1 || die "npm not found."
  log "Building Vue 3 frontend bundle (frontend/dist)..."
  (
    cd "$REPO_ROOT/frontend"
    npm ci --loglevel=warn >&2 ||
      die "npm ci failed in frontend/. For EACCES, inspect the permissions on the path npm reported and run the build as your local user."
    npm run typecheck >&2 || die "frontend typecheck failed"
    npm run build >&2 || die "frontend build failed"
  )
fi
[[ -f "$REPO_ROOT/frontend/dist/index.html" ]] || die "frontend/dist/index.html is missing"

# 2. Build Rust release binary (--locked)
HOST_TRIPLE="$(rustc -vV | awk '/^host:/ { print $2 }')"
if [[ "$SELECTED_TARGET" != "$HOST_TRIPLE" ]] && command -v cargo-zigbuild >/dev/null 2>&1; then
  log "Using cargo zigbuild --release --locked --target $SELECTED_TARGET..."
  (cd "$REPO_ROOT" && cargo zigbuild --release --locked --target "$SELECTED_TARGET" >&2)
else
  log "Running cargo build --release --locked --target $SELECTED_TARGET..."
  if ! (cd "$REPO_ROOT" && cargo build --release --locked --target "$SELECTED_TARGET" >&2); then
    if [[ "$SELECTED_TARGET" == *-unknown-linux-musl ]] && [[ "${SELECTED_TARGET%%-*}" == "$(normalize_arch "$(uname -m)")" ]]; then
      die "musl build failed. Install the local musl C toolchain or use cargo-zigbuild with Zig."
    fi
    die "cargo build failed for target $SELECTED_TARGET"
  fi
fi

BUILT_BIN="$REPO_ROOT/target/$SELECTED_TARGET/release/$APP_BIN_NAME"
[[ -x "$BUILT_BIN" ]] || die "compiled binary missing at $BUILT_BIN"

# 3. Stage reproducible release bundle
RELEASE_ID="$(date -u +%Y%m%dT%H%M%SZ)"
STAGE_PARENT="$(mktemp -d)"
trap 'rm -rf "$STAGE_PARENT"' EXIT

STAGE_DIR="$STAGE_PARENT/release"
mkdir -p "$STAGE_DIR/bin" "$STAGE_DIR/config" "$STAGE_DIR/frontend"
cp "$BUILT_BIN" "$STAGE_DIR/bin/$APP_BIN_NAME"
chmod 755 "$STAGE_DIR/bin/$APP_BIN_NAME"
cp "$REPO_ROOT/config/production.yaml" "$STAGE_DIR/config/production.yaml"
cp -a "$REPO_ROOT/frontend/dist" "$STAGE_DIR/frontend/dist"

LOCO_PKGID="$(cd "$REPO_ROOT" && cargo pkgid loco-rs 2>/dev/null || echo 'unknown')"
{
  printf 'RELEASE_ID=%s\n' "$RELEASE_ID"
  printf 'BUILT_AT_UTC=%s\n' "$(date -u +%Y-%m-%dT%H:%M:%SZ)"
  printf 'RUST_TARGET=%s\n' "$SELECTED_TARGET"
  printf 'RUSTC_VERSION=%s\n' "$(rustc --version)"
  printf 'LOCO_PKGID=%s\n' "$LOCO_PKGID"
} >"$STAGE_DIR/RELEASE_METADATA"

(
  cd "$STAGE_DIR"
  find . -type f ! -name 'SHA256SUMS' -print0 | LC_ALL=C sort -z | xargs -0 sha256sum >SHA256SUMS
)

mkdir -p "$OUT_DIR"
OUT_DIR="$(cd "$OUT_DIR" && pwd)"
TARBALL="$OUT_DIR/auto_backup_pgsql_to_ftp-${RELEASE_ID}-${SELECTED_TARGET}.tar.gz"
tar -C "$STAGE_DIR" -czf "$TARBALL" .
TARBALL_SHA256="$(sha256sum "$TARBALL" | awk '{ print $1 }')"
printf '%s  %s\n' "$TARBALL_SHA256" "$(basename "$TARBALL")" >"${TARBALL}.sha256"

log "Built release bundle: $TARBALL"
log "SHA-256: $TARBALL_SHA256"

printf 'RELEASE_ID=%s\n' "$RELEASE_ID"
printf 'RUST_TARGET=%s\n' "$SELECTED_TARGET"
printf 'TARBALL=%s\n' "$TARBALL"
printf 'TARBALL_SHA256=%s\n' "$TARBALL_SHA256"
