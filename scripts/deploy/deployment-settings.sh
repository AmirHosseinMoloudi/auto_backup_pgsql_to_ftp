#!/usr/bin/env bash
# shellcheck shell=bash

# shellcheck source=scripts/deploy/bootstrap-discovery.sh
source "$(dirname "${BASH_SOURCE[0]}")/bootstrap-discovery.sh"
# shellcheck source=scripts/deploy/postgres-bootstrap.sh
source "$(dirname "${BASH_SOURCE[0]}")/postgres-bootstrap.sh"

deploy_state_dir() {
  local dir="${XDG_CONFIG_HOME:-$HOME/.config}/auto-backup-pgsql-to-ftp"
  [[ "$dir" == /* ]] || die "XDG_CONFIG_HOME must be absolute"
  (umask 077; mkdir -p -- "$dir") || die "Cannot create deployment settings directory: $dir"
  [[ ! -L "$dir" && -O "$dir" ]] || die "Deployment settings directory must be owned by your user: $dir"
  chmod 0700 -- "$dir" || die "Cannot protect deployment settings directory: $dir"
  printf '%s' "$dir"
}

private_state_file() {
  [[ -f "$1" && ! -L "$1" && -O "$1" && "$(stat -c '%a' -- "$1")" == 600 ]]
}

save_state_file() {
  local destination="$1" temporary
  temporary="$(mktemp -- "${destination%/*}/.deploy.XXXXXX")" || return 1
  if ! cat >"$temporary" || ! mv -fT -- "$temporary" "$destination"; then
    unlink "$temporary"
    return 1
  fi
}

environment_setting() {
  local file="$1" key="$2"
  # Read simple assignments for bootstrap decisions. Systemd loads the actual environment.
  awk -v key="$key" '
    $0 ~ "^[[:space:]]*" key "=" {
      sub(/^[^=]*=/, "")
      gsub(/^[[:space:]]+|[[:space:]]+$/, "")
      if ($0 ~ /^".*"$/ || $0 ~ /^\047.*\047$/) $0=substr($0, 2, length($0)-2)
      value=$0
    }
    END { print value }
  ' "$file"
}

prompt_line() {
  local label="$1" default_val="${2:-}" input=""
  if [[ -n "$default_val" ]]; then
    read -r -p "$label [$default_val]: " input || die "input ended while reading $label"
    printf '%s' "${input:-$default_val}"
  else
    while true; do
      read -r -p "$label: " input || die "input ended while reading $label"
      [[ -n "$input" ]] && break
    done
    printf '%s' "$input"
  fi
}

prompt_secret() {
  local label="$1" input=""
  while true; do
    IFS= read -rs -p "$label: " input || die "input ended while reading $label"
    printf '\n' >&2
    if [[ -n "$input" ]]; then
      printf '%s' "$input"
      return 0
    fi
    warn "Value cannot be empty."
  done
}

generate_token() {
  if command -v openssl >/dev/null 2>&1; then
    openssl rand -hex 32
  else
    od -An -tx1 -N32 /dev/urandom | tr -d ' \n'
  fi
}

append_ftp_setting() {
  local key="$1" value="$2"
  [[ "$value" != *[$'\r\n']* ]] || die "$key must fit on one line"
  value="${value//\\/\\\\}"
  value="${value//\"/\\\"}"
  printf '\n%s="%s"\n' "$key" "$value" >>"$ENV_UPLOAD_LOCAL"
}

ftp_assignment() {
  awk -v key="$2" '$0 ~ "^[[:blank:]]*" key "=" { line=$0 } END { if (line != "") print line }' "$1"
}

collect_ftp_settings() {
  local key value entry prompted=0 use_cache=0
  local -a keys=(FTP_HOST FTP_USERNAME FTP_PASSWORD FTP_ALLOW_INSECURE_PLAINTEXT FTP_REMOTE_DIR FTP_PORT)
  for key in "${keys[@]}"; do
    if [[ -z "$(environment_setting "$ENV_UPLOAD_LOCAL" "$key")" && -n "${!key:-}" ]]; then
      append_ftp_setting "$key" "${!key}"
    fi
  done
  if ((${RECONFIGURE_ENV:-0} == 0)) && [[ -e "$SAVED_FTP_ENV" || -L "$SAVED_FTP_ENV" ]]; then
    private_state_file "$SAVED_FTP_ENV" || die "Unsafe saved FTP settings permissions: $SAVED_FTP_ENV"
    use_cache=1
    for key in FTP_HOST FTP_USERNAME; do
      value="$(environment_setting "$ENV_UPLOAD_LOCAL" "$key")"
      if [[ -n "$value" && "$value" != "$(environment_setting "$SAVED_FTP_ENV" "$key")" ]]; then
        use_cache=0
      fi
    done
  fi
  if ((use_cache == 1)); then
    for key in "${keys[@]}"; do
      [[ -z "$(environment_setting "$ENV_UPLOAD_LOCAL" "$key")" ]] || continue
      entry="$(ftp_assignment "$SAVED_FTP_ENV" "$key")"
      if [[ -n "$entry" ]]; then
        printf '\n%s\n' "$entry" >>"$ENV_UPLOAD_LOCAL"
      fi
    done
  fi
  for key in FTP_HOST FTP_USERNAME FTP_PASSWORD FTP_ALLOW_INSECURE_PLAINTEXT; do
    [[ -z "$(environment_setting "$ENV_UPLOAD_LOCAL" "$key")" ]] || continue
    ((NON_INTERACTIVE == 0)) ||
      die "Missing $key. Provide the production FTP settings in a private --env-file or through your secret manager."
    case "$key" in
      FTP_HOST) value="$(prompt_line "FTP server address")" ;;
      FTP_USERNAME) value="$(prompt_line "FTP username")" ;;
      FTP_PASSWORD) value="$(prompt_secret "FTP password")" ;;
      FTP_ALLOW_INSECURE_PLAINTEXT)
        value="$(prompt_line "Allow unencrypted FTP on the backup network? (y/N)" "N")"
        case "$value" in
          [Yy]|[Yy][Ee][Ss]) value=true ;;
          *) die "Plain FTP requires explicit approval before credentials or backups can be sent." ;;
        esac
        ;;
    esac
    append_ftp_setting "$key" "$value"
    prompted=1
  done
  [[ "$(environment_setting "$ENV_UPLOAD_LOCAL" FTP_ALLOW_INSECURE_PLAINTEXT)" == true ]] ||
    die "Set FTP_ALLOW_INSECURE_PLAINTEXT=true only if you have approved plain FTP on the backup network."
  if ((prompted == 1)); then
    if [[ -z "$(environment_setting "$ENV_UPLOAD_LOCAL" FTP_REMOTE_DIR)" ]]; then
      while true; do
        value="$(prompt_line "FTP backup directory (path on the FTP server)" "/backups")"
        value="/${value#/}"
        if [[ "$value" != *[[:space:][:cntrl:]]* && "$value/" != */../* && ${#value} -le 256 ]]; then
          break
        fi
        warn "Enter an FTP path up to 256 characters, without whitespace or '..' segments."
      done
      log "FTP backup directory from the server root: $value"
      append_ftp_setting FTP_REMOTE_DIR "$value"
    fi
    for key in "${keys[@]}"; do
      ftp_assignment "$ENV_UPLOAD_LOCAL" "$key"
    done | save_state_file "$SAVED_FTP_ENV"
    log "Saved FTP settings for this VPS (mode 0600)."
  fi
}

collect_production_env() {
  local probe binding port pg_port db_url src_url find_postgres=0 find_private_binding=0
  local -a candidates

  collect_ftp_settings
  db_url="$(environment_setting "$ENV_UPLOAD_LOCAL" DATABASE_URL)"
  src_url="$(environment_setting "$ENV_UPLOAD_LOCAL" BACKUP_SOURCE_DATABASE_URL)"
  if [[ -n "$db_url" || -n "$src_url" ]]; then
    [[ -n "$db_url" && -n "$src_url" ]] || die "Supply both PostgreSQL URIs or omit both for automatic setup."
  else
    ((${RECONFIGURE_ENV:-0} == 0)) || die "Supply both PostgreSQL URIs when replacing an installed environment."
    ((NON_INTERACTIVE == 0)) || die "Supply --env-file with both PostgreSQL URIs for unattended deployment."
    find_postgres=1
  fi

  binding="$(environment_setting "$ENV_UPLOAD_LOCAL" BINDING)"
  port="$(environment_setting "$ENV_UPLOAD_LOCAL" PORT)"
  if [[ "$binding" == auto ]]; then
    find_private_binding=1
  fi
  if [[ -z "$port" ]] || ((find_postgres == 1 || find_private_binding == 1)); then
    probe="$(discover_bootstrap_settings "$find_postgres" "$find_private_binding")" || die "Cannot discover first-time deployment settings on the VPS."
  fi
  if ((find_private_binding == 1)); then
    binding="$(select_private_binding "$probe")" || return 1
    log "Selected private dashboard address $binding."
    printf '\nBINDING=%s\n' "$binding" >>"$ENV_UPLOAD_LOCAL"
  elif [[ -z "$binding" ]]; then
    binding=127.0.0.1
    printf '\nBINDING=%s\n' "$binding" >>"$ENV_UPLOAD_LOCAL"
  fi
  if [[ -z "$port" ]]; then
    port="$(sed -n 's/^PORT=//p' <<<"$probe")"
    [[ "$port" =~ ^[0-9]+$ ]] || die "No free dashboard port in 5150–5199. Set PORT in --env-file."
    printf '\nPORT=%s\n' "$port" >>"$ENV_UPLOAD_LOCAL"
  fi
  if [[ -z "$(environment_setting "$ENV_UPLOAD_LOCAL" HOST)" ]]; then
    printf '\nHOST=http://127.0.0.1:%s\n' "$port" >>"$ENV_UPLOAD_LOCAL"
  fi
  if [[ -z "$db_url" ]]; then
    mapfile -t candidates < <(sed -n 's/^PG_PORT=//p' <<<"$probe")
    ((${#candidates[@]} == 1)) ||
      die "Expected one local PostgreSQL cluster on the VPS. Set both PostgreSQL URIs in --env-file to select a cluster."
    pg_port="${candidates[0]}"
    log "Found PostgreSQL on VPS port $pg_port and dashboard address $binding:$port."
    configure_postgres_bootstrap "$pg_port" || return 1
  fi
  if [[ -z "$(environment_setting "$ENV_UPLOAD_LOCAL" BACKUP_WORK_DIR)" ]]; then
    printf '\nBACKUP_WORK_DIR=/opt/auto-backup-pgsql-to-ftp/work\n' >>"$ENV_UPLOAD_LOCAL"
  fi
}
