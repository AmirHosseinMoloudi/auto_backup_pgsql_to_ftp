#!/usr/bin/env bash
# shellcheck shell=bash

discover_bootstrap_settings() {
  local find_postgres="$1" find_private_binding="$2"
  run_remote_root "FIND_POSTGRES=$find_postgres; FIND_PRIVATE_BINDING=$find_private_binding;"'
    set -euo pipefail
    command -v ss >/dev/null || { echo "Install iproute2 on the VPS." >&2; exit 1; }
    listeners="$(ss -H -ltnp)"
    if ((FIND_POSTGRES == 1)); then
      command -v pg_isready >/dev/null && command -v psql >/dev/null ||
        { echo "Install the PostgreSQL client tools on the VPS." >&2; exit 1; }
      mapfile -t ports < <(
        {
          printf "%s\n" 5432
          if command -v pg_lsclusters >/dev/null; then
            pg_lsclusters --no-header | awk "\$4 ~ /^online/ {print \$3}"
          fi
          printf "%s\n" "$listeners" |
            awk "/\"postgres\"/ {sub(/^.*:/, \"\", \$4); print \$4}"
        } | sort -nu
      )
      for port in "${ports[@]}"; do
        if [[ "$port" =~ ^[0-9]+$ ]] && pg_isready -q -t 2 -h 127.0.0.1 -p "$port"; then
          printf "PG_PORT=%s\n" "$port"
        fi
      done
    fi

    if ((FIND_PRIVATE_BINDING == 1)) && command -v ip >/dev/null; then
      ip -o -4 address show scope global up |
        awk "\$2 !~ /^(docker|br-|veth|cni|podman|virbr|flannel|cali)/ {
          split(\$4, addr, \"/\")
          if (addr[1] ~ /^(10\\.|172\\.(1[6-9]|2[0-9]|3[01])\\.|192\\.168\\.)/ ||
              (\$2 == \"tailscale0\" && addr[1] ~ /^100\\.(6[4-9]|[7-9][0-9]|1[01][0-9]|12[0-7])\\./)) {
              print \"BINDING=\" addr[1];
              if (\$2 == \"tailscale0\") print \"VPN_BINDING=\" addr[1]
            }
        }" | sort -u
    fi
    printf "%s\n" "$listeners" |
      awk "{sub(/^.*:/, \"\", \$4); used[\$4]=1}
        END {for (port=5150; port<=5199; port++) if (!(port in used)) {
          print \"PORT=\" port; break
        }}"
  '
}

select_private_binding() {
  local probe="$1" candidate vpn
  local -a candidates
  mapfile -t candidates < <(sed -n 's/^BINDING=//p' <<<"$probe" | sort -u)
  for candidate in "${candidates[@]}"; do
    if [[ "$candidate" == "${SSH_LOCAL_ADDRESS:-}" ]]; then
      printf '%s\n' "$candidate"
      return 0
    fi
  done
  vpn="$(sed -n 's/^VPN_BINDING=//p' <<<"$probe" | sort -u)"
  if [[ -n "$vpn" && "$vpn" != *$'\n'* ]]; then
    for candidate in "${candidates[@]}"; do
      if [[ "$candidate" == "$vpn" ]]; then
        printf '%s\n' "$candidate"
        return 0
      fi
    done
  fi
  case "${#candidates[@]}" in
    0) die "No eligible private IP was found on the VPS. Attach a private network or VPN first. The dashboard will stay off the public IP." ;;
    1) printf '%s\n' "${candidates[0]}" ;;
    *) die "Several private IPs were found, but none matches this SSH connection or a single VPN address. Set an approved BINDING in --env-file." ;;
  esac
}
