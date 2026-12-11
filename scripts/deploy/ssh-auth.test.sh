#!/usr/bin/env bash
set -euo pipefail
work="$(mktemp -d)"
trap 'find "$work" -depth -delete' EXIT
# shellcheck source=scripts/deploy/ssh-auth.sh
source "$(dirname "${BASH_SOURCE[0]}")/ssh-auth.sh"
die() { printf '%s\n' "$*" >&2; exit 1; }
warn() { printf '%s\n' "$*" >&2; }
log() { printf '%s\n' "$*"; }
prompt_secret() {
  [[ "$1" == 'SSH password for root@fixture.invalid' ]]
  printf 'asked\n' >>"$work/prompts"
  printf '%s' 'fake: password $ with punctuation'
}
ssh() {
  if [[ "${HOST_KEY_CHANGED:-0}" == 1 ]]; then
    printf 'Host key verification failed.\n' >&2
    return 255
  fi
  if [[ " $* " == *' BatchMode=yes '* ]]; then
    printf 'root@fixture.invalid: Permission denied (publickey,password).\n' >&2
    return 255
  fi
  return 128
}
timeout() {
  shift
  "$@"
}
secret-tool() {
  local operation="$1"
  shift
  [[ " $* " == *' application auto-backup-pgsql-to-ftp '* && " $* " == *' user root '* && " $* " == *' host fixture.invalid '* && " $* " == *' port 2222 '* ]]
  case "$operation" in
    lookup) [[ -f "$work/keyring" ]] && cat "$work/keyring" ;;
    store) cat >"$work/keyring" ;;
  esac
}
sshpass() {
  local password fd
  [[ "$1" == -d ]]
  fd="$2"
  shift 2
  IFS= read -r -u "$fd" password
  [[ "$password" == 'fake: password $ with punctuation' ]] || return 5
  [[ "$1" == ssh && " $* " == *' StrictHostKeyChecking=yes '* ]]
  [[ " $* " != *'fake: password $ with punctuation'* ]]
  [[ "${REJECT_PASSWORD:-0}" == 0 ]] || return 5
  printf 'PROBE_OK\n'
}
TMP_DIR="$work"
SSH_OPTS=()
VPS_USER=root
VPS_HOST=fixture.invalid
DESTINATION_HOST=fixture.invalid
VPS_PORT=2222
NON_INTERACTIVE=0
DRY_RUN=0
if (REJECT_PASSWORD=1 probe_ssh test) >"$work/output" 2>"$work/error"; then
  echo 'Unexpected password authentication success'
  exit 1
fi
[[ ! -e "$work/keyring" ]]
DRY_RUN=1 probe_ssh test >"$work/output" 2>"$work/error"
grep -Fxq PROBE_OK "$work/output"
[[ ! -e "$work/keyring" ]]
probe_ssh test >"$work/output" 2>"$work/error"
grep -Fxq PROBE_OK "$work/output"
grep -Fxq 'fake: password $ with punctuation' "$work/keyring"
NON_INTERACTIVE=1 probe_ssh test >"$work/output" 2>"$work/error"
grep -Fxq PROBE_OK "$work/output"
[[ "$(wc -l <"$work/prompts")" == 3 ]]
! grep -Fq 'fake: password $ with punctuation' "$work/output" "$work/error"
if HOST_KEY_CHANGED=1 probe_ssh test >"$work/output" 2>"$work/error"; then
  echo 'Unexpected password retry after host key verification failed'
  exit 1
fi
grep -Fxq 'Host key verification failed.' "$work/error"
[[ "$(wc -l <"$work/prompts")" == 3 ]]
echo 'Verified password is saved and reused without prompts; rejected password is never saved'
