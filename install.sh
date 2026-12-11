#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_NAME="auto_backup_pgsql_to_ftp"
APP_BIN="$REPO_ROOT/target/release/auto_backup_pgsql_to_ftp-cli"
SERVICE_NAME="auto-backup-pgsql-to-ftp.service"

MODE="docker"
TARGET_ENV=""
ENV_FILE="$REPO_ROOT/.env"
INSTALL_DEPS=0
INSTALL_SERVICE=0
UNINSTALL_SERVICE=0
SYSTEM_SERVICE=0
LAUNCH_AFTER=0

usage() {
  cat <<'EOF'
Usage: ./install.sh [OPTIONS]

First-time idempotent installer for auto_backup_pgsql_to_ftp (Linux).

Options:
  --mode <docker|native>        Installation mode (default: docker)
  --env <development|production>
                                Loco environment override (default: LOCO_ENV or development)
  --env-file <path>             Env file path (default: ./.env)
  --install-deps                Attempt package-manager/rustup install for missing native tools
  --install-service             Install and start systemd service (native mode)
  --system                      Install system-wide systemd unit (requires root; with --install-service)
  --uninstall-service           Stop, disable, and remove systemd service
  --launch                      Start the scheduler after installation completes
  -h, --help                    Show this help message
EOF
}

log() { printf '[install] %s\n' "$*"; }
warn() { printf '[install] WARNING: %s\n' "$*" >&2; }
die() { printf '[install] ERROR: %s\n' "$*" >&2; exit 1; }

while (($# > 0)); do
  case "$1" in
    --mode)
      (($# >= 2)) || die "--mode requires a value"
      MODE="$2"
      shift 2
      ;;
    --env)
      (($# >= 2)) || die "--env requires a value"
      TARGET_ENV="$2"
      shift 2
      ;;
    --env-file)
      (($# >= 2)) || die "--env-file requires a value"
      ENV_FILE="$2"
      shift 2
      ;;
    --install-deps) INSTALL_DEPS=1; shift ;;
    --install-service) INSTALL_SERVICE=1; shift ;;
    --system) SYSTEM_SERVICE=1; shift ;;
    --uninstall-service) UNINSTALL_SERVICE=1; shift ;;
    --launch) LAUNCH_AFTER=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1 (see --help)" ;;
  esac
done

case "$MODE" in
  docker|native) ;;
  *) die "invalid --mode '$MODE': expected 'docker' or 'native'" ;;
esac
if [[ -n "$TARGET_ENV" && "$TARGET_ENV" != "development" && "$TARGET_ENV" != "production" ]]; then
  die "invalid --env '$TARGET_ENV': expected 'development' or 'production'"
fi

load_env_file() {
  local file="$1" line key val
  [[ -f "$file" ]] || return 0
  while IFS= read -r line || [[ -n "$line" ]]; do
    line="${line%$'\r'}"
    line="${line#"${line%%[![:space:]]*}"}"
    [[ -z "$line" || "$line" == \#* ]] && continue
    if [[ "$line" =~ ^([A-Za-z_][A-Za-z0-9_]*)=(.*)$ ]]; then
      key="${BASH_REMATCH[1]}"
      val="${BASH_REMATCH[2]}"
      if [[ ${#val} -ge 2 && "${val:0:1}" == '"' && "${val: -1}" == '"' ]]; then
        val="${val:1:${#val}-2}"
      elif [[ ${#val} -ge 2 && "${val:0:1}" == "'" && "${val: -1}" == "'" ]]; then
        val="${val:1:${#val}-2}"
      fi
      if [[ -z "${!key+set}" ]]; then
        export "$key=$val"
      fi
    else
      warn "ignoring malformed line in $file"
    fi
  done <"$file"
}

ensure_env_file() {
  local example="$REPO_ROOT/.env.example" perms=""
  if [[ ! -f "$ENV_FILE" ]]; then
    [[ -f "$example" ]] || die "missing template: $example"
    mkdir -p "$(dirname "$ENV_FILE")"
    cp "$example" "$ENV_FILE"
    chmod 600 "$ENV_FILE"
    log "Created $ENV_FILE from .env.example (mode 600)."
  else
    log "Using existing $ENV_FILE (not overwritten)."
    perms="$(stat -c '%a' "$ENV_FILE" 2>/dev/null || true)"
    if [[ -n "$perms" && "$perms" != "600" && "$perms" != "400" ]]; then
      warn "$ENV_FILE permissions are $perms; recommend 'chmod 600 $ENV_FILE'."
    fi
  fi
}

check_docker() {
  command -v docker >/dev/null 2>&1 || die "docker not found. Install Docker Engine / Docker Compose v2 first."
  docker compose version >/dev/null 2>&1 || die "'docker compose' plugin is missing."
  docker info >/dev/null 2>&1 || die "Docker daemon is not reachable. Start Docker and retry."
}

compose_cmd() {
  if [[ -f "$ENV_FILE" ]]; then
    docker compose --project-directory "$REPO_ROOT" --env-file "$ENV_FILE" "$@"
  else
    docker compose --project-directory "$REPO_ROOT" "$@"
  fi
}

version_ge_194() {
  local raw major minor
  raw="$(rustc --version 2>/dev/null || true)"
  [[ "$raw" =~ ([0-9]+)\.([0-9]+)\.[0-9]+ ]] || return 1
  major="${BASH_REMATCH[1]}"
  minor="${BASH_REMATCH[2]}"
  (( major > 1 || (major == 1 && minor >= 94) ))
}

install_native_deps() {
  if ! version_ge_194 || ! command -v cargo >/dev/null 2>&1; then
    if command -v rustup >/dev/null 2>&1; then
      log "Updating Rust toolchain via rustup..."
      rustup update stable
    else
      die "Rust >= 1.94 required. Install via https://rustup.rs/ then re-run."
    fi
  fi
  local pg_bin="${PG_DUMPALL_PATH:-pg_dumpall}"
  if ! command -v "$pg_bin" >/dev/null 2>&1; then
    local sudo_cmd=""
    if (( $(id -u) != 0 )) && command -v sudo >/dev/null 2>&1; then
      sudo_cmd="sudo"
    fi
    if command -v apt-get >/dev/null 2>&1; then
      log "Installing postgresql-client via apt-get..."
      $sudo_cmd apt-get update && $sudo_cmd apt-get install -y postgresql-client
    elif command -v dnf >/dev/null 2>&1; then
      log "Installing postgresql via dnf..."
      $sudo_cmd dnf install -y postgresql
    elif command -v pacman >/dev/null 2>&1; then
      log "Installing postgresql-libs via pacman..."
      $sudo_cmd pacman -Sy --noconfirm postgresql-libs
    else
      die "pg_dumpall not found and no supported package manager detected."
    fi
  fi
}

uninstall_systemd_service() {
  local unit_dir sc_args=()
  if ((SYSTEM_SERVICE == 1)); then
    (( $(id -u) == 0 )) || die "--system requires root privileges"
    unit_dir="/etc/systemd/system"
  else
    unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    sc_args=(--user)
  fi
  local unit_path="$unit_dir/$SERVICE_NAME"
  if [[ -f "$unit_path" ]]; then
    systemctl "${sc_args[@]}" disable --now "$SERVICE_NAME" || true
    rm -f "$unit_path"
    systemctl "${sc_args[@]}" daemon-reload
    log "Removed systemd unit $unit_path."
  else
    log "Systemd unit $unit_path not present."
  fi
}

install_systemd_service() {
  local loco_env="$1" unit_dir sc_args=()
  command -v systemctl >/dev/null 2>&1 || die "systemctl not found"
  if ((SYSTEM_SERVICE == 1)); then
    (( $(id -u) == 0 )) || die "--system requires root privileges"
    unit_dir="/etc/systemd/system"
  else
    unit_dir="${XDG_CONFIG_HOME:-$HOME/.config}/systemd/user"
    sc_args=(--user)
  fi
  mkdir -p "$unit_dir"
  local unit_path="$unit_dir/$SERVICE_NAME"
  cat >"$unit_path" <<EOF
[Unit]
Description=$APP_NAME daily PostgreSQL to FTP backup scheduler
After=network-online.target
Wants=network-online.target

[Service]
Type=simple
WorkingDirectory=$REPO_ROOT
EnvironmentFile=$ENV_FILE
Environment=LOCO_ENV=$loco_env
ExecStart=$APP_BIN --environment $loco_env scheduler
Restart=on-failure
RestartSec=30s
StartLimitIntervalSec=300s
StartLimitBurst=5
TimeoutStopSec=300s

[Install]
WantedBy=default.target
EOF
  systemctl "${sc_args[@]}" daemon-reload
  systemctl "${sc_args[@]}" enable --now "$SERVICE_NAME"
  log "Installed and started $unit_path."
}

if ((UNINSTALL_SERVICE == 1)); then
  uninstall_systemd_service
  exit 0
fi

ensure_env_file
load_env_file "$ENV_FILE"
if [[ -n "$TARGET_ENV" ]]; then
  export LOCO_ENV="$TARGET_ENV"
else
  export LOCO_ENV="${LOCO_ENV:-development}"
fi

if [[ "$MODE" == "docker" ]]; then
  check_docker
  log "Validating docker-compose.yml..."
  compose_cmd config --quiet
  log "Building container image..."
  compose_cmd build
  log "Starting postgres and ftp services..."
  compose_cmd up -d --wait postgres ftp
  log "Running database migrations..."
  compose_cmd run --rm migrate
  log "Running production safety and dependency checks inside container..."
  compose_cmd run --rm --no-deps scheduler doctor --environment production
  compose_cmd run --rm --no-deps scheduler scheduler --list
  compose_cmd run --rm --no-deps scheduler task
  log "Docker installation complete."
  if ((LAUNCH_AFTER == 1)); then
    exec "$REPO_ROOT/launch.sh" --mode docker --action all --env-file "$ENV_FILE"
  fi
  exit 0
fi

# Native mode
if ((INSTALL_DEPS == 1)); then install_native_deps; fi
version_ge_194 || die "rustc >= 1.94.0 required (found: $(rustc --version 2>/dev/null || echo missing)). Run with --install-deps or update rustup."
command -v cargo >/dev/null 2>&1 || die "cargo not found."
PG_BIN="${PG_DUMPALL_PATH:-pg_dumpall}"
command -v "$PG_BIN" >/dev/null 2>&1 || die "pg_dumpall not found (PG_DUMPALL_PATH='$PG_BIN'). Install PostgreSQL client tools or pass --install-deps."
if [[ -f "$REPO_ROOT/frontend/package.json" ]]; then
  command -v node >/dev/null 2>&1 && command -v npm >/dev/null 2>&1 || die "node and npm are required to build frontend/dist."
  log "Building Vue.js dashboard frontend (frontend/dist)..."
  (cd "$REPO_ROOT/frontend" && if [[ -f package-lock.json ]]; then npm ci --silent; else npm install --silent; fi && npm run build)
fi
mkdir -p "${BACKUP_WORK_DIR:-/tmp}"
if [[ "$LOCO_ENV" == "development" ]] && [[ -z "${DATABASE_URL:-}" || "$DATABASE_URL" =~ (localhost|127\.0\.0\.1):55433 ]]; then
  if command -v docker >/dev/null 2>&1 && docker info >/dev/null 2>&1; then
    log "Ensuring local Compose postgres and ftp dependencies are healthy..."
    compose_cmd up -d --wait postgres ftp
  else
    warn "Docker not running; assuming PostgreSQL and FTP are already reachable."
  fi
fi
log "Building release binary (cargo build --release --locked)..."
(cd "$REPO_ROOT" && cargo build --release --locked)
[[ -x "$APP_BIN" ]] || die "expected release binary missing at $APP_BIN"
if [[ "$LOCO_ENV" == "production" ]]; then
  log "Running production doctor checks..."
  "$APP_BIN" --environment production doctor
fi
log "Running migrations and verifying CLI registration..."
"$APP_BIN" --environment "$LOCO_ENV" db migrate
"$APP_BIN" --environment "$LOCO_ENV" db status
"$APP_BIN" --environment "$LOCO_ENV" scheduler --list
"$APP_BIN" --environment "$LOCO_ENV" task
if ((INSTALL_SERVICE == 1)); then
  install_systemd_service "$LOCO_ENV"
elif ((LAUNCH_AFTER == 1)); then
  exec "$REPO_ROOT/launch.sh" --mode native --action all --env "$LOCO_ENV" --env-file "$ENV_FILE"
fi
log "Native installation complete."
