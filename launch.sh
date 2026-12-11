#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
APP_BIN="$REPO_ROOT/target/release/auto_backup_pgsql_to_ftp-cli"
SERVICE_NAME="auto-backup-pgsql-to-ftp.service"

MODE="docker"
ACTION="scheduler"
TARGET_ENV=""
ENV_FILE="$REPO_ROOT/.env"
LIMIT=""
MAX_AGE_HOURS=""
FOREGROUND=0
PURGE_VOLUMES=0

usage() {
  cat <<'EOF'
Usage: ./launch.sh [OPTIONS]

Launch or operate auto_backup_pgsql_to_ftp (Linux).

Options:
  --mode <docker|native>        Execution mode (default: docker)
  --action <scheduler|web|all|backup-now|backup-scheduled|status|doctor|stop>
                                Action to run (default: scheduler)
  --env <development|production>
                                Loco environment override (native mode)
  --env-file <path>             Env file path (default: ./.env)
  --limit <N>                   Row limit for status action (1..=100)
  --max-age-hours <N>           Freshness SLA threshold for status action
  --foreground                  Follow scheduler logs in docker mode
  --purge-volumes               Remove Docker volumes on stop (DESTRUCTIVE)
  -h, --help                    Show this help message
EOF
}

log() { printf '[launch] %s\n' "$*"; }
warn() { printf '[launch] WARNING: %s\n' "$*" >&2; }
die() { printf '[launch] ERROR: %s\n' "$*" >&2; exit 1; }

while (($# > 0)); do
  case "$1" in
    --mode)
      (($# >= 2)) || die "--mode requires a value"
      MODE="$2"
      shift 2
      ;;
    --action)
      (($# >= 2)) || die "--action requires a value"
      ACTION="$2"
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
    --limit)
      (($# >= 2)) || die "--limit requires a value"
      LIMIT="$2"
      shift 2
      ;;
    --max-age-hours)
      (($# >= 2)) || die "--max-age-hours requires a value"
      MAX_AGE_HOURS="$2"
      shift 2
      ;;
    --foreground) FOREGROUND=1; shift ;;
    --purge-volumes) PURGE_VOLUMES=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1 (see --help)" ;;
  esac
done

case "$MODE" in
  docker|native) ;;
  *) die "invalid --mode '$MODE': expected 'docker' or 'native'" ;;
esac
case "$ACTION" in
  scheduler|web|all|backup-now|backup-scheduled|status|doctor|stop) ;;
  *) die "invalid --action '$ACTION'" ;;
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

compose_cmd() {
  if [[ -f "$ENV_FILE" ]]; then
    docker compose --project-directory "$REPO_ROOT" --env-file "$ENV_FILE" "$@"
  else
    docker compose --project-directory "$REPO_ROOT" "$@"
  fi
}

docker_exec_or_run() {
  if compose_cmd ps --status running --services | grep -qx "scheduler"; then
    compose_cmd exec -T scheduler /app/auto_backup_pgsql_to_ftp-cli "$@"
  else
    compose_cmd up -d --wait postgres ftp
    compose_cmd run --rm --no-deps scheduler "$@"
  fi
}

build_status_args() {
  STATUS_ARGS=(task backup_status)
  if [[ -n "$LIMIT" ]]; then
    STATUS_ARGS+=("limit:$LIMIT")
  fi
  if [[ -n "$MAX_AGE_HOURS" ]]; then
    STATUS_ARGS+=("max_age_hours:$MAX_AGE_HOURS")
  fi
}

load_env_file "$ENV_FILE"
if [[ -n "$TARGET_ENV" ]]; then
  export LOCO_ENV="$TARGET_ENV"
else
  export LOCO_ENV="${LOCO_ENV:-development}"
fi

if [[ "$MODE" == "docker" ]]; then
  command -v docker >/dev/null 2>&1 || die "docker not found"
  docker info >/dev/null 2>&1 || die "Docker daemon is not reachable"

  case "$ACTION" in
    scheduler)
      compose_cmd up -d postgres ftp migrate scheduler
      compose_cmd ps --status running --services | grep -qx "scheduler" \
        || die "scheduler container is not running (check 'docker compose logs scheduler')"
      compose_cmd exec -T scheduler /app/auto_backup_pgsql_to_ftp-cli scheduler --list
      log "Containerized scheduler is running."
      if ((FOREGROUND == 1)); then
        compose_cmd logs -f scheduler
      fi
      ;;
    web)
      compose_cmd up -d postgres ftp migrate web
      compose_cmd ps --status running --services | grep -qx "web" \
        || die "web container is not running (check 'docker compose logs web')"
      log "Vue dashboard GUI running at http://127.0.0.1:${PORT:-5150}"
      if ((FOREGROUND == 1)); then
        compose_cmd logs -f web
      fi
      ;;
    all)
      compose_cmd up -d
      compose_cmd ps --status running --services | grep -qx "scheduler" \
        || die "scheduler container is not running"
      compose_cmd ps --status running --services | grep -qx "web" \
        || die "web container is not running"
      compose_cmd exec -T scheduler /app/auto_backup_pgsql_to_ftp-cli scheduler --list
      log "Containerized scheduler + Vue dashboard GUI running at http://127.0.0.1:${PORT:-5150}"
      if ((FOREGROUND == 1)); then
        compose_cmd logs -f scheduler web
      fi
      ;;
    backup-now)
      docker_exec_or_run task backup_postgres trigger:manual
      ;;
    backup-scheduled)
      docker_exec_or_run task backup_postgres trigger:scheduled
      ;;
    status)
      build_status_args
      docker_exec_or_run "${STATUS_ARGS[@]}"
      ;;
    doctor)
      docker_exec_or_run doctor --environment production
      ;;
    stop)
      if ((PURGE_VOLUMES == 1)); then
        compose_cmd down -v
      else
        compose_cmd down
      fi
      ;;
  esac
  exit 0
fi

# Native mode
if [[ "$ACTION" == "stop" ]]; then
  if command -v systemctl >/dev/null 2>&1; then
    systemctl --user stop "$SERVICE_NAME" 2>/dev/null || true
    if (( $(id -u) == 0 )); then
      systemctl stop "$SERVICE_NAME" 2>/dev/null || true
    fi
    log "Stopped systemd service (if active)."
  else
    log "No systemd service manager found; send SIGINT/SIGTERM to the running scheduler process."
  fi
  exit 0
fi

[[ -x "$APP_BIN" ]] || die "release binary not found at $APP_BIN. Run ./install.sh --mode native first."

case "$ACTION" in
  scheduler)
    "$APP_BIN" --environment "$LOCO_ENV" scheduler --list
    log "Starting native scheduler (LOCO_ENV=$LOCO_ENV)..."
    exec "$APP_BIN" --environment "$LOCO_ENV" scheduler
    ;;
  web)
    [[ -f "$REPO_ROOT/frontend/dist/index.html" ]] || die "frontend/dist/index.html missing. Run ./install.sh --mode native first."
    log "Starting native Vue dashboard server (LOCO_ENV=$LOCO_ENV, http://${BINDING:-localhost}:${PORT:-5150})..."
    exec "$APP_BIN" --environment "$LOCO_ENV" start
    ;;
  all)
    [[ -f "$REPO_ROOT/frontend/dist/index.html" ]] || die "frontend/dist/index.html missing. Run ./install.sh --mode native first."
    "$APP_BIN" --environment "$LOCO_ENV" scheduler --list
    log "Starting native Vue dashboard + scheduler (LOCO_ENV=$LOCO_ENV, http://${BINDING:-localhost}:${PORT:-5150})..."
    exec "$APP_BIN" --environment "$LOCO_ENV" start --all
    ;;
  backup-now)
    "$APP_BIN" --environment "$LOCO_ENV" task backup_postgres trigger:manual
    ;;
  backup-scheduled)
    "$APP_BIN" --environment "$LOCO_ENV" task backup_postgres trigger:scheduled
    ;;
  status)
    build_status_args
    "$APP_BIN" --environment "$LOCO_ENV" "${STATUS_ARGS[@]}"
    ;;
  doctor)
    "$APP_BIN" --environment "$LOCO_ENV" doctor
    ;;
esac
