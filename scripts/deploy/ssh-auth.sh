#!/usr/bin/env bash
# shellcheck shell=bash

run_ssh() {
  ssh "${SSH_OPTS[@]}" "${VPS_USER}@${VPS_HOST}" "$@"
}

run_scp() {
  scp "${SCP_OPTS[@]}" "$@"
}

run_remote_root() {
  local remote_cmd="$1"
  if [[ "$VPS_USER" == "root" ]]; then
    run_ssh "bash -lc $(printf '%q' "$remote_cmd")"
  elif [[ -n "$SUDO_PW" ]]; then
    printf '%s\n' "$SUDO_PW" | run_ssh "sudo -S -p '' bash -lc $(printf '%q' "$remote_cmd")"
  else
    run_ssh "sudo -n bash -lc $(printf '%q' "$remote_cmd")"
  fi
}

create_remote_stage() {
  local stage
  stage="$(run_ssh 'mktemp -d /tmp/auto-backup-deploy.XXXXXXXX')" || die "Cannot create VPS staging directory"
  [[ "$stage" =~ ^/tmp/auto-backup-deploy\.[[:alnum:]]{8}$ ]] || die "VPS returned an invalid staging directory"
  printf '%s\n' "$stage"
}

find_local_tunnel_port() {
  ss -H -ltn | awk -v preferred="$1" '
    { sub(/^.*:/, "", $4); used[$4] = 1 }
    END {
      if (preferred < 1024) preferred = 1024
      for (port = preferred; port <= 65535; port++) {
        if (!(port in used)) { print port; exit }
      }
      for (port = 1024; port < preferred; port++) {
        if (!(port in used)) { print port; exit }
      }
      exit 1
    }'
}

probe_with_password() {
  local error_file="$1" password="$2" command="$3"
  LC_ALL=C sshpass -d 3 ssh -n -o BatchMode=no -o StrictHostKeyChecking=yes \
    -o NumberOfPasswordPrompts=1 -o PreferredAuthentications=password,keyboard-interactive \
    "${SSH_OPTS[@]}" "${VPS_USER}@${VPS_HOST}" "$command" \
    3< <(printf '%s\n' "$password") 2>"$error_file"
}

probe_ssh() (
  set +x
  local command="$1" result password rc=0 error_file="$TMP_DIR/ssh-probe.err"
  local -a keyring=(application auto-backup-pgsql-to-ftp purpose ssh-password
    host "$DESTINATION_HOST" port "$VPS_PORT" user "$VPS_USER")

  if result="$(LC_ALL=C ssh -n -o BatchMode=yes "${SSH_OPTS[@]}" "${VPS_USER}@${VPS_HOST}" "$command" 2>"$error_file")"; then
    cat "$error_file" >&2
    printf '%s\n' "$result"
    return 0
  fi
  if ! grep -Eq 'Permission denied \([^)]*(password|keyboard-interactive)' "$error_file"; then
    if ((NON_INTERACTIVE == 0)) && grep -q 'Permission denied (publickey' "$error_file"; then
      run_ssh "$command" </dev/null
      return
    fi
    cat "$error_file" >&2
    return 1
  fi
  if ! command -v sshpass >/dev/null || ! command -v secret-tool >/dev/null; then
    ((NON_INTERACTIVE == 0)) || die "Set up an SSH key or install sshpass and secret-tool for saved password access."
    warn "Install sshpass and secret-tool to save your SSH password. OpenSSH will prompt for this login."
    run_ssh "$command" </dev/null
    return
  fi

  password="$(timeout 15s secret-tool lookup "${keyring[@]}" 2>/dev/null)" || password=""
  if [[ -n "$password" ]]; then
    if probe_with_password "$error_file" "$password" "$command"; then
      return 0
    else
      rc=$?
    fi
    cat "$error_file" >&2
    if ((rc != 5)) && ! grep -q 'Permission denied' "$error_file"; then
      return "$rc"
    fi
    warn "The saved SSH password was rejected."
  fi
  ((NON_INTERACTIVE == 0)) || die "No working saved SSH password. Run the deploy interactively to enter it."

  password="$(prompt_secret "SSH password for ${VPS_USER}@${VPS_HOST}")"
  if ! probe_with_password "$error_file" "$password" "$command"; then
    cat "$error_file" >&2
    die "SSH login failed. The password was not saved."
  fi
  if ((DRY_RUN == 0)); then
    if printf '%s' "$password" |
      timeout 30s secret-tool store --label="Production SSH: ${VPS_USER}@${VPS_HOST}:${VPS_PORT}" "${keyring[@]}" >/dev/null 2>&1; then
      log "Saved the SSH password in your system keyring." >&2
    else
      warn "SSH login succeeded, but the system keyring could not save the password. Unlock it and retry."
    fi
  fi
)
