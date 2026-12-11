#!/usr/bin/env bash
set -euo pipefail
repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
sandbox="$(mktemp -d)"
trap 'find "$sandbox" -depth -delete' EXIT
export XDG_CONFIG_HOME="$sandbox/config" MOCK_ROOT="$sandbox"
mkdir -p "$sandbox/bin" "$sandbox/project/scripts/deploy"
export PATH="$sandbox/bin:$PATH"
cp "$repo/deploy.sh" "$sandbox/project/"
cp "$repo/scripts/deploy/"{remote-activate,deployment-settings,bootstrap-discovery,postgres-bootstrap,ssh-auth}.sh "$sandbox/project/scripts/deploy/"
cat >"$sandbox/bin/ssh" <<'STUB'
#!/usr/bin/env bash
set -eu
case " $* " in
  *" -G "*)
    if [[ "${*: -1}" == 192.0.2.10 ]]; then
      user="$(id -un)"
      if [[ " $* " == *" -l deployer "* ]]; then user=deployer; fi
      printf 'user %s\nhostname 192.0.2.10\nport 22\n' "$user"
    else
      printf 'user operator\nhostname fixture.invalid\nport 2222\n'
    fi ;;
  *" -O exit "*) ;;
  *"mktemp -d"*) printf "/tmp/auto-backup-deploy.Fixture1\n" ;;
  *GNU_LIBC_VERSION*) printf 'ARCH=x86_64\nGLIBC=2.39\nHAS_SYSTEMD=1\n' ;;
  *"sudo -n true"*) ;;
  *HAS_ENV*)
    [[ "$*" == *"sudo -n"* ]] || exit 12
    printf 'HAS_ENV=%s\nPORT=29192\n' "$(cat "$MOCK_ROOT/has-env")" ;;
  *release-id*)
    if [[ "$(cat "$MOCK_ROOT/has-env")" == 0 ]]; then
      [[ "$*" == *--initial-env* ]] || exit 13
    elif [[ "$*" == *--initial-env* ]]; then
      exit 14
    fi
    exit "$(cat "$MOCK_ROOT/activate-code")"
    ;;
esac
STUB
cat >"$sandbox/bin/scp" <<'STUB'
#!/usr/bin/env bash
set -eu
for arg in "$@"; do
  if [[ -f "$arg" && "$arg" == */prod.env ]]; then
    [[ $(stat -c %a "$arg") == 600 ]]
    cmp -n "$(wc -c <"$MOCK_ROOT/input.env")" "$MOCK_ROOT/input.env" "$arg"
    grep -Fxq 'BINDING=127.0.0.1' "$arg"
    grep -Eq '^DASHBOARD_ADMIN_TOKEN=[[:xdigit:]]{64}$' "$arg"
    sha256sum <"$arg" >>"$MOCK_ROOT/uploads"
  fi
done
STUB
cat >"$sandbox/bin/ss" <<'STUB'
#!/usr/bin/env bash
printf '%s\n' 'LISTEN 0 128 127.0.0.1:29192 0.0.0.0:*'
STUB
cat >"$sandbox/project/scripts/deploy/build-release.sh" <<'STUB'
#!/usr/bin/env bash
set -eu
printf '%s\n' "$*" >>"$MOCK_ROOT/builds"
printf 'RELEASE_ID=20261211T180000Z\nTARBALL=%s/bundle.tar.gz\nTARBALL_SHA256=mock\n' "$MOCK_ROOT"
STUB
chmod 700 "$sandbox/bin/"* "$sandbox/project/scripts/deploy/build-release.sh"
touch "$sandbox/bundle.tar.gz"
cat >"$sandbox/input.env" <<'ENV'
PORT=29192
DATABASE_URL=postgres://test:synthetic@127.0.0.1/ledger
BACKUP_SOURCE_DATABASE_URL=postgres://test:synthetic@127.0.0.1/postgres
FTP_HOST=fixture.invalid
FTP_USERNAME=test
FTP_PASSWORD=synthetic-fixture
FTP_ALLOW_INSECURE_PLAINTEXT=true
ENV
chmod 600 "$sandbox/input.env"
printf '0\n' >"$sandbox/has-env"
printf '7\n' >"$sandbox/activate-code"
cd "$sandbox/project"
./deploy.sh --non-interactive --host 192.0.2.10 --dry-run </dev/null >"$sandbox/output" 2>&1
grep -q 'Connecting to root@192.0.2.10:22' "$sandbox/output"
./deploy.sh --non-interactive --host deployer@192.0.2.10 --dry-run </dev/null >"$sandbox/output" 2>&1
grep -q 'Connecting to deployer@192.0.2.10:22' "$sandbox/output"
./deploy.sh --non-interactive --host fixture --dry-run </dev/null >"$sandbox/output" 2>&1
grep -q 'Connecting to operator@fixture:2222' "$sandbox/output"
[[ ! -e "$XDG_CONFIG_HOME/auto-backup-pgsql-to-ftp/connection" && ! -e "$sandbox/uploads" ]]
(umask 077; cat "$sandbox/input.env" >"$sandbox/auto-binding.env"; printf 'BINDING=auto\n' >>"$sandbox/auto-binding.env")
if ./deploy.sh --non-interactive --host fixture --env-file "$sandbox/auto-binding.env" </dev/null >"$sandbox/output" 2>&1; then
  echo 'explicit private-address discovery should fail with no private address'
  exit 1
fi
grep -q 'No eligible private IP was found' "$sandbox/output"
profile="$XDG_CONFIG_HOME/auto-backup-pgsql-to-ftp/connection"
[[ "$(stat -c %a "$profile")" == 600 ]]
diff -u <(printf '%s\n' fixture 2222 operator '' auto) "$profile"
./deploy.sh --non-interactive --dry-run </dev/null >"$sandbox/output" 2>&1
grep -q 'Connecting to operator@fixture:2222' "$sandbox/output"
if ./deploy.sh --non-interactive --host fixture </dev/null >"$sandbox/output" 2>&1; then
  echo 'first deployment with no settings should fail'
  exit 1
fi
grep -q 'Supply --env-file' "$sandbox/output"
if ./deploy.sh --non-interactive --host fixture --env-file "$sandbox/input.env" </dev/null >"$sandbox/output" 2>&1; then
  echo 'first simulated activation should fail'
  exit 1
fi
if ! grep -q 'remote activation failed (exit 7)' "$sandbox/output"; then cat "$sandbox/output"; exit 1; fi
printf '0\n' >"$sandbox/activate-code"
./deploy.sh --non-interactive </dev/null >"$sandbox/output" 2>&1
[[ $(wc -l <"$sandbox/uploads") == 2 ]]
[[ $(sort -u "$sandbox/uploads" | wc -l) == 1 ]]
[[ $(stat -c %a "$XDG_CONFIG_HOME/auto-backup-pgsql-to-ftp") == 700 ]]
if grep -Eq 'synthetic-fixture|DASHBOARD_ADMIN_TOKEN=' "$sandbox/output"; then
  echo 'deployment output contained credentials'
  exit 1
fi
printf '1\n' >"$sandbox/has-env"
./deploy.sh --non-interactive </dev/null >"$sandbox/output" 2>&1
[[ $(wc -l <"$sandbox/uploads") == 2 ]]
grep -Fq 'ExitOnForwardFailure=yes -N -L 127.0.0.1:29193:127.0.0.1:29192' "$sandbox/output"
grep -Fq 'http://127.0.0.1:29193' "$sandbox/output"
if ./deploy.sh --non-interactive --env-file "$sandbox/input.env" </dev/null >"$sandbox/output" 2>&1; then
  echo 'unexpected permission to replace VPS settings'
  exit 1
fi
grep -q -- '--reconfigure-env' "$sandbox/output"
./deploy.sh --non-interactive --reconfigure-env --env-file "$sandbox/input.env" </dev/null >"$sandbox/output" 2>&1
[[ $(wc -l <"$sandbox/uploads") == 3 ]]
grep -q -- '--remote-arch x86_64 --remote-glibc 2.39' "$sandbox/builds"
echo 'Unattended deploy, saved retry after failure, protected remote detection, and explicit reconfiguration passed.'
