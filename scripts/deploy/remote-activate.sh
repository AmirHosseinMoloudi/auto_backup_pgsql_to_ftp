#!/usr/bin/env bash
set -euo pipefail

APP_NAME="auto_backup_pgsql_to_ftp"
APP_BIN_NAME="auto_backup_pgsql_to_ftp-cli"
SERVICE_USER="auto-backup-pg"
SERVICE_GROUP="auto-backup-pg"
APP_ROOT="/opt/auto-backup-pgsql-to-ftp"
RELEASES_DIR="$APP_ROOT/releases"
CURRENT_LINK="$APP_ROOT/current"
PREVIOUS_LINK="$APP_ROOT/previous"
DEFAULT_WORK_DIR="$APP_ROOT/work"
ENV_DIR="/etc/auto-backup-pgsql-to-ftp"
ENV_FILE="$ENV_DIR/env"
WEB_SERVICE="auto-backup-pgsql-to-ftp-web.service"
SCHEDULER_SERVICE="auto-backup-pgsql-to-ftp-scheduler.service"
KEEP_RELEASES=3

usage() {
  cat <<'EOF'
Usage:
  remote-activate.sh activate --release-id <id> --tarball <path> --sha256 <hex> [--env-file-upload <path> [--initial-env] | --migrate-backup-activity]
  remote-activate.sh rollback
  remote-activate.sh status

Isolated production VPS activator for the application's systemd units and dedicated metadata database.
EOF
}

log() { printf '[vps-deploy] %s\n' "$*"; }
warn() { printf '[vps-deploy] WARNING: %s\n' "$*" >&2; }
die() { printf '[vps-deploy] ERROR: %s\n' "$*" >&2; exit 1; }

require_root() {
  (( $(id -u) == 0 )) || die "must run as root (or via sudo)"
}

require_cmd() {
  command -v "$1" >/dev/null 2>&1 || die "required command '$1' is missing on target VPS"
}

lock_release_changes() {
  require_cmd flock
  exec {release_lock}<"$APP_ROOT"
  flock -n "$release_lock" || die "Another activation or rollback is in progress"
}

read_env_value() {
  local key="$1" default_val="$2" val=""
  if [[ -f "$ENV_FILE" ]]; then
    val="$(awk -F= -v k="$key" '
      $0 ~ "^[[:space:]]*" k "=" {
        sub(/^[^=]*=/, "", $0)
        gsub(/\r$/, "", $0)
        gsub(/^[[:space:]]+|[[:space:]]+$/, "", $0)
        if ((substr($0, 1, 1) == "\"" && substr($0, length($0), 1) == "\"") ||
            (substr($0, 1, 1) == "'"'"'" && substr($0, length($0), 1) == "'"'"'")) {
          $0 = substr($0, 2, length($0) - 2)
        }
        v = $0
      }
      END { print v }
    ' "$ENV_FILE")"
  fi
  if [[ -n "$val" ]]; then
    printf '%s' "$val"
  else
    printf '%s' "$default_val"
  fi
}

ensure_service_account_and_dirs() {
  if ! getent group "$SERVICE_GROUP" >/dev/null 2>&1; then
    groupadd --system "$SERVICE_GROUP"
    log "Created system group '$SERVICE_GROUP'."
  fi
  if ! getent passwd "$SERVICE_USER" >/dev/null 2>&1; then
    local nologin_bin="/usr/sbin/nologin"
    [[ -x "$nologin_bin" ]] || nologin_bin="/sbin/nologin"
    [[ -x "$nologin_bin" ]] || nologin_bin="/bin/false"
    useradd --system --gid "$SERVICE_GROUP" --home-dir "$APP_ROOT" --no-create-home --shell "$nologin_bin" "$SERVICE_USER"
    log "Created isolated system user '$SERVICE_USER'."
  fi

  [[ ! -L "$DEFAULT_WORK_DIR" ]] || die "Deployment work directory must not be a symlink"
  mkdir -p "$APP_ROOT" "$RELEASES_DIR" "$DEFAULT_WORK_DIR" "$ENV_DIR"
  chown root:"$SERVICE_GROUP" "$APP_ROOT" "$RELEASES_DIR" "$ENV_DIR"
  chmod 0750 "$APP_ROOT" "$RELEASES_DIR" "$ENV_DIR"
  chown "$SERVICE_USER":"$SERVICE_GROUP" "$DEFAULT_WORK_DIR"
  chmod 0750 "$DEFAULT_WORK_DIR"
}

install_env_if_provided() {
  local uploaded="$1"
  if [[ -n "$uploaded" ]]; then
    [[ -f "$uploaded" ]] || die "uploaded env file missing at $uploaded"
    local tmp_env
    tmp_env="$(mktemp "$ENV_DIR/.env.XXXXXX")" || return 1
    if ! { tr -d '\r' <"$uploaded" >"$tmp_env" &&
           chown root:"$SERVICE_GROUP" "$tmp_env" &&
           chmod 0640 "$tmp_env" &&
           mv -fT "$tmp_env" "$ENV_FILE"; }; then
      rm -f -- "$tmp_env"
      return 1
    fi
    log "Installed production configuration to $ENV_FILE (mode 0640, root:$SERVICE_GROUP)."
  else
    [[ -f "$ENV_FILE" ]] || die "missing $ENV_FILE; supply --env-file-upload for first deploy or --reconfigure-env"
    chown root:"$SERVICE_GROUP" "$ENV_FILE" && chmod 0640 "$ENV_FILE" || return 1
    log "Preserving existing $ENV_FILE (n-th deploy)."
  fi
}

check_port_safety() {
  local port="$1"
  local listeners web_pid
  listeners="$(ss -H -ltnp "sport = :$port")" || die "Could not inspect listeners on port $port."
  [[ -n "$listeners" ]] || return 0

  web_pid="$(systemctl show --property=MainPID --value "$WEB_SERVICE")" ||
    die "Could not verify the dashboard service PID for port $port."
  # Linux shortens the process name shown by ss. Match every reported socket owner by PID.
  if [[ "$web_pid" =~ ^[1-9][0-9]*$ ]] &&
    awk -v owner=",pid=$web_pid,fd=" '
      !gsub(owner, "") || /,pid=[0-9]+,fd=/ { foreign = 1 }
      END { exit foreign }
    ' <<<"$listeners"; then
    return 0
  fi

  printf '%s\n' "$listeners" >&2
  die "port $port is already in use and is not exclusively owned by $WEB_SERVICE. Check the listeners above or configure a free PORT."
}

run_in_release_as_user() {
  local rel_dir="$1"
  shift
  local -a config_options=(--property=UnsetEnvironment=LOCO_CONFIG_FOLDER)
  if [[ "${HONOR_INSTALLED_CONFIG_FOLDER:-0}" == 1 ]]; then config_options=(); fi
  # Apply the same EnvironmentFile syntax, identity, and working directory as the live units.
  systemd-run --quiet --wait --pipe --collect --service-type=exec \
    --uid="$SERVICE_USER" --gid="$SERVICE_GROUP" --working-directory="$rel_dir" \
    --property="EnvironmentFile=$ENV_FILE" "${config_options[@]}" \
    -- "${DEPLOYMENT_CLI_PATH:-$rel_dir/bin/$APP_BIN_NAME}" "$@"
}

write_systemd_units() {
  local work_dir="$1"
  cat >"/etc/systemd/system/$WEB_SERVICE" <<EOF || return 1
[Unit]
Description=$APP_NAME Web Dashboard & API
After=network-online.target postgresql.service
Wants=network-online.target

[Service]
Type=simple
User=$SERVICE_USER
Group=$SERVICE_GROUP
WorkingDirectory=$CURRENT_LINK
EnvironmentFile=$ENV_FILE
Environment=LOCO_ENV=production
UnsetEnvironment=LOCO_CONFIG_FOLDER
ExecStart=$CURRENT_LINK/bin/$APP_BIN_NAME --environment production start
Restart=on-failure
RestartSec=5s
TimeoutStopSec=30s
Nice=10
IOSchedulingClass=best-effort
IOSchedulingPriority=6
MemoryHigh=256M
MemoryMax=512M
TasksMax=128
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true
ReadWritePaths=$work_dir
StandardOutput=journal
StandardError=journal
SyslogIdentifier=auto-backup-pgsql-to-ftp-web

[Install]
WantedBy=multi-user.target
EOF

  cat >"/etc/systemd/system/$SCHEDULER_SERVICE" <<EOF || return 1
[Unit]
Description=$APP_NAME Backup Scheduler
After=network-online.target postgresql.service
Wants=network-online.target

[Service]
Type=simple
User=$SERVICE_USER
Group=$SERVICE_GROUP
WorkingDirectory=$CURRENT_LINK
EnvironmentFile=$ENV_FILE
Environment=LOCO_ENV=production
UnsetEnvironment=LOCO_CONFIG_FOLDER
ExecStart=$CURRENT_LINK/bin/$APP_BIN_NAME --environment production scheduler
Restart=on-failure
RestartSec=15s
TimeoutStopSec=300s
Nice=10
IOSchedulingClass=best-effort
IOSchedulingPriority=6
MemoryHigh=512M
MemoryMax=1G
TasksMax=128
NoNewPrivileges=true
PrivateTmp=true
ProtectSystem=strict
ProtectHome=true
ProtectKernelTunables=true
ProtectKernelModules=true
ProtectControlGroups=true
ReadWritePaths=$work_dir
StandardOutput=journal
StandardError=journal
SyslogIdentifier=auto-backup-pgsql-to-ftp-scheduler

[Install]
WantedBy=multi-user.target
EOF

  chmod 0644 "/etc/systemd/system/$WEB_SERVICE" "/etc/systemd/system/$SCHEDULER_SERVICE"
}

health_host_for_binding() {
  local binding="$1"
  case "$binding" in
    0.0.0.0|""|"::") echo "127.0.0.1" ;;
    *) echo "$binding" ;;
  esac
}

verify_live_health() {
  local port="$1" binding="$2"
  local host attempts=20
  host="$(health_host_for_binding "$binding")"

  for ((i = 1; i <= attempts; i++)); do
    if systemctl is-active --quiet "$WEB_SERVICE" \
      && systemctl is-active --quiet "$SCHEDULER_SERVICE" \
      && curl -fsS --max-time 2 "http://${host}:${port}/api/v1/health" >/dev/null 2>&1; then
      log "Health probe OK: http://${host}:${port}/api/v1/health"
      return 0
    fi
    sleep 1
  done
  return 1
}

prune_old_releases() {
  local current_target prev_target="${1:-}" count=0 dir
  current_target="$(readlink -f "$CURRENT_LINK" 2>/dev/null || true)"
  while IFS= read -r dir; do
    [[ -n "$dir" ]] || continue
    count=$((count + 1))
    if ((count <= KEEP_RELEASES)); then
      continue
    fi
    if [[ "$dir" == "$current_target" || "$dir" == "$prev_target" ]]; then
      continue
    fi
    rm -rf "$dir"
    log "Pruned old release: $dir"
  done < <(find "$RELEASES_DIR" -mindepth 1 -maxdepth 1 -type d -name '[0-9]*Z' | sort -r)
}

cmd_activate() (
  local release_id="" tarball="" expected_sha="" env_upload="" initial_env=0 migrate_activity=0
  while (($# > 0)); do
    case "$1" in
      --release-id) release_id="${2:-}"; shift 2 ;;
      --tarball) tarball="${2:-}"; shift 2 ;;
      --sha256) expected_sha="${2:-}"; shift 2 ;;
      --env-file-upload) env_upload="${2:-}"; shift 2 ;;
      --initial-env) initial_env=1; shift ;;
      --migrate-backup-activity) migrate_activity=1; shift ;;
      *) die "unknown activate flag: $1" ;;
    esac
  done

  [[ "$release_id" =~ ^[0-9]{8}T[0-9]{6}Z$ && -n "$tarball" && -n "$expected_sha" ]] ||
    die "Supply a timestamp release ID, tarball, and SHA-256"
  [[ -f "$tarball" ]] || die "tarball missing: $tarball"

  local actual_sha
  actual_sha="$(sha256sum "$tarball" | awk '{ print $1 }')"
  [[ "$actual_sha" == "$expected_sha" ]] || die "tarball SHA-256 mismatch: expected=$expected_sha actual=$actual_sha"
  log "Verified uploaded bundle SHA-256."

  (umask 077; mkdir -p "$APP_ROOT")
  lock_release_changes
  if ((migrate_activity == 1)); then
    [[ -z "$env_upload" && "$initial_env" == 0 && -f "$ENV_FILE" && -L "$CURRENT_LINK" ]] ||
      die "The backup activity migration requires the installed environment and an existing release."
  fi
  if ((initial_env == 1)); then
    [[ -n "$env_upload" ]] || die "--initial-env requires --env-file-upload"
    [[ ! -e "$ENV_FILE" && ! -L "$ENV_FILE" ]] ||
      die "A production environment now exists. Retry to use it or explicitly request reconfiguration."
  fi
  ensure_service_account_and_dirs
  local candidate_env="${env_upload:-$ENV_FILE}"
  [[ -f "$candidate_env" ]] || die "production environment file is missing; supply --env-file-upload for first deploy or --reconfigure-env"
  local -a prepare_args=(prepare-deployment)
  if [[ ! -e "$ENV_FILE" && ! -L "$ENV_FILE" && ! -e "$CURRENT_LINK" && ! -L "$CURRENT_LINK" ]]; then
    prepare_args+=(--initialize-empty-metadata)
  fi

  if ((migrate_activity == 1)); then
    prepare_args+=(--migrate-backup-activity)
  fi

  local port binding work_dir pg_bin
  port="$(ENV_FILE="$candidate_env" read_env_value "PORT" "5150")"
  binding="$(ENV_FILE="$candidate_env" read_env_value "BINDING" "127.0.0.1")"
  work_dir="$(ENV_FILE="$candidate_env" read_env_value "BACKUP_WORK_DIR" "$DEFAULT_WORK_DIR")"
  pg_bin="$(ENV_FILE="$candidate_env" read_env_value "PG_DUMPALL_PATH" "pg_dumpall")"

  if [[ "$work_dir" != "$DEFAULT_WORK_DIR" ]]; then
    [[ -d "$work_dir" && ! -L "$work_dir" && "$(stat -c '%U:%G' -- "$work_dir")" == "$SERVICE_USER:$SERVICE_GROUP" ]] ||
      die "A custom backup work directory must already be owned by $SERVICE_USER:$SERVICE_GROUP"
  fi

  check_port_safety "$port"

  if ! command -v "$pg_bin" >/dev/null 2>&1; then
    warn "pg_dumpall ('${pg_bin}') not found on VPS PATH. Install postgresql-client before running backups."
  fi

  local rel_dir="$RELEASES_DIR/$release_id"
  [[ ! -e "$rel_dir" && ! -L "$rel_dir" ]] || die "Release $release_id already exists. Build a new release to retry."
  local staged_release="" previous_env=""
  staged_release="$(mktemp -d "$RELEASES_DIR/.candidate.XXXXXX")"
  trap 'if [[ -n "${staged_release:-}" ]]; then rm -rf -- "$staged_release"; fi
        if [[ -n "${previous_env:-}" ]]; then warn "Previous environment saved at $previous_env for recovery."; fi' EXIT
  tar -xzf "$tarball" -C "$staged_release"
  (cd "$staged_release" && sha256sum -c SHA256SUMS --quiet) || die "release checksum check failed"
  [[ ! -e "$staged_release/config/production.local.yaml" && ! -L "$staged_release/config/production.local.yaml" ]] ||
    die "Remove production.local.yaml from the release. Native activation uses the packaged production configuration."

  chown -R root:"$SERVICE_GROUP" "$staged_release"
  chmod -R a+rX,go-w "$staged_release"
  chmod 0750 "$staged_release" "$staged_release/bin/$APP_BIN_NAME"

  local prev_release=""
  if [[ -L "$CURRENT_LINK" ]]; then
    prev_release="$(readlink -f "$CURRENT_LINK" 2>/dev/null || true)"
    [[ "$prev_release" == "$RELEASES_DIR/"* && -d "$prev_release" ]] ||
      die "Cannot verify the active release's metadata configuration"
  elif [[ -e "$CURRENT_LINK" ]]; then
    die "Current release path must be a symlink"
  fi
  if [[ -f "$ENV_FILE" ]]; then
    local installed_id candidate_id installed_config_dir="$staged_release"
    if [[ -n "$prev_release" ]]; then
      installed_config_dir="$prev_release"
    fi
    installed_id="$(HONOR_INSTALLED_CONFIG_FOLDER=1 DEPLOYMENT_CLI_PATH="$staged_release/bin/$APP_BIN_NAME" \
      run_in_release_as_user "$installed_config_dir" --environment production metadata-connection-id)"
    candidate_id="$(ENV_FILE="$candidate_env" \
      run_in_release_as_user "$staged_release" --environment production metadata-connection-id)"
    [[ "$installed_id" =~ ^[0-9a-f]{64}$ && "$installed_id" == "$candidate_id" ]] ||
      die "This deploy cannot change the active metadata database connection. Plan connection changes separately."
  fi

  log "Checking the metadata database, production configuration, and scheduler before activation..."
  (
    ENV_FILE="$candidate_env"
    run_in_release_as_user "$staged_release" --environment production "${prepare_args[@]}"
    run_in_release_as_user "$staged_release" --environment production doctor
    run_in_release_as_user "$staged_release" --environment production scheduler --list
  )
  if [[ -n "$env_upload" && -f "$ENV_FILE" ]]; then
    previous_env="$(mktemp "$ENV_DIR/.previous-env.XXXXXX")"
    cp -p -- "$ENV_FILE" "$previous_env"
  fi
  mv -T -- "$staged_release" "$rel_dir"
  staged_release=""

  local candidate_linked=0
  if ! { install_env_if_provided "$env_upload" &&
         ln -sfn "$rel_dir" "${CURRENT_LINK}.next" &&
         mv -Tf "${CURRENT_LINK}.next" "$CURRENT_LINK" &&
         { candidate_linked=1; } &&
         write_systemd_units "$work_dir" &&
         systemctl daemon-reload &&
         systemctl enable "$WEB_SERVICE" "$SCHEDULER_SERVICE" >/dev/null &&
         systemctl restart "$WEB_SERVICE" "$SCHEDULER_SERVICE" &&
         verify_live_health "$port" "$binding"; }; then
    warn "Post-deploy verification failed! Capturing recent service logs..."
    journalctl -u "$WEB_SERVICE" -u "$SCHEDULER_SERVICE" -n 40 --no-pager >&2 || true
    if ((candidate_linked == 1)) && ! systemctl stop "$WEB_SERVICE" "$SCHEDULER_SERVICE"; then
      die "Could not stop both candidate services. Check systemd before retrying."
    fi
    if [[ -n "$previous_env" ]]; then
      mv -fT -- "$previous_env" "$ENV_FILE"
      previous_env=""
    fi
    if ((candidate_linked == 0)); then
      warn "The current release pointer was preserved."
    elif [[ -n "$prev_release" && -d "$prev_release" && "$prev_release" != "$rel_dir" ]]; then
      warn "Restoring the previous release and environment: $prev_release"
      ln -sfn "$prev_release" "${CURRENT_LINK}.rollback"
      mv -Tf "${CURRENT_LINK}.rollback" "$CURRENT_LINK"
      if write_systemd_units "$(read_env_value "BACKUP_WORK_DIR" "$DEFAULT_WORK_DIR")" &&
        systemctl daemon-reload &&
        systemctl restart "$WEB_SERVICE" "$SCHEDULER_SERVICE" &&
        verify_live_health "$(read_env_value "PORT" "5150")" "$(read_env_value "BINDING" "127.0.0.1")"; then
        warn "Automatic rollback succeeded; previous release is healthy."
      else
        warn "Previous release was restored on disk but did not pass health verification."
      fi
    else
      unlink "$CURRENT_LINK"
      systemctl disable "$WEB_SERVICE" "$SCHEDULER_SERVICE" >/dev/null 2>&1 || true
    fi
    mv -T -- "$rel_dir" "$RELEASES_DIR/.failed-$release_id"
    die "deployment failed health verification"
  fi

  if [[ -n "$previous_env" ]]; then
    rm -f -- "$previous_env"
    previous_env=""
  fi
  if [[ -n "$prev_release" && -d "$prev_release" ]]; then
    ln -sfn "$prev_release" "${PREVIOUS_LINK}.next"
    mv -Tf "${PREVIOUS_LINK}.next" "$PREVIOUS_LINK"
  fi
  prune_old_releases "$prev_release"
  log "Deployed release $release_id cleanly ($WEB_SERVICE and $SCHEDULER_SERVICE active on ${binding}:${port})."
)

cmd_rollback() {
  local current_target prev_target=""
  [[ -L "$CURRENT_LINK" ]] || die "no active current release found"
  current_target="$(readlink -f "$CURRENT_LINK" 2>/dev/null || true)"
  [[ "$current_target" == "$RELEASES_DIR/"* && -d "$current_target" ]] ||
    die "The current release is unavailable"

  [[ -L "$PREVIOUS_LINK" ]] || die "No previous active release was recorded"
  prev_target="$(readlink -f "$PREVIOUS_LINK" 2>/dev/null || true)"
  [[ "$prev_target" == "$RELEASES_DIR/"* && "$prev_target" != "$current_target" && -d "$prev_target" ]] ||
    die "The recorded previous release is unavailable"

  local port binding
  port="$(read_env_value "PORT" "5150")"
  binding="$(read_env_value "BINDING" "127.0.0.1")"

  ln -sfn "$prev_target" "${CURRENT_LINK}.rollback"
  mv -Tf "${CURRENT_LINK}.rollback" "$CURRENT_LINK"
  if ! { systemctl restart "$WEB_SERVICE" "$SCHEDULER_SERVICE" && verify_live_health "$port" "$binding"; }; then
    ln -sfn "$current_target" "${CURRENT_LINK}.rollback"
    mv -Tf "${CURRENT_LINK}.rollback" "$CURRENT_LINK"
    systemctl restart "$WEB_SERVICE" "$SCHEDULER_SERVICE" && verify_live_health "$port" "$binding" ||
      die "Rollback failed and the current release could not be restarted"
    die "Rollback failed; the current release was restored"
  fi
  ln -sfn "$current_target" "${PREVIOUS_LINK}.next"
  mv -Tf "${PREVIOUS_LINK}.next" "$PREVIOUS_LINK"
  log "Rolled back cleanly from $current_target -> $prev_target"
}

cmd_status() {
  local port binding host
  port="$(read_env_value "PORT" "5150")"
  binding="$(read_env_value "BINDING" "127.0.0.1")"
  host="$(health_host_for_binding "$binding")"

  log "Active release: $(readlink -f "$CURRENT_LINK" 2>/dev/null || echo 'none')"
  systemctl status --no-pager --lines=8 "$WEB_SERVICE" "$SCHEDULER_SERVICE" || true
  if curl -fsS "http://${host}:${port}/api/v1/health"; then
    printf '\n'
  else
    warn "Health probe failed at http://${host}:${port}/api/v1/health"
    return 1
  fi
}

SUBCMD="${1:-}"
(($# > 0)) && shift || true

case "$SUBCMD" in
  activate)
    require_root
    require_cmd systemctl
    require_cmd systemd-run
    require_cmd tar
    require_cmd sha256sum
    require_cmd curl
    command -v ss >/dev/null 2>&1 || die "Install iproute2 on the VPS to verify the dashboard port."
    cmd_activate "$@"
    ;;
  rollback)
    require_root
    require_cmd systemctl
    require_cmd curl
    [[ -d "$APP_ROOT" ]] || die "no active current release found"
    lock_release_changes
    cmd_rollback
    ;;
  status)
    require_root
    require_cmd systemctl
    require_cmd curl
    cmd_status
    ;;
  -h|--help|"") usage; [[ -n "$SUBCMD" ]] && exit 0 || exit 1 ;;
  *) die "unknown subcommand: $SUBCMD" ;;
esac
