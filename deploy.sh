#!/usr/bin/env bash
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
BUILD_SCRIPT="$REPO_ROOT/scripts/deploy/build-release.sh"
ACTIVATE_SCRIPT="$REPO_ROOT/scripts/deploy/remote-activate.sh"

VPS_HOST="${DEPLOY_HOST:-}"
VPS_PORT=""
VPS_USER=""
SSH_KEY=""
TARGET=""
ACTION="deploy"
RECONFIGURE_ENV=0
MIGRATE_BACKUP_ACTIVITY=0
SKIP_BUILD=0
DRY_RUN=0
NON_INTERACTIVE=0
[[ -t 0 ]] || NON_INTERACTIVE=1
ENV_FILE_INPUT=""

usage() {
  cat <<'EOF'
Usage: ./deploy.sh [OPTIONS]

Automated first-time and repeatable (n-times) production VPS deployer (Linux).
Builds locally (Vue SPA + Rust binary), uploads over SSH, and deploys via isolated
Linux-native systemd units without Docker or touching existing nginx/services.

Options:
  --host <[user@]host>    Production VPS IP, hostname, or SSH alias
  --port <port>           Override the saved or OpenSSH port
  --user <username>       Override the saved or OpenSSH user
  --key <path>            SSH private key path
  --target <triple|auto>  Rust build target (default: auto-detect from VPS arch/glibc)
  --env-file <path>       Read private production settings and discover missing first-setup values
  --reconfigure-env       Explicitly replace the VPS production environment
  --migrate-backup-activity
                         Back up metadata and apply the reviewed activity migration on an existing VPS
  --non-interactive       Use a key, agent, or saved SSH password and configured inputs
  --status                Show live systemd status and health on the VPS
  --rollback              Roll back VPS to the previous release
  --skip-build            Reuse latest tarball in ./dist/ instead of rebuilding locally
  --dry-run               Probe VPS and build release bundle locally without modifying VPS
  -h, --help              Show this help message
EOF
}

log() { printf '[deploy] %s\n' "$*"; }
warn() { printf '[deploy] WARNING: %s\n' "$*" >&2; }
die() { printf '[deploy] ERROR: %s\n' "$*" >&2; exit 1; }

while (($# > 0)); do
  case "$1" in
    --host) (($# >= 2)) || die "--host requires a value"; VPS_HOST="$2"; shift 2 ;;
    --port) (($# >= 2)) || die "--port requires a value"; VPS_PORT="$2"; shift 2 ;;
    --user) (($# >= 2)) || die "--user requires a value"; VPS_USER="$2"; shift 2 ;;
    --key) (($# >= 2)) || die "--key requires a value"; SSH_KEY="$2"; shift 2 ;;
    --target) (($# >= 2)) || die "--target requires a value"; TARGET="$2"; shift 2 ;;
    --env-file) (($# >= 2)) && [[ -n "$2" ]] || die "--env-file requires a value"; ENV_FILE_INPUT="$2"; shift 2 ;;
    --non-interactive) NON_INTERACTIVE=1; shift ;;
    --reconfigure-env) RECONFIGURE_ENV=1; shift ;;
    --migrate-backup-activity) MIGRATE_BACKUP_ACTIVITY=1; shift ;;
    --status) ACTION="status"; shift ;;
    --rollback) ACTION="rollback"; shift ;;
    --skip-build) SKIP_BUILD=1; shift ;;
    --dry-run) DRY_RUN=1; shift ;;
    -h|--help) usage; exit 0 ;;
    *) die "unknown option: $1 (see --help)" ;;
  esac
done

command -v ssh >/dev/null 2>&1 || die "OpenSSH 'ssh' client is required"
command -v scp >/dev/null 2>&1 || die "OpenSSH 'scp' client is required"
[[ -x "$BUILD_SCRIPT" ]] || die "missing $BUILD_SCRIPT"
[[ -x "$ACTIVATE_SCRIPT" ]] || die "missing $ACTIVATE_SCRIPT"

# shellcheck source=scripts/deploy/deployment-settings.sh
source "$REPO_ROOT/scripts/deploy/deployment-settings.sh"
# shellcheck source=scripts/deploy/ssh-auth.sh
source "$REPO_ROOT/scripts/deploy/ssh-auth.sh"

[[ "$ACTION" == deploy || ( "$DRY_RUN" == 0 && "$RECONFIGURE_ENV" == 0 && -z "$ENV_FILE_INPUT" ) ]] ||
  die "Deployment configuration flags require a deploy action"
if ((MIGRATE_BACKUP_ACTIVITY == 1)); then
  [[ "$ACTION" == deploy && "$RECONFIGURE_ENV" == 0 && -z "$ENV_FILE_INPUT" ]] ||
    die "--migrate-backup-activity requires an upgrade using the installed production environment"
fi
if ((DRY_RUN == 0 && RECONFIGURE_ENV == 1)); then
  [[ -n "$ENV_FILE_INPUT" ]] || die "--reconfigure-env requires --env-file"
fi
TMP_DIR="$(mktemp -d)"
chmod 700 "$TMP_DIR"
CONTROL_SOCKET="$TMP_DIR/ssh-ctrl"
SUDO_PW=""
ENV_UPLOAD_LOCAL=""
CONFIGURED_PORT=""
CONFIGURED_BINDING=""
REMOTE_STAGE=""

cleanup() {
  if [[ -n "$VPS_HOST" && -n "$VPS_USER" ]]; then
    if [[ -n "$REMOTE_STAGE" ]]; then
      run_ssh "rm -rf -- '$REMOTE_STAGE'" >/dev/null 2>&1 || true
    fi
    ssh -p "$VPS_PORT" -S "$CONTROL_SOCKET" -O exit "${VPS_USER}@${VPS_HOST}" >/dev/null 2>&1 || true
  fi
  rm -rf "$TMP_DIR"
}
trap cleanup EXIT

STATE_DIR="$(deploy_state_dir)"
PROFILE="$STATE_DIR/connection"
saved=()
if [[ -e "$PROFILE" || -L "$PROFILE" ]]; then
  private_state_file "$PROFILE" || die "Unsafe deployment profile permissions: $PROFILE"
  mapfile -t saved <"$PROFILE"
  ((${#saved[@]} == 5)) || die "Invalid deployment profile: $PROFILE"
fi
VPS_HOST="${VPS_HOST:-${saved[0]:-}}"
if [[ -z "$VPS_HOST" ]]; then
  ((NON_INTERACTIVE == 0)) || die "Set --host or DEPLOY_HOST for the first unattended deploy"
  VPS_HOST="$(prompt_line "Production VPS IP, hostname, or SSH alias (optional user@host)")"
fi
if [[ "$VPS_HOST" =~ ^([[:alnum:]_][[:alnum:]_.-]*)@([[:alnum:]][[:alnum:]._-]*)$ ]]; then
  [[ -z "$VPS_USER" || "$VPS_USER" == "${BASH_REMATCH[1]}" ]] ||
    die "The username in user@host must match --user when both are supplied"
  VPS_USER="${BASH_REMATCH[1]}"
  VPS_HOST="${BASH_REMATCH[2]}"
fi
[[ "$VPS_HOST" =~ ^[[:alnum:]][[:alnum:]._-]*$ ]] ||
  die "Use a host or user@host, for example root@203.0.113.10. Set a custom port with --port."
if [[ "$VPS_HOST" == "${saved[0]:-}" ]]; then
  VPS_PORT="${VPS_PORT:-${saved[1]}}"
  if [[ -z "$VPS_USER" || "$VPS_USER" == "${saved[2]}" ]]; then
    VPS_USER="${VPS_USER:-${saved[2]}}"
    SSH_KEY="${SSH_KEY:-${saved[3]}}"
  fi
  TARGET="${TARGET:-${saved[4]}}"
fi
[[ "$SSH_KEY" != *$'\n'* && "$TARGET" != *$'\n'* ]] || die "SSH key path and target must fit on one line"

CONNECT_OPTIONS=("-o" "ConnectTimeout=15" "-o" "StrictHostKeyChecking=accept-new")
if ((NON_INTERACTIVE == 1)); then
  CONNECT_OPTIONS+=("-o" "BatchMode=yes")
fi
if [[ -n "$SSH_KEY" ]]; then
  [[ -f "$SSH_KEY" ]] || die "SSH key not found: $SSH_KEY"
  SSH_KEY="$(realpath -- "$SSH_KEY")"
  CONNECT_OPTIONS+=("-i" "$SSH_KEY" "-o" "IdentitiesOnly=yes")
fi
EXPLICIT_OPTIONS=()
[[ -z "$VPS_PORT" ]] || EXPLICIT_OPTIONS+=("-p" "$VPS_PORT")
[[ -z "$VPS_USER" ]] || EXPLICIT_OPTIONS+=("-l" "$VPS_USER")
SSH_CONFIG="$(ssh -G -T "${EXPLICIT_OPTIONS[@]}" "$VPS_HOST" </dev/null)" || die "Cannot resolve OpenSSH configuration"
VPS_PORT="$(awk '$1=="port"{print $2; exit}' <<<"$SSH_CONFIG")"
RESOLVED_USER="$(awk '$1=="user"{print $2; exit}' <<<"$SSH_CONFIG")"
DESTINATION_HOST="$(awk '$1=="hostname"{print $2; exit}' <<<"$SSH_CONFIG")"
if [[ -z "$VPS_USER" && "$VPS_HOST" =~ ^([0-9]{1,3}\.){3}[0-9]{1,3}$ && "$RESOLVED_USER" == "$(id -un)" ]]; then
  RESOLVED_USER=root
fi
VPS_USER="$RESOLVED_USER"
[[ "$VPS_PORT" =~ ^[1-9][0-9]{0,4}$ && "$VPS_PORT" -le 65535 && "$VPS_USER" =~ ^[[:alnum:]_][[:alnum:]_.-]*$ && -n "$DESTINATION_HOST" ]] ||
  die "OpenSSH returned invalid connection settings"
TARGET="${TARGET:-auto}"
DESTINATION_KEY="$(printf '%s\n' "$DESTINATION_HOST" "$VPS_PORT" "$VPS_USER" | sha256sum | cut -d ' ' -f1)"
SAVED_ENV="$STATE_DIR/$DESTINATION_KEY.env"
SAVED_FTP_ENV="$STATE_DIR/$DESTINATION_KEY.ftp.env"
SAVED_POSTGRES_PROFILE="$STATE_DIR/$DESTINATION_KEY.postgres"
SCP_OPTS=("-P" "$VPS_PORT" "${CONNECT_OPTIONS[@]}" "-o" "ControlPath=$CONTROL_SOCKET")
SSH_OPTS=("-p" "$VPS_PORT" "${CONNECT_OPTIONS[@]}" "-o" "ControlPath=$CONTROL_SOCKET"
  "-o" "ControlMaster=auto" "-o" "ControlPersist=yes")

log "Connecting to ${VPS_USER}@${VPS_HOST}:${VPS_PORT} and probing environment..."
PROBE_OUT="$(probe_ssh '
  set -e
  echo "ARCH=$(uname -m)"
  libc=$(getconf GNU_LIBC_VERSION 2>/dev/null) || libc=""
  case "$libc" in glibc\ *) echo "GLIBC=${libc#glibc }" ;; *) echo "GLIBC=0.0" ;; esac
  echo "HAS_SYSTEMD=$(command -v systemctl >/dev/null 2>&1 && echo 1 || echo 0)"
  printf "%s\n" "${SSH_CONNECTION:-}" | awk "NF == 4 { print \"SSH_LOCAL_ADDRESS=\" \$3 }"
')"

REMOTE_ARCH="$(printf '%s\n' "$PROBE_OUT" | awk -F= '$1=="ARCH"{print $2}')"
REMOTE_GLIBC="$(printf '%s\n' "$PROBE_OUT" | awk -F= '$1=="GLIBC"{print $2}')"
HAS_SYSTEMD="$(printf '%s\n' "$PROBE_OUT" | awk -F= '$1=="HAS_SYSTEMD"{print $2}')"
SSH_LOCAL_ADDRESS="$(sed -n 's/^SSH_LOCAL_ADDRESS=//p' <<<"$PROBE_OUT")"

[[ "$HAS_SYSTEMD" == "1" ]] || die "systemd (systemctl) is required on target VPS"
log "VPS detected: arch=${REMOTE_ARCH}, glibc=${REMOTE_GLIBC}"

if [[ "$VPS_USER" != "root" && "$DRY_RUN" -eq 0 ]]; then
  if ! run_ssh "sudo -n true >/dev/null 2>&1"; then
    ((NON_INTERACTIVE == 0)) || die "passwordless sudo unavailable for '$VPS_USER' in non-interactive mode"
    SUDO_PW="$(prompt_secret "Remote sudo password for ${VPS_USER}")"
  fi
fi

if [[ "$ACTION" == "status" || "$ACTION" == "rollback" ]]; then
  REMOTE_STAGE="$(create_remote_stage)"
  run_scp "$ACTIVATE_SCRIPT" "${VPS_USER}@${VPS_HOST}:${REMOTE_STAGE}/remote-activate.sh"
  run_ssh "chmod 700 '${REMOTE_STAGE}/remote-activate.sh'"
  set +e
  run_remote_root "'${REMOTE_STAGE}/remote-activate.sh' '$ACTION'"
  RC=$?
  set -e
  exit "$RC"
fi

if ((DRY_RUN == 0)); then
  REMOTE_ENV_INFO="$(run_remote_root '
    if [[ -f /etc/auto-backup-pgsql-to-ftp/env ]]; then
      echo HAS_ENV=1
      awk "/^[[:space:]]*(PORT|BINDING)=/ { print }" /etc/auto-backup-pgsql-to-ftp/env
    else
      echo HAS_ENV=0
    fi
  ')" || die "Cannot check the VPS production environment"
  HAS_ENV="$(sed -n 's/^HAS_ENV=//p' <<<"$REMOTE_ENV_INFO")"
  [[ "$HAS_ENV" == 0 || "$HAS_ENV" == 1 ]] || die "VPS returned an invalid environment status"
  if ((MIGRATE_BACKUP_ACTIVITY == 1)) && [[ "$HAS_ENV" != 1 ]]; then
    die "--migrate-backup-activity requires an existing production environment"
  fi
  printf '%s\n' "$VPS_HOST" "$VPS_PORT" "$VPS_USER" "$SSH_KEY" "$TARGET" |
    save_state_file "$PROFILE" || die "Could not save the VPS connection profile"
  log "Saved VPS connection for future deploys."

  if [[ "$HAS_ENV" == 1 && "$RECONFIGURE_ENV" == 0 ]]; then
    [[ -z "$ENV_FILE_INPUT" ]] || die "Use --reconfigure-env to replace the VPS production environment"
    CONFIGURED_PORT="$(environment_setting /dev/stdin PORT <<<"$REMOTE_ENV_INFO")"
    CONFIGURED_BINDING="$(environment_setting /dev/stdin BINDING <<<"$REMOTE_ENV_INFO")"
    log "Using the VPS production environment."
  else
    ENV_UPLOAD_LOCAL="$TMP_DIR/prod.env"
    if [[ -n "$ENV_FILE_INPUT" ]]; then
      private_state_file "$ENV_FILE_INPUT" || die "--env-file must be a regular, user-owned file with mode 0600"
      (umask 077; cat -- "$ENV_FILE_INPUT" >"$ENV_UPLOAD_LOCAL")
      collect_production_env
    elif [[ -e "$SAVED_ENV" || -L "$SAVED_ENV" ]]; then
      private_state_file "$SAVED_ENV" || die "Unsafe saved production environment permissions: $SAVED_ENV"
      (umask 077; cat -- "$SAVED_ENV" >"$ENV_UPLOAD_LOCAL")
      log "Reusing saved first-deploy settings."
    else
      ((NON_INTERACTIVE == 0)) || die "Supply --env-file with production settings for this deployment"
      (umask 077; : >"$ENV_UPLOAD_LOCAL")
      collect_production_env
    fi
    CONFIGURED_BINDING="$(environment_setting "$ENV_UPLOAD_LOCAL" BINDING)"
    if ! grep -Eq '^[[:blank:]]*DASHBOARD_ADMIN_TOKEN=' "$ENV_UPLOAD_LOCAL"; then
      admin_token="$(generate_token)" || die "Cannot generate a dashboard admin token"
      printf '\nDASHBOARD_ADMIN_TOKEN=%s\n' "$admin_token" >>"$ENV_UPLOAD_LOCAL"
      unset admin_token
    fi
    CONFIGURED_PORT="$(environment_setting "$ENV_UPLOAD_LOCAL" PORT)"
    save_state_file "$SAVED_ENV" <"$ENV_UPLOAD_LOCAL"
    log "Production settings saved locally at $SAVED_ENV (mode 0600)."
  fi
fi

if ((SKIP_BUILD == 0)); then
  log "Building local release bundle for VPS (${REMOTE_ARCH}, glibc ${REMOTE_GLIBC})..."
  BUILD_OUT="$("$BUILD_SCRIPT" --target "$TARGET" --remote-arch "$REMOTE_ARCH" --remote-glibc "$REMOTE_GLIBC")" ||
    die "Local release build failed. See the build output above. No bundle was uploaded."
  RELEASE_ID="$(sed -n 's/^RELEASE_ID=//p' <<<"$BUILD_OUT")"
  TARBALL="$(sed -n 's/^TARBALL=//p' <<<"$BUILD_OUT")"
  TARBALL_SHA256="$(sed -n 's/^TARBALL_SHA256=//p' <<<"$BUILD_OUT")"
else
  TARBALL="$(find "$REPO_ROOT/dist" -maxdepth 1 -name 'auto_backup_pgsql_to_ftp-*.tar.gz' 2>/dev/null | sort | tail -n1 || true)"
  [[ -n "$TARBALL" && -f "$TARBALL" ]] || die "--skip-build passed, but no tarball found in $REPO_ROOT/dist"
  TARBALL_SHA256="$(sha256sum "$TARBALL" | awk '{ print $1 }')"
  RELEASE_ID="$(basename "$TARBALL" | sed -E 's/^auto_backup_pgsql_to_ftp-([0-9T]+Z).*/\1/')"
  log "Reusing local bundle: $TARBALL ($RELEASE_ID)"
fi

if ((DRY_RUN == 1)); then
  log "Dry run complete."
  log "Would upload $TARBALL (sha256=$TARBALL_SHA256) and run remote-activate.sh on ${VPS_HOST}."
  exit 0
fi

REMOTE_STAGE="$(create_remote_stage)"
log "Uploading bundle to temporary staging dir ${REMOTE_STAGE} on ${VPS_HOST}..."
run_scp "$ACTIVATE_SCRIPT" "$TARBALL" "${VPS_USER}@${VPS_HOST}:${REMOTE_STAGE}/"
REMOTE_TARBALL="${REMOTE_STAGE}/$(basename "$TARBALL")"
REMOTE_ENV_FLAG=""
REMOTE_MIGRATION_FLAG=""
if ((MIGRATE_BACKUP_ACTIVITY == 1)); then
  REMOTE_MIGRATION_FLAG="--migrate-backup-activity"
fi
if [[ -n "$ENV_UPLOAD_LOCAL" ]]; then
  run_scp "$ENV_UPLOAD_LOCAL" "${VPS_USER}@${VPS_HOST}:${REMOTE_STAGE}/prod.env"
  REMOTE_ENV_FLAG="--env-file-upload $(printf '%q' "${REMOTE_STAGE}/prod.env")"
  if [[ "$HAS_ENV" == 0 && "$RECONFIGURE_ENV" == 0 ]]; then
    REMOTE_ENV_FLAG+=" --initial-env"
  fi
fi

run_ssh "chmod 700 '${REMOTE_STAGE}/remote-activate.sh'"
log "Activating native systemd services on ${VPS_HOST} (with automatic health check & rollback)..."
set +e
run_remote_root "'${REMOTE_STAGE}/remote-activate.sh' activate --release-id $(printf '%q' "$RELEASE_ID") --tarball $(printf '%q' "$REMOTE_TARBALL") --sha256 $(printf '%q' "$TARBALL_SHA256") $REMOTE_ENV_FLAG $REMOTE_MIGRATION_FLAG"
ACTIVATE_RC=$?
set -e
((ACTIVATE_RC == 0)) || die "remote activation failed (exit $ACTIVATE_RC)"

EFFECTIVE_PORT="${CONFIGURED_PORT:-5150}"
printf '\n'
log "Deployment succeeded! Isolated systemd units active on ${VPS_HOST}:"
log "  - auto-backup-pgsql-to-ftp-web.service"
log "  - auto-backup-pgsql-to-ftp-scheduler.service"
log "Logs:    ssh ${VPS_USER}@${VPS_HOST} -p ${VPS_PORT} 'journalctl -u auto-backup-pgsql-to-ftp-web -u auto-backup-pgsql-to-ftp-scheduler -f'"
TUNNEL_BINDING="${CONFIGURED_BINDING:-127.0.0.1}"
case "$TUNNEL_BINDING" in
  0.0.0.0) TUNNEL_BINDING=127.0.0.1 ;;
  ::) TUNNEL_BINDING='[::1]' ;;
  *:*) TUNNEL_BINDING="[$TUNNEL_BINDING]" ;;
esac
if ! LOCAL_TUNNEL_PORT="$(find_local_tunnel_port "$EFFECTIVE_PORT" 2>/dev/null)"; then
  LOCAL_TUNNEL_PORT="$EFFECTIVE_PORT"
  warn "Could not check local ports. If the tunnel port is occupied, change only its local port."
fi
log "Tunnel:  ssh -p ${VPS_PORT} -o ExitOnForwardFailure=yes -N -L 127.0.0.1:${LOCAL_TUNNEL_PORT}:${TUNNEL_BINDING}:${EFFECTIVE_PORT} ${VPS_USER}@${VPS_HOST}"
log "Open:    http://127.0.0.1:${LOCAL_TUNNEL_PORT}"
log "Status:  ./deploy.sh --host ${VPS_HOST} --port ${VPS_PORT} --user ${VPS_USER} --status"
log "Rollback: ./deploy.sh --host ${VPS_HOST} --port ${VPS_PORT} --user ${VPS_USER} --rollback"
