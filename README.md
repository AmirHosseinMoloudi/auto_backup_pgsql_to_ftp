# auto_backup_pgsql_to_ftp

Automated daily PostgreSQL backup service built on [Loco.rs](https://loco.rs/) that dumps every database, schema, global role definition, and table in the PostgreSQL cluster with `pg_dumpall`, streams it through gzip (`.sql.gz`), and uploads it atomically to a plain non-SSL FTP server on a recurring UTC schedule. Archives omit PostgreSQL role password hashes.

> **Security Warning — Plaintext FTP Only**
> This system intentionally targets plain non-SSL FTP without TLS. FTP credentials and unencrypted database dumps travel in cleartext over the network. Deploy only over an isolated private network or VPN, use dedicated least-privilege accounts, and explicitly opt in with `FTP_ALLOW_INSECURE_PLAINTEXT=true` (production defaults to `false` and fails closed).

---

## Architecture

1. **Loco `Task`s (`src/modules/backups/`)**:
   - `backup_postgres [trigger:manual|scheduled|tick]`: Claims an exclusive run slot in the PostgreSQL `backup_runs` ledger, dumps every database and global role in the cluster via `pg_dumpall` (passing credentials via `PGPASSWORD`, never CLI args) compressed on the fly to `<name>.sql.gz`, computes SHA-256 and byte length, uploads to `<remote_dir>/<label>/<name>.sql.gz.partial` in binary mode (`TYPE I`), verifies remote `SIZE`, atomically renames (`RNFR`/`RNTO`) to `<name>.sql.gz`, marks the run `succeeded`, and prunes older runs beyond `keep_last`.
   - `backup_status [limit:10] [max_age_hours:26]`: Displays recent backup runs and optionally exits non-zero when no `succeeded` run for the configured label finished within `max_age_hours`.
2. **Loco Embedded Scheduler (`config/<env>.yaml`)**:
   - Uses `scheduler:` blocks embedded directly in `config/{development,test,production}.yaml` so `cargo loco scheduler` and `cargo loco start --all` load jobs automatically.
   - Each firing spawns `auto_backup_pgsql_to_ftp-cli task backup_postgres trigger:scheduled` with `LOCO_ENV` propagated.
3. **Durable Ledger (`backup_runs`)**:
   - Enforces at most one `running` row per `source_label` (`backup_runs_one_running_per_label`) and at most one `running` or `succeeded` `scheduled` row per `(source_label, period_date)` (`backup_runs_one_live_per_period`).
   - Recovers stale `running` rows whose lease (`dump_timeout + max_attempts*(connect_timeout+upload_timeout) + (max_attempts-1)*retry_max_delay + 600s`) expired by marking them `abandoned`.

---

## Automated First-Time Install & Launch (Linux & Windows)

Root-level install and launch scripts automate `.env` bootstrap (idempotent, preserves existing `.env`), prerequisite checks, migrations, `doctor` checks, and launching either the containerized or native scheduler:

- **Linux (`bash`)**:
  ```sh
  # Docker mode (default): builds image, starts postgres+ftp, migrates, verifies doctor/scheduler/task
  ./install.sh --mode docker --launch

  # Native mode: verifies rustc >= 1.94 & pg_dumpall, builds release binary, migrates & checks
  ./install.sh --mode native
  ./install.sh --mode native --install-service        # optional systemd user unit (add --system as root)
  ./install.sh --mode native --uninstall-service      # remove systemd unit

  # Operations via launch.sh (docker or native)
  ./launch.sh --mode docker --action all              # start scheduler + Vue dashboard GUI
  ./launch.sh --mode docker --action web              # start Vue dashboard GUI only
  ./launch.sh --mode docker --action scheduler        # start/verify scheduler (--foreground for logs)
  ./launch.sh --mode docker --action backup-now       # run manual backup
  ./launch.sh --mode docker --action backup-scheduled # run scheduled-mode backup
  ./launch.sh --mode docker --action status --limit 10 --max-age-hours 26
  ./launch.sh --mode docker --action doctor
  ./launch.sh --mode docker --action stop             # add --purge-volumes to also remove pgdata
  ```
- **Windows (`PowerShell 5.1+` or `.cmd` double-click/Command Prompt shims)**:
  ```powershell
  # Docker mode (default) via PowerShell or Command Prompt (install.cmd / launch.cmd)
  .\install.cmd -Mode docker -Launch

  # Native mode (auto-probes C:\Program Files\PostgreSQL\*\bin\pg_dumpall.exe; pass -InstallDeps for winget)
  .\install.cmd -Mode native
  .\install.cmd -Mode native -InstallService          # registers Scheduled Task AutoBackupPgsqlToFtp
  .\install.cmd -Mode native -UninstallService

  # Operations via launch.cmd / launch.ps1
  .\launch.cmd -Mode docker -Action all
  .\launch.cmd -Mode docker -Action web
  .\launch.cmd -Mode docker -Action scheduler
  .\launch.cmd -Mode docker -Action backup-now
  .\launch.cmd -Mode docker -Action status -Limit 10 -MaxAgeHours 26
  .\launch.cmd -Mode docker -Action doctor
  .\launch.cmd -Mode docker -Action stop
  ```

---

## Automated Production VPS Deploy (Linux & Windows — Native `systemd`)

First-time and repeatable (`N`-th) deployments build the release locally (Vue 3 SPA + Rust binary), upload over SSH/SCP, and run **two isolated native Linux `systemd` services** (`auto-backup-pgsql-to-ftp-web.service` and `auto-backup-pgsql-to-ftp-scheduler.service`) under a dedicated unprivileged `auto-backup-pg` user — **no Docker on the VPS**, and **zero changes** to existing Nginx, PostgreSQL, or other backend/frontend services:

- **Linux (`./deploy.sh`)**:
  ```sh
  ./deploy.sh --host backup-vps --non-interactive --env-file "$HOME/backup-production.env"
  ./deploy.sh --non-interactive
  ./deploy.sh --dry-run
  ./deploy.sh --reconfigure-env --env-file "$HOME/backup-production.env"
  ./deploy.sh --status
  ./deploy.sh --rollback
  ```
- **Windows (`.\deploy.cmd` / `.\deploy.ps1`)**:
  ```powershell
  .\deploy.cmd                                       # interactive SSH + WSL2/cargo-zigbuild/build-container compile
  .\deploy.cmd -HostName 203.0.113.10 -User root
  .\deploy.cmd -HostName 203.0.113.10 -Status
  .\deploy.cmd -HostName 203.0.113.10 -Rollback
  ```

**First deploy inputs and build recovery**

- For interactive Linux setup, enter `root@203.0.113.10` at the host prompt, or pass `--host 203.0.113.10 --user root`. A bare IPv4 address defaults to `root` when OpenSSH resolves it to your workstation username. Use `user@host` or `--user` to select an account explicitly.
- For unattended Linux deploys, configure `backup-vps` in OpenSSH or supply `--host`, `--user`, `--port`, and `--key` as needed. Use a key, SSH agent, or password saved in an unlocked desktop keyring. Activation also needs root or passwordless sudo.
- For interactive Linux setup, run `./deploy.sh`. Missing FTP settings are prompted for once and saved per VPS in a mode-`0600` file before PostgreSQL discovery. Retry with the same SSH destination to reuse them. For unattended setup, supply `FTP_HOST`, `FTP_USERNAME`, `FTP_PASSWORD`, and explicit `FTP_ALLOW_INSECURE_PLAINTEXT=true` through a secret manager or a private `--env-file`. Set `FTP_REMOTE_DIR` to override `/backups`.
- On Linux, omit both PostgreSQL URIs during interactive setup to use the VPS's single discoverable local PostgreSQL cluster. The script verifies the PostgreSQL login and saves it in a mode-`0600` profile for that VPS and database port before creating or reusing the metadata database. It reuses the saved login if creation fails and you retry. It picks the first free HTTP port from `5150` to `5199`. Unattended first setup and explicit reconfiguration require both PostgreSQL URIs. The script generates an admin token when the variable is omitted.
- Both deploy scripts default the dashboard to `127.0.0.1` for SSH tunnel access, including on a VPS that only has a public IP. To choose another address, set `BINDING` in the Linux environment file or pass `-Binding` on Windows. Linux also supports `BINDING=auto` for private-address discovery.
- Linux saves the default VPS connection as soon as the SSH and VPS environment checks succeed, even if later setup fails. With `sshpass` and `secret-tool` installed, a successful password login is also saved in the desktop keyring for that SSH host, port, and username. Subsequent runs reuse it after checking the SSH host key. A dry run can use an existing password and leaves the keyring unchanged. The connection profile and production settings under `${XDG_CONFIG_HOME:-$HOME/.config}/auto-backup-pgsql-to-ftp/` use mode `0600`. Sudo passwords are entered when needed.
- Repeat Linux deploys use the saved connection and the VPS environment. A failed first deployment can reuse its local settings. For a different VPS, pass its SSH alias or hostname explicitly. To replace the VPS environment, use both `--reconfigure-env` and `--env-file`. Dry runs probe build requirements without saving a deployment profile or uploading a release.
- Run the local build as your workstation user. The deploy script uses the committed frontend lockfile and shows npm errors. If an earlier deploy left a mode-`0600` directory under the generated `frontend/node_modules`, move `node_modules` to an unused sibling name (for example, `mv frontend/node_modules frontend/node_modules.failed`) before retrying. `npm ci` recreates it.
- For a custom PostgreSQL setup, set `DATABASE_URL` to the metadata database and `BACKUP_SOURCE_DATABASE_URL` to the source cluster, with a role that can dump all intended databases and cluster objects. Use addresses reachable from the VPS and percent-encode reserved characters in handwritten URIs. Install `pg_dumpall` on the VPS at a major version at least as new as the source server.
- Use a writable, private FTP directory outside the web root, such as `/backups/kavacrm/postgresql_database` if your FTP account can write there. The interactive prompt accepts a leading slash optionally and saves the absolute form. Activation rejects directories inside `public_html`. Use plain FTP only over a private network or VPN.
- Linux builds select musl automatically when the workstation glibc is newer than the VPS glibc. Install a local musl toolchain or use `cargo-zigbuild` with Zig if that build needs a linker.
- The production CLI (`cargo loco --environment production doctor`) accepts `127.0.0.1` for native SSH-tunnel deployments. It runs Loco's production checks and treats only the loopback reachability finding as expected for this configuration. After activation, run the printed SSH tunnel command, leave it running, and open the printed dashboard URL. If the VPS port is already in use locally, the deployer suggests a different workstation port.

**VPS Isolation & Safety Controls:**
- Installs exclusively into `/opt/auto-backup-pgsql-to-ftp/{releases,current,work}` and `/etc/auto-backup-pgsql-to-ftp/env` (`0640 root:auto-backup-pg`).
- Checks the selected `PORT` with `ss` from iproute2. An upgrade reuses the port when every listener belongs to the running dashboard service. Activation stops if any listener belongs to another process or its owner cannot be verified.
- Preflight checks metadata ownership, migration history, and backup configuration before starting the candidate. A first activation may initialize only the empty `auto_backup_pgsql_to_ftp_production` database owned by the connecting role. Existing metadata is checked read-only. Pending migrations on an existing database or changes to its connection require a separate reviewed database operation with verified recovery.
- To upgrade an existing VPS for backup activity, run `./deploy.sh --migrate-backup-activity` (PowerShell: `-MigrateBackupActivity`). The opt-in applies only the nullable `archive_ready_at` migration. It requires the installed environment, the dedicated metadata database and its owner, and compatible PostgreSQL client tools. It saves a mode-`0600` custom-format recovery dump in `BACKUP_WORK_DIR` on the VPS and verifies that `pg_restore` can read it before changing the schema. Keep that dump as needed for recovery. Earlier runs retain their recorded start and finish times. Code rollback retains the additive column.
- Runs the full `doctor` and `scheduler --list` after metadata preparation and before activating the candidate. If the services fail to start or pass health checks, activation stops them and restores the previous release and environment when available. It retains the metadata schema and requires explicit review for later migrations.

---

## Quick Start

```sh
# Optional: copy synthetic local defaults
cp .env.example .env

# 1. Start local Postgres 18 + FTP containers and apply migrations
make setup

# 2. Run unit and real-Postgres/FTP integration tests
make test

# 3. Run full quality gates (fmt, clippy pedantic/nursery, tests)
make check

# 4. Run a manual backup and inspect status
make backup-now
make status

# 5. Or run the full containerized stack (postgres + ftp + migrate + scheduler)
make up
```

---

## Configuration & Environment Variables

Settings are loaded strictly via `config/<env>.yaml` (`LOCO_ENV=development|test|production`) with `<%= get_env(...) %>` interpolation. Production fails fast at boot if required values (`DATABASE_URL`, `BACKUP_SOURCE_DATABASE_URL`, `FTP_HOST`, `FTP_USERNAME`, `FTP_PASSWORD`) are missing, and defaults `FTP_ALLOW_INSECURE_PLAINTEXT` to `false` and `DB_AUTO_MIGRATE` to `false`.

| Variable | Description | Dev / Test Default | Prod Default |
|---|---|---|---|
| `LOCO_ENV` | Active Loco config environment | `development` | Set `production` |
| `LOG_LEVEL` | Tracing filter level | `debug` | `info` |
| `DATABASE_URL` | Metadata ledger PostgreSQL URI | `postgres://loco:loco@localhost:55433/auto_backup_pgsql_to_ftp_development` (`_test` in test) | **Required** |
| `DB_AUTO_MIGRATE` | Run migrations on boot | `true` | `false` |
| `DB_MAX_CONNECTIONS` | SQLx/SeaORM pool max connections | `5` | `2` |
| `BACKUP_SOURCE_DATABASE_URL` | Source PostgreSQL cluster URI (all databases & globals; no database name needed) | `postgres://loco:loco@localhost:55433` | **Required** |
| `BACKUP_LABEL` | Backup identifier (`^[a-z0-9_-]{1,64}$`) | `main` | `main` |
| `BACKUP_SCHEDULE` | 6-field UTC cron (`sec min hour dom mon dow`) or English expression | `0 0 2 * * *` | `0 0 2 * * *` |
| `PG_DUMPALL_PATH` | Path to `pg_dumpall` binary | `pg_dumpall` | `pg_dumpall` |
| `BACKUP_WORK_DIR` | Directory for temporary dump files | `/tmp` | `/tmp` |
| `BACKUP_DUMP_TIMEOUT_SECS` | `pg_dumpall` timeout in seconds (`1..=86400`) | `7200` (`120` in test) | `7200` |
| `BACKUP_KEEP_LAST` | Succeeded backups retained per label (`1..=365`) | `14` | `14` |
| `FTP_HOST` | Plain FTP server hostname/IP | `127.0.0.1` | **Required** |
| `FTP_PORT` | Plain FTP control port | `2121` | `21` |
| `FTP_USERNAME` | FTP username | `backup` | **Required** |
| `FTP_PASSWORD` | FTP password | `backup` | **Required** |
| `FTP_REMOTE_DIR` | Absolute FTP base directory (must start with `/`, no `..`) | `/backups` | `/backups` |
| `FTP_ALLOW_INSECURE_PLAINTEXT` | Explicit opt-in for cleartext FTP (`true` required) | `true` | `false` |
| `FTP_PASSIVE_NAT_WORKAROUND` | Ignore unroutable passive IP returned by server | `true` | `true` |
| `FTP_UPLOAD_TIMEOUT_SECS` | Per-attempt FTP upload timeout in seconds | `3600` (`60` in test) | `3600` |
| `PORT` | Loco HTTP / Vue dashboard listen port | `5150` | `5150` |
| `DASHBOARD_ADMIN_TOKEN` | Admin bearer token (`>= 16` chars, read + trigger) | `dev-admin-token-change-me` | **Required** |
| `DASHBOARD_VIEWER_TOKEN` | Optional read-only viewer bearer token (`>= 16` chars if set) | `dev-viewer-token-change-me` | `""` (disabled) |
| `COMPOSE_SUBNET` | Docker Compose bridge subnet override | `172.30.0.0/24` | `172.30.0.0/24` |

> **Note on `FTP_REMOTE_DIR` with `delfer/alpine-ftp-server`:** The bundled `delfer/alpine-ftp-server` container logs `backup` into `/home/backup` without `chroot_local_user=YES`. Writing to `/backups` fails with `550 Create directory operation failed`, so dev, test, CI, and Compose default `FTP_REMOTE_DIR` to `/backups`. Against a chrooted production FTP server whose root is writable, `/backups` works normally.

---

## Schedule Semantics & Operations

- **Hard cancel:** An admin can stop a running backup from its history row. Once the worker stops, the canceled row stays in history and the source is available for a new manual backup. An older running row requires confirmation that its worker has already stopped. If a live worker is committing the verified archive, wait for that final step. Upcoming scheduled runs leave the manual backup control available.
- **UTC Cron Syntax:** Loco's scheduler evaluates cron expressions in **UTC** with a leading **seconds** field (`sec min hour day-of-month month day-of-week`). `0 0 2 * * *` runs daily at `02:00:00 UTC`. English expressions (e.g., `every day at 2:00 am`) are also supported.
- **Single Scheduler Instance:** Run **exactly one** `scheduler` process per deployment. Scaling multiple scheduler replicas triggers duplicate concurrent invocations (blocked by `backup_runs_one_running_per_label` / `backup_runs_one_live_per_period`, but wasteful).
- **Daily Idempotency & Failures:** Scheduled runs deduplicate by `(source_label, UTC period_date)` only for `running` and `succeeded` states. If a scheduled run transitions to `failed` or `abandoned`, re-running `backup_postgres trigger:scheduled` on the same UTC day is permitted.
- **No Missed-Run Catch-up:** If the scheduler is offline across the scheduled minute, it does not backfill missed days automatically. Trigger a catch-up run manually with:
  ```sh
  LOCO_ENV=production ./auto_backup_pgsql_to_ftp-cli task backup_postgres trigger:scheduled
  ```
- **Monitoring & Alerting:** Run `backup_status` from your monitoring probe or cron check:
  ```sh
  LOCO_ENV=production ./auto_backup_pgsql_to_ftp-cli task backup_status max_age_hours:26
  ```
  Exits `0` only if a `succeeded` backup for `BACKUP_LABEL` finished within 26 hours; exits non-zero otherwise.
- **Retention:** After each `succeeded` backup, up to 100 oldest unpruned `succeeded` runs beyond `BACKUP_KEEP_LAST` are deleted from FTP (best effort; `550` already-absent counts as pruned and sets `pruned_at`). Retention failures warn in logs and never fail the completed backup.
- **`pg_dumpall` Version Coupling:** `pg_dumpall` requires major version `>=` the source PostgreSQL server's major version. The `Dockerfile` runtime stage uses `postgres:${PG_MAJOR}-trixie` (`ARG PG_MAJOR=18`). Override at build time with `--build-arg PG_MAJOR=18` (or newer) to match your source database.

---

## Restore Runbook

1. Find the target artifact's `remote_path` and `sha256_hex`:
   ```sh
   LOCO_ENV=production ./auto_backup_pgsql_to_ftp-cli task backup_status limit:10
   ```
2. Download the `.sql.gz` file in **binary** mode from FTP (never ASCII mode), then verify its SHA-256 digest:
   ```sh
   sha256sum main_20261211T020000Z_run1.sql.gz
   ```
3. Inspect the databases included in the cluster dump:
   ```sh
   gzip -dc main_20261211T020000Z_run1.sql.gz | grep -E '^CREATE DATABASE'
   ```
4. Restore the databases, role definitions, and data into a fresh, isolated target PostgreSQL instance. Set `RESTORE_TARGET_URL` to that instance's connection URI and verify the target before running the SQL. The archive contains `DROP` statements.
   ```sh
   gzip -dc main_20261211T020000Z_run1.sql.gz | psql --dbname="$RESTORE_TARGET_URL" -v ON_ERROR_STOP=1
   ```
5. Set passwords for the restored login roles that use password authentication through your normal credential-management process before exposing the restored service to clients.

---

## Vue.js Dashboard Panel GUI & API

Loco serves the compiled Vue 3 + TypeScript SPA directly from `frontend/dist` at `http://localhost:5150` via its built-in `spa` middleware (`server.middlewares.spa` + `secure_headers` CSP + `compression`).

- **Start Web GUI + Scheduler locally:**
  ```sh
  ./install.sh --mode native --env development --launch
  # or launch GUI alone: ./launch.sh --mode native --env development --action web
  ```
- **API Endpoints (`/api/v1/*`)**:
  - `GET /api/v1/health` — Public liveness probe.
  - `GET /api/v1/auth/me` — Returns verified role (`admin` | `viewer`) and `can_trigger` capability.
  - `GET /api/v1/backups/overview` — Redacted target summary, schedule, active run, latest success, and counts (`401` if unauthenticated).
  - `GET /api/v1/backups/runs?limit=20&offset=0&status=&trigger=` — Filtered, paginated run history (`400` on invalid bounds/filters).
  - `GET /api/v1/backups/runs/{id}` — Run activity and details for the configured primary source. The Inspect dialog polls while the run is active.
  - `POST /api/v1/backups/runs/{id}/cancel` — Admin-only cancellation. For a legacy run, send `{"confirm_worker_stopped":true}` after verifying that its worker has stopped.
  - `POST /api/v1/backups/trigger` — Runs a `manual` or `scheduled` backup (`Admin` token required; `403` for `Viewer`).
- **Playwright E2E Suite (`frontend/e2e/`)**:
  ```sh
  make e2e
  ```

---
