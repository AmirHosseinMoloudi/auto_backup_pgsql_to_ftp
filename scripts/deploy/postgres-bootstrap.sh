#!/usr/bin/env bash
# shellcheck shell=bash

uri_component() {
  local LC_ALL=C value="$1" char i
  for ((i=0; i<${#value}; i++)); do
    char="${value:i:1}"
    case "$char" in
      [a-zA-Z0-9.~_-]) printf '%s' "$char" ;;
      *) printf '%%%02X' "'$char" ;;
    esac
  done
}

run_postgres_bootstrap_sql() {
  local port="$1" user="$2" password="$3" sql="$4" script
  # The password travels over SSH stdin. psql receives it through its environment.
  script='set -euo pipefail
IFS= read -r PGPASSWORD
export PGPASSWORD PGCONNECT_TIMEOUT=5
exec psql -X -w -q -t -A -v ON_ERROR_STOP=1 -h 127.0.0.1 -p "$1" -U "$2" -d postgres'
  printf '%s\n' "$password" "$sql" |
    run_ssh "bash -c $(printf '%q' "$script") bootstrap $(printf '%q' "$port") $(printf '%q' "$user")" >/dev/null 2>&1
}

provision_metadata_database() {
  local port="$1" user="$2" password="$3" sql
  sql="$(cat <<'SQL'
SET statement_timeout = '30s';
SELECT pg_advisory_lock(192472163, 5150);
SELECT 'CREATE DATABASE auto_backup_pgsql_to_ftp_production'
WHERE NOT EXISTS (SELECT FROM pg_database WHERE datname = 'auto_backup_pgsql_to_ftp_production') \gexec
DO $ownership$
BEGIN
  IF NOT EXISTS (
    SELECT FROM pg_database
    WHERE datname = 'auto_backup_pgsql_to_ftp_production'
      AND datdba = (SELECT oid FROM pg_roles WHERE rolname = current_user)
  ) THEN
    RAISE EXCEPTION 'The metadata database belongs to another role';
  END IF;
END
$ownership$;
SQL
)"
  run_postgres_bootstrap_sql "$port" "$user" "$password" "$sql" ||
    die "Cannot set up the metadata database. Check database ownership and permission to create the database."
}

configure_postgres_bootstrap() (
  set +x
  local pg_port="$1" user password uri authenticated=0
  local -a saved

  if [[ -e "$SAVED_POSTGRES_PROFILE" || -L "$SAVED_POSTGRES_PROFILE" ]]; then
    private_state_file "$SAVED_POSTGRES_PROFILE" || die "Unsafe saved PostgreSQL profile permissions: $SAVED_POSTGRES_PROFILE"
    mapfile -t saved <"$SAVED_POSTGRES_PROFILE"
    ((${#saved[@]} == 3)) && [[ -n "${saved[1]}" && -n "${saved[2]}" ]] ||
      die "Invalid saved PostgreSQL profile: $SAVED_POSTGRES_PROFILE"
    if [[ "${saved[0]}" == "$pg_port" ]]; then
      user="${saved[1]}"
      password="${saved[2]}"
      if run_postgres_bootstrap_sql "$pg_port" "$user" "$password" 'SELECT 1;'; then
        authenticated=1
        log "Reusing saved PostgreSQL login for this VPS."
      else
        warn "The saved PostgreSQL login could not be verified."
      fi
    fi
  fi

  if ((authenticated == 0)); then
    user="$(prompt_line "PostgreSQL username" "postgres")" || return 1
    password="$(prompt_secret "PostgreSQL password")" || return 1
    run_postgres_bootstrap_sql "$pg_port" "$user" "$password" 'SELECT 1;' ||
      die "Cannot sign in to PostgreSQL on the VPS. Check the username, password, and local TCP access."
    printf '%s\n' "$pg_port" "$user" "$password" |
      save_state_file "$SAVED_POSTGRES_PROFILE" || die "Cannot save the PostgreSQL profile"
    log "Saved PostgreSQL login for this VPS (mode 0600)."
  fi

  provision_metadata_database "$pg_port" "$user" "$password"
  uri="postgres://$(uri_component "$user"):$(uri_component "$password")@127.0.0.1:$pg_port"
  printf '\nDATABASE_URL=%s/auto_backup_pgsql_to_ftp_production\nBACKUP_SOURCE_DATABASE_URL=%s/postgres\n' "$uri" "$uri" >>"$ENV_UPLOAD_LOCAL"
)
