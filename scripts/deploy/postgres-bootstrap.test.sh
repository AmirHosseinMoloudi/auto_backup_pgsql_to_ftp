#!/usr/bin/env bash
set -euo pipefail
test_dir="$(mktemp -d)"
trap 'find "$test_dir" -depth -delete' EXIT
# shellcheck source=scripts/deploy/deployment-settings.sh
source "$(dirname "${BASH_SOURCE[0]}")/deployment-settings.sh"
die() { printf '%s\n' "$*" >&2; exit 1; }
log() { :; }
warn() { :; }
prompt_line() {
  case "$1" in
    'PostgreSQL username')
      [[ "${DENY_POSTGRES_PROMPTS:-0}" == 0 ]] || return 1
      printf '%s' 'backup user'
      ;;
    'FTP server address'|'FTP username'|'FTP backup directory (path on the FTP server)'|'Allow unencrypted FTP on the backup network? (y/N)')
      [[ "${ALLOW_FTP_PROMPTS:-0}" == 1 ]] || return 1
      case "$1" in
        'FTP server address') printf '%s' ftp.invalid ;;
        'FTP username') printf '%s' fixture-user ;;
        'FTP backup directory (path on the FTP server)')
          printf 'directory\n' >>"$test_dir/directory-prompts"
          if [[ "$(wc -l <"$test_dir/directory-prompts")" == 1 ]]; then
            printf '%s' backups/test
          else
            printf '%s' /backups/test
          fi ;;
        *) printf '%s' y ;;
      esac ;;
    *) return 1 ;;
  esac
}
prompt_secret() {
  case "$1" in
    'FTP password')
      [[ "${ALLOW_FTP_PROMPTS:-0}" == 1 ]] || return 1
      printf '%s' 'fixture-"password\' ;;
    'PostgreSQL password')
      [[ "${DENY_POSTGRES_PROMPTS:-0}" == 0 ]] || return 1
      printf '%s' "${POSTGRES_INPUT_PASSWORD:-p@ss:/#%}"
      ;;
    *) return 1 ;;
  esac
}
run_remote_root() {
  [[ "$*" == *pg_isready* ]]
  [[ "${FAIL_DISCOVERY:-0}" == 0 ]] || return 1
  printf '%s\n' "${DISCOVERED_BINDINGS-BINDING=10.4.3.2}" 'PORT=5151' 'PG_PORT=55433'
}
run_ssh() {
  local password sql
  IFS= read -r password
  sql="$(cat)"
  [[ "$password" == 'p@ss:/#%' && "$*" == *55433* && "$*" != *'p@ss:/#%'* ]] || return 1
  if [[ "$sql" == 'SELECT 1;' ]]; then
    return 0
  fi
  [[ "${FAIL_PROVISION:-0}" == 0 ]] || return 1
  printf 'provisioned\n' >>"$test_dir/provisioned"
}
ENV_UPLOAD_LOCAL="$test_dir/prod.env"
SAVED_FTP_ENV="$test_dir/target.ftp.env"
SAVED_POSTGRES_PROFILE="$test_dir/target.postgres"
NON_INTERACTIVE=0
cat >"$ENV_UPLOAD_LOCAL" <<'ENV'
FTP_HOST=ftp.invalid
FTP_USERNAME=fixture-user
FTP_PASSWORD=fixture-password
FTP_REMOTE_DIR=/backups
FTP_ALLOW_INSECURE_PLAINTEXT=true
ENV
cp "$ENV_UPLOAD_LOCAL" "$test_dir/initial.env"
if (POSTGRES_INPUT_PASSWORD=bad-password collect_production_env) >"$test_dir/errors" 2>&1; then
  echo 'Unexpectedly accepted a rejected PostgreSQL login'
  exit 1
fi
[[ ! -e "$SAVED_POSTGRES_PROFILE" ]]
cp "$test_dir/initial.env" "$ENV_UPLOAD_LOCAL"
if (FAIL_PROVISION=1 collect_production_env) >"$test_dir/errors" 2>&1; then
  echo 'Unexpectedly succeeded without database creation rights'
  exit 1
fi
grep -q 'Cannot set up the metadata database' "$test_dir/errors"
[[ "$(stat -c %a "$SAVED_POSTGRES_PROFILE")" == 600 ]]
cp "$test_dir/initial.env" "$ENV_UPLOAD_LOCAL"
DENY_POSTGRES_PROMPTS=1 collect_production_env
grep -Fxq 'DATABASE_URL=postgres://backup%20user:p%40ss%3A%2F%23%25@127.0.0.1:55433/auto_backup_pgsql_to_ftp_production' "$ENV_UPLOAD_LOCAL"
grep -Fxq 'BACKUP_SOURCE_DATABASE_URL=postgres://backup%20user:p%40ss%3A%2F%23%25@127.0.0.1:55433/postgres' "$ENV_UPLOAD_LOCAL"
grep -Fxq 'BINDING=127.0.0.1' "$ENV_UPLOAD_LOCAL"
grep -Fxq 'PORT=5151' "$ENV_UPLOAD_LOCAL"
grep -Fxq 'provisioned' "$test_dir/provisioned"
echo 'PostgreSQL login is saved before database creation and reused on retry'

(umask 077; : >"$ENV_UPLOAD_LOCAL")
if (ALLOW_FTP_PROMPTS=1 FAIL_DISCOVERY=1 collect_production_env) >"$test_dir/errors" 2>&1; then
  echo 'Expected simulated discovery to fail'
  exit 1
fi
grep -q 'Cannot discover first-time deployment settings' "$test_dir/errors"
[[ "$(stat -c %a "$SAVED_FTP_ENV")" == 600 ]]
[[ "$(wc -l <"$test_dir/directory-prompts")" == 1 ]]
grep -Fxq 'FTP_REMOTE_DIR="/backups"' "$SAVED_FTP_ENV"
grep -Fxq 'FTP_PASSWORD="fixture-\"password\\"' "$SAVED_FTP_ENV"
(umask 077; : >"$ENV_UPLOAD_LOCAL")
collect_production_env
grep -Fxq 'FTP_PASSWORD="fixture-\"password\\"' "$ENV_UPLOAD_LOCAL"
grep -q '^DATABASE_URL=' "$ENV_UPLOAD_LOCAL"
echo 'FTP answers survived failed discovery and were reused without prompts'

(umask 077; printf 'FTP_HOST=another.invalid\n' >"$ENV_UPLOAD_LOCAL")
if (NON_INTERACTIVE=1 collect_ftp_settings) >"$test_dir/errors" 2>&1; then
  echo 'Unexpectedly reused saved credentials for a different FTP host'
  exit 1
fi
grep -q 'Missing FTP_USERNAME' "$test_dir/errors"
echo 'Changing the FTP host requires credentials for the new host'

(umask 077; printf 'BINDING=auto\n' >"$ENV_UPLOAD_LOCAL")
SSH_LOCAL_ADDRESS=10.4.3.2 \
  DISCOVERED_BINDINGS=$'BINDING=10.0.0.9\nBINDING=10.4.3.2' collect_production_env
grep -Fxq 'BINDING=10.4.3.2' "$ENV_UPLOAD_LOCAL"

(umask 077; printf 'BINDING=auto\n' >"$ENV_UPLOAD_LOCAL")
DISCOVERED_BINDINGS=$'BINDING=10.0.0.9\nBINDING=100.80.3.2\nVPN_BINDING=100.80.3.2' collect_production_env
grep -Fxq 'BINDING=100.80.3.2' "$ENV_UPLOAD_LOCAL"

(umask 077; printf 'BINDING=auto\n' >"$ENV_UPLOAD_LOCAL")
if (DISCOVERED_BINDINGS='' collect_production_env) >"$test_dir/errors" 2>&1; then
  echo 'Unexpectedly selected a binding for a public-only VPS'
  exit 1
fi
grep -q 'No eligible private IP was found on the VPS' "$test_dir/errors"
echo 'Opt-in private discovery prefers the SSH or VPN address and reports public-only VPSes clearly'

(umask 077; : >"$ENV_UPLOAD_LOCAL")
DISCOVERED_BINDINGS='' collect_production_env
grep -Fxq 'BINDING=127.0.0.1' "$ENV_UPLOAD_LOCAL"
echo 'A public-only VPS defaults to loopback'

(umask 077; printf 'BINDING=10.4.3.8\n' >"$ENV_UPLOAD_LOCAL")
DISCOVERED_BINDINGS='' collect_production_env
[[ "$(environment_setting "$ENV_UPLOAD_LOCAL" BINDING)" == 10.4.3.8 ]]
echo 'An explicitly configured dashboard address is preserved'

ss() { printf '%s\n' 'LISTEN 0 128 127.0.0.1:5150 0.0.0.0:*'; }
ip() {
  printf '%s\n' \
    '2 eth0 inet 203.0.113.12/24 scope global eth0' \
    '3 eth1 inet 10.4.3.2/24 scope global eth1' \
    '4 tailscale0 inet 100.80.3.2/32 scope global tailscale0' \
    '5 docker0 inet 172.17.0.1/16 scope global docker0'
}
export -f ss ip
run_remote_root() { bash -c "$1"; }
probe="$(discover_bootstrap_settings 0 1)"
[[ "$probe" == $'BINDING=10.4.3.2\nBINDING=100.80.3.2\nVPN_BINDING=100.80.3.2\nPORT=5151' ]]
echo 'VPS probe excludes public and container addresses and selects an unused port'
