#!/usr/bin/env bash
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
FIXTURE_APP="$(realpath -- "${1:-$repo/target/debug/auto_backup_pgsql_to_ftp-cli}")"
FIXTURE_DIR="$(mktemp -d)"
export FIXTURE_APP FIXTURE_DIR
trap 'find "$FIXTURE_DIR" -depth -delete' EXIT
mkdir "$FIXTURE_DIR/config" "$FIXTURE_DIR/socket"
cp "$repo/config/production.yaml" "$FIXTURE_DIR/config/"

unshare --map-current-user --net --keep-caps bash -euo pipefail <<'FIXTURE'
cd "$FIXTURE_DIR"
ip link set lo up
printf 'fixture-pw\n' >password
initdb -D pg --no-locale -U admin_fixture --auth=scram-sha-256 --pwfile=password >init.log
pg_ctl -D pg -o "-h 127.0.0.1 -p 55433 -k $FIXTURE_DIR/socket" -l pg.log -w start >/dev/null
trap 'pg_ctl -D pg -m fast -w stop >/dev/null' EXIT

admin() {
  PGPASSWORD=fixture-pw psql -X -w -h 127.0.0.1 -p 55433 -U admin_fixture -v ON_ERROR_STOP=1 "$@"
}
cli() { "$FIXTURE_APP" --environment production "$@"; }
reject() {
  local required="$1"
  shift
  if "$@" >check.log 2>&1 || ! grep -Fq -- "$required" check.log; then
    cat check.log >&2
    exit 1
  fi
}
assert_no_ledger() {
  admin -d "$1" -Atc "SELECT to_regclass('public.seaql_migrations') IS NULL" | grep -Fxq t
}

metadata=auto_backup_pgsql_to_ftp_production
source_db=crm_fixture_production
admin -d postgres <<'SQL' >/dev/null
CREATE ROLE crm_fixture LOGIN PASSWORD 'fixture-pw';
CREATE DATABASE auto_backup_pgsql_to_ftp_production OWNER crm_fixture;
CREATE DATABASE crm_fixture_production OWNER crm_fixture;
SQL
admin -d "$source_db" -c "CREATE TABLE customers (name text); INSERT INTO customers VALUES ('fixture');" >/dev/null
export DATABASE_URL="postgres://crm_fixture:fixture-pw@127.0.0.1:55433/$metadata"
export BACKUP_SOURCE_DATABASE_URL="postgres://crm_fixture:fixture-pw@127.0.0.1:55433/$source_db"
export FTP_HOST=127.0.0.1 FTP_USERNAME=fixture FTP_PASSWORD=fixture FTP_REMOTE_DIR=/backups
export FTP_ALLOW_INSECURE_PLAINTEXT=true DASHBOARD_ADMIN_TOKEN=synthetic-fixture-token
export BINDING=127.0.0.1 DB_AUTO_MIGRATE=false

reject 'current user has no access to tables' cli doctor
FTP_REMOTE_DIR=/public_html/backups reject 'outside public_html' cli prepare-deployment --initialize-empty-metadata
DB_AUTO_MIGRATE=true reject 'DB_AUTO_MIGRATE=false' cli prepare-deployment --initialize-empty-metadata
printf '%s\n' 'database:' '  run_on_start: CREATE TABLE unexpected_startup_write (id integer)' >config/production.local.yaml
reject 'does not allow database.run_on_start' cli prepare-deployment --initialize-empty-metadata
admin -d "$metadata" -Atc "SELECT to_regclass('public.unexpected_startup_write') IS NULL" | grep -Fxq t
unlink config/production.local.yaml
DATABASE_URL="$BACKUP_SOURCE_DATABASE_URL" reject 'Automatic initialization requires the empty' cli prepare-deployment --initialize-empty-metadata
reject 'Metadata migrations are pending' cli prepare-deployment
reject 'exactly its reviewed migration' cli prepare-deployment --migrate-backup-activity
assert_no_ledger "$source_db"
assert_no_ledger "$metadata"
admin -d "$metadata" -c 'CREATE TABLE unexpected_data (id integer); INSERT INTO unexpected_data VALUES (42);' >/dev/null
reject 'Automatic initialization requires the empty' cli prepare-deployment --initialize-empty-metadata
admin -d "$metadata" -Atc 'SELECT id FROM unexpected_data' | grep -Fxq 42
assert_no_ledger "$metadata"
# This table belongs solely to the fixture. Remove it to exercise the fresh path.
admin -d "$metadata" -c 'DROP TABLE unexpected_data' >/dev/null
admin -d "$metadata" -c 'CREATE SCHEMA pgXtoast_fixture' >/dev/null
reject 'Automatic initialization requires the empty' cli prepare-deployment --initialize-empty-metadata
assert_no_ledger "$metadata"
admin -d "$metadata" -c 'DROP SCHEMA pgXtoast_fixture' >/dev/null
object_id="$(admin -d "$metadata" -Atc 'SELECT lo_create(0)')"
reject 'Automatic initialization requires the empty' cli prepare-deployment --initialize-empty-metadata
assert_no_ledger "$metadata"
admin -d "$metadata" -c "SELECT lo_unlink($object_id)" >/dev/null

cli prepare-deployment --initialize-empty-metadata
cli doctor
cli prepare-deployment
admin -d "$metadata" -Atc 'SELECT count(*) FROM seaql_migrations' | grep -Fxq 6
# Recreate the preceding schema in this disposable database and verify an in-place upgrade.
cli db down
admin -d "$metadata" -c "INSERT INTO backup_runs
  (source_label, trigger_kind, status, started_at, finished_at, error_message)
  VALUES ('legacy_fixture', 'manual', 'failed', now(), now(), 'legacy failure')" >/dev/null
reject 'Metadata migrations are pending' cli prepare-deployment
mkdir -m 700 "$FIXTURE_DIR/metadata-recovery"
mkdir "$FIXTURE_DIR/fail-bin"
printf '#!/bin/sh\nexit 1\n' >"$FIXTURE_DIR/fail-bin/pg_dump"
chmod 700 "$FIXTURE_DIR/fail-bin/pg_dump"
PATH="$FIXTURE_DIR/fail-bin:$PATH" BACKUP_WORK_DIR="$FIXTURE_DIR/metadata-recovery" \
  reject 'pg_dump failed' cli prepare-deployment --migrate-backup-activity
reject 'Metadata migrations are pending' cli prepare-deployment
[[ -z "$(find "$FIXTURE_DIR/metadata-recovery" -mindepth 1 -print)" ]]
BACKUP_WORK_DIR="$FIXTURE_DIR/metadata-recovery" cli prepare-deployment --migrate-backup-activity
mapfile -t recovery_files < <(find "$FIXTURE_DIR/metadata-recovery" -name 'metadata-before-activity-*.dump')
[[ "${#recovery_files[@]}" == 1 && "$(stat -c '%a' "${recovery_files[0]}")" == 600 ]]
PGPASSWORD=fixture-pw createdb -h 127.0.0.1 -p 55433 -U admin_fixture recovered_metadata
PGPASSWORD=fixture-pw pg_restore --exit-on-error -h 127.0.0.1 -p 55433 -U admin_fixture \
  -d recovered_metadata "${recovery_files[0]}"
admin -d recovered_metadata -Atc "SELECT error_message FROM backup_runs WHERE source_label = 'legacy_fixture'" | grep -Fxq 'legacy failure'
BACKUP_WORK_DIR="$FIXTURE_DIR/metadata-recovery" cli prepare-deployment --migrate-backup-activity
[[ "$(find "$FIXTURE_DIR/metadata-recovery" -name 'metadata-before-activity-*.dump' | wc -l)" == 1 ]]
admin -d "$metadata" -Atc "SELECT status, error_message, archive_ready_at IS NULL
  FROM backup_runs WHERE source_label = 'legacy_fixture'" | grep -Fxq 'failed|legacy failure|t'
admin -d "$source_db" -Atc 'SELECT name FROM customers' | grep -Fxq fixture
assert_no_ledger "$source_db"
printf '%s\n' 'Metadata preflight verified against isolated PostgreSQL with an unprivileged application role.'
FIXTURE
