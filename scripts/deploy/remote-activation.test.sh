#!/usr/bin/env bash
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
fixture="$(mktemp -d)"
trap 'find "$fixture" -depth -delete' EXIT
export FIXTURE="$fixture"
export PATH="$fixture/bin:$PATH"
mkdir -p "$fixture/bin" "$fixture/units" "$fixture/package/bin"
sed -e "s|/opt/auto-backup-pgsql-to-ftp|$fixture/app|g" \
    -e "s|/etc/auto-backup-pgsql-to-ftp|$fixture/etc|g" \
    -e "s|/etc/systemd/system/|$fixture/units/|g" "$repo/scripts/deploy/remote-activate.sh" >"$fixture/activate.sh"

cat >"$fixture/bin/fake-system-command" <<'STUB'
#!/usr/bin/env bash
set -eu
case "${0##*/}" in
  id) echo 0 ;;
  getent|chown|pg_dumpall|journalctl) ;;
  ss)
    if [[ "${1:-}" != *H* ]]; then
      echo 'State Recv-Q Send-Q Local Address:Port Peer Address:Port Process'
    fi
    [[ -z "${PORT_LISTENERS:-}" ]] || printf '%s\n' "$PORT_LISTENERS"
    ;;
  curl) echo '{"status":"ok"}' ;;
  systemctl)
    if [[ "$1" == show ]]; then
      [[ "$*" == *" auto-backup-pgsql-to-ftp-web.service" ]] || exit 1
      printf '%s\n' "${WEB_MAIN_PID:-0}"
    fi
    if [[ -n "${FAIL_START_ID:-}" && "$1" == restart && "$(basename "$(readlink "$FIXTURE/app/current")")" == "$FAIL_START_ID" ]]; then
      exit 1
    fi
    ;;
  systemd-run)
    while [[ "$1" != -- ]]; do
      [[ "$1" != + ]] || exit 1
      if [[ "$1" == --property=EnvironmentFile=* ]]; then
        export FIXTURE_ENV_FILE="${1#--property=EnvironmentFile=}"
      fi
      shift
    done
    shift
    "$@"
    ;;
esac
STUB
chmod 700 "$fixture/bin/fake-system-command"
for name in id getent chown ss pg_dumpall journalctl curl systemctl systemd-run; do
  ln -s fake-system-command "$fixture/bin/$name"
done
cat >"$fixture/package/bin/auto_backup_pgsql_to_ftp-cli" <<'CLI'
#!/usr/bin/env bash
set -euo pipefail
printf '%s\n' "$*" >>"$FIXTURE/checks"
if [[ "${FAIL_PREPARE:-0}" == 1 && "$*" == *prepare-deployment* ]]; then exit 1; fi
if [[ "$*" == *metadata-connection-id ]]; then
  sed -n 's/^DATABASE_URL=//p' "$FIXTURE_ENV_FILE" | sha256sum | cut -d ' ' -f1
fi
CLI
chmod 700 "$fixture/package/bin/auto_backup_pgsql_to_ftp-cli"
(cd "$fixture/package" && sha256sum bin/auto_backup_pgsql_to_ftp-cli >SHA256SUMS)
tar -C "$fixture/package" -czf "$fixture/bundle.tgz" .
sha="$(sha256sum "$fixture/bundle.tgz" | cut -d ' ' -f1)"

activate() {
  bash "$fixture/activate.sh" activate --release-id "$1" --tarball "$fixture/bundle.tgz" --sha256 "$sha" "${@:2}"
}

printf '%s\n' 'DATABASE_URL=postgres://fixture@localhost/metadata' 'FTP_REMOTE_DIR=/backups' >"$fixture/env-first"
if FAIL_PREPARE=1 activate 20261211T180000Z --env-file-upload "$fixture/env-first" --initial-env >"$fixture/failed" 2>&1; then
  echo 'Failed preflight unexpectedly proceeded' >&2
  exit 1
fi
[[ ! -e "$fixture/app/current" && ! -e "$fixture/etc/env" ]]
[[ -z "$(find "$fixture/app/releases" -mindepth 1 -maxdepth 1 -print)" ]]

: >"$fixture/checks"
activate 20261211T180000Z --env-file-upload "$fixture/env-first" --initial-env >"$fixture/success"
[[ ! -L "$fixture/app/previous" ]]
diff -u <(printf '%s\n' '--environment production prepare-deployment --initialize-empty-metadata' \
              '--environment production doctor' '--environment production scheduler --list') "$fixture/checks"

printf '%s\n' 'DATABASE_URL=postgres://fixture@localhost/source' >"$fixture/env-wrong"
if activate 20261211T180500Z --env-file-upload "$fixture/env-wrong" >"$fixture/failed" 2>&1; then
  cat "$fixture/failed" "$fixture/checks" >&2
  echo 'Metadata connection change unexpectedly passed' >&2
  exit 1
fi
grep -q 'cannot change the active metadata database connection' "$fixture/failed"

printf '%s\n' 'DATABASE_URL=postgres://fixture@localhost/metadata' 'FTP_REMOTE_DIR=/backups' >"$fixture/env-next"
if FAIL_START_ID=20261211T181000Z activate 20261211T181000Z --env-file-upload "$fixture/env-next" >"$fixture/failed" 2>&1; then
  echo 'Failed startup unexpectedly passed' >&2
  exit 1
fi
[[ "$(basename "$(readlink "$fixture/app/current")")" == 20261211T180000Z ]]
grep -Fxq 'FTP_REMOTE_DIR=/backups' "$fixture/etc/env"
[[ -d "$fixture/app/releases/.failed-20261211T181000Z" ]]
grep -q 'Automatic rollback succeeded' "$fixture/failed"

owned_listener='LISTEN 0 128 127.0.0.1:5150 0.0.0.0:* users:(("auto_backup_pgs",pid=82985,fd=11))'
if WEB_MAIN_PID=82985 PORT_LISTENERS="$owned_listener" activate 20261211T181500Z \
    --migrate-backup-activity --env-file-upload "$fixture/env-next" >"$fixture/blocked" 2>&1; then
  echo 'The metadata upgrade unexpectedly accepted a replacement environment' >&2
  exit 1
fi
grep -q 'requires the installed environment' "$fixture/blocked"
: >"$fixture/checks"
if ! WEB_MAIN_PID=82985 PORT_LISTENERS="$owned_listener" activate 20261211T181500Z \
    --migrate-backup-activity >"$fixture/upgrade" 2>&1; then
  cat "$fixture/upgrade" >&2
  exit 1
fi
[[ "$(basename "$(readlink "$fixture/app/current")")" == 20261211T181500Z ]]
grep -Fxq -- '--environment production prepare-deployment --migrate-backup-activity' "$fixture/checks"

foreign_listener='LISTEN 0 128 127.0.0.2:5150 0.0.0.0:* users:(("auto_backup_pgs",pid=829850,fd=11))'
unknown_listener='LISTEN 0 128 127.0.0.2:5150 0.0.0.0:*'
shared_listener='LISTEN 0 128 127.0.0.1:5150 0.0.0.0:* users:(("auto_backup_pgs",pid=82985,fd=11),("another",pid=21,fd=4))'
for listeners in "$foreign_listener" "$owned_listener"$'\n'"$foreign_listener" \
                 "$owned_listener"$'\n'"$unknown_listener" "$shared_listener"; do
  : >"$fixture/checks"
  if WEB_MAIN_PID=82985 PORT_LISTENERS="$listeners" activate 20261211T182000Z >"$fixture/blocked" 2>&1; then
    echo 'Activation unexpectedly accepted a port with a foreign or unknown listener' >&2
    exit 1
  fi
  grep -q 'port 5150 is already in use' "$fixture/blocked"
  [[ ! -s "$fixture/checks" && ! -e "$fixture/app/releases/20261211T182000Z" ]]
  [[ "$(basename "$(readlink "$fixture/app/current")")" == 20261211T181500Z ]]
done
echo 'Verified activation order, staged release cleanup, rollback, and port ownership checks.'
