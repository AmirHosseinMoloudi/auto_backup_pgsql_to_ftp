use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    process::Stdio,
    sync::Arc,
    time::Duration,
};

use tokio::{process::Command, sync::Semaphore};
use url::Url;

use super::{backup_errors::BackupError, pg_dump_client::NO_ROLE_PASSWORDS};

#[cfg(test)]
#[path = "pg_discovery_tests.rs"]
mod tests;

const STANDARD_LOCAL_PORTS: [u16; 6] = [5432, 5433, 5434, 5435, 55432, 55433];
const SOCKET_DIRS: [&str; 3] = ["/run/postgresql", "/var/run/postgresql", "/tmp"];
const MAX_CANDIDATE_PORTS: usize = 64;
const PROBE_CONCURRENCY: usize = 8;

/// Live PostgreSQL instance discovered on the local host or primary configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiscoveredInstance {
    pub host: String,
    pub port: u16,
    pub status: String,
    pub discovery_source: String,
    pub suggested_label: String,
    pub is_primary: bool,
    pub already_registered: bool,
}

/// Extracts a PostgreSQL port from a Unix domain socket filename (`.s.PGSQL.<port>`).
#[must_use]
pub fn parse_socket_port(file_name: &str) -> Option<u16> {
    if Path::new(file_name)
        .extension()
        .is_some_and(|ext| ext.eq_ignore_ascii_case("lock"))
    {
        return None;
    }
    let suffix = file_name.strip_prefix(".s.PGSQL.")?;
    suffix.parse::<u16>().ok().filter(|p| *p > 0)
}

/// Parses Linux `/proc/net/tcp` (or `/proc/net/tcp6`) `LISTEN` (`st == 0A`) loopback/wildcard ports.
#[must_use]
pub fn parse_proc_net_tcp_loopback_ports(contents: &str) -> Vec<u16> {
    let mut ports = Vec::new();
    let mut seen = HashSet::new();
    for line in contents.lines().skip(1) {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() < 4 || cols[3] != "0A" {
            continue;
        }
        let Some((ip_hex, port_hex)) = cols[1].split_once(':') else {
            continue;
        };
        let is_local_or_wildcard = matches!(
            ip_hex,
            "0100007F"
                | "7F000001"
                | "00000000"
                | "00000000000000000000000001000000"
                | "00000000000000000000000000000000"
        );
        if !is_local_or_wildcard {
            continue;
        }
        if let Ok(port) = u16::from_str_radix(port_hex, 16) {
            if port > 0 && seen.insert(port) {
                ports.push(port);
                if ports.len() >= MAX_CANDIDATE_PORTS {
                    break;
                }
            }
        }
    }
    ports
}

/// Parses port numbers from `pg_lsclusters --no-header` output (col 2 is port).
#[must_use]
pub fn parse_pg_lsclusters_ports(stdout: &str) -> Vec<u16> {
    let mut ports = Vec::new();
    for line in stdout.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 3 {
            if let Ok(port) = cols[2].parse::<u16>() {
                if port > 0 {
                    ports.push(port);
                }
            }
        }
    }
    ports
}

/// Returns `(normalized_host, port)` extracted from a PostgreSQL connection URL.
#[must_use]
pub fn extract_host_port(raw_url: &str) -> Option<(String, u16)> {
    let parsed = Url::parse(raw_url).ok()?;
    let host = parsed.host_str()?.to_owned();
    let port = parsed.port().unwrap_or(5432);
    Some((host, port))
}

/// Returns `true` if `a` and `b` denote the same local/host endpoint.
#[must_use]
pub fn endpoints_match(host_a: &str, port_a: u16, host_b: &str, port_b: u16) -> bool {
    if port_a != port_b {
        return false;
    }
    normalize_host(host_a) == normalize_host(host_b)
}

fn normalize_host(host: &str) -> String {
    let lower = host.trim().to_ascii_lowercase();
    if matches!(lower.as_str(), "localhost" | "127.0.0.1" | "::1") {
        "127.0.0.1".to_owned()
    } else {
        lower
    }
}

fn sibling_binary(pg_dumpall_path: &str, tool: &str) -> String {
    let p = Path::new(pg_dumpall_path);
    if p.parent().is_some_and(|dir| !dir.as_os_str().is_empty()) {
        let exe_suffix = if cfg!(windows) { ".exe" } else { "" };
        p.with_file_name(format!("{tool}{exe_suffix}"))
            .display()
            .to_string()
    } else {
        tool.to_owned()
    }
}

/// Discovers all reachable local PostgreSQL instances across sockets, `pg_lsclusters`, `/proc/net/tcp`,
/// standard ports, and the primary configured endpoint, verifying each with `pg_isready`.
pub async fn discover_local_instances(
    pg_dumpall_path: &str,
    primary_url: &str,
    registered: &[(String, u16)],
) -> Vec<DiscoveredInstance> {
    let mut candidates: BTreeMap<(String, u16), String> = BTreeMap::new();
    let primary_ep = extract_host_port(primary_url);

    if let Some((ref host, port)) = primary_ep {
        let probe_host = if normalize_host(host) == "127.0.0.1" {
            "127.0.0.1".to_owned()
        } else {
            host.clone()
        };
        candidates.insert((probe_host, port), "primary_config".to_owned());
    }

    for dir in SOCKET_DIRS {
        if let Ok(entries) = std::fs::read_dir(dir) {
            for entry in entries.flatten() {
                if let Some(name) = entry.file_name().to_str() {
                    if let Some(port) = parse_socket_port(name) {
                        candidates
                            .entry(("127.0.0.1".to_owned(), port))
                            .or_insert_with(|| "unix_socket".to_owned());
                    }
                }
            }
        }
    }

    if let Ok(Ok(output)) = tokio::time::timeout(
        Duration::from_secs(2),
        Command::new("pg_lsclusters")
            .arg("--no-header")
            .stdin(Stdio::null())
            .stderr(Stdio::null())
            .output(),
    )
    .await
    {
        if output.status.success() {
            let stdout = String::from_utf8_lossy(&output.stdout);
            for port in parse_pg_lsclusters_ports(&stdout) {
                candidates
                    .entry(("127.0.0.1".to_owned(), port))
                    .or_insert_with(|| "pg_lsclusters".to_owned());
            }
        }
    }

    for port in STANDARD_LOCAL_PORTS {
        candidates
            .entry(("127.0.0.1".to_owned(), port))
            .or_insert_with(|| "standard_port".to_owned());
    }

    for proc_file in ["/proc/net/tcp", "/proc/net/tcp6"] {
        if let Ok(contents) = tokio::fs::read_to_string(proc_file).await {
            for port in parse_proc_net_tcp_loopback_ports(&contents) {
                if candidates.len() >= MAX_CANDIDATE_PORTS {
                    break;
                }
                candidates
                    .entry(("127.0.0.1".to_owned(), port))
                    .or_insert_with(|| "proc_listen".to_owned());
            }
        }
    }

    let pg_isready_bin = sibling_binary(pg_dumpall_path, "pg_isready");
    let sem = Arc::new(Semaphore::new(PROBE_CONCURRENCY));
    let mut handles = Vec::with_capacity(candidates.len());

    for ((host, port), source) in candidates {
        let permit = Arc::clone(&sem);
        let bin = pg_isready_bin.clone();
        handles.push(tokio::spawn(async move {
            let _guard = permit.acquire().await.ok()?;
            let ok = probe_pg_isready(&bin, &host, port).await;
            ok.then_some((host, port, source))
        }));
    }

    let mut discovered = Vec::new();
    for handle in handles {
        if let Ok(Some((host, port, source))) = handle.await {
            let is_primary = primary_ep
                .as_ref()
                .is_some_and(|(ph, pp)| endpoints_match(ph, *pp, &host, port));
            let already_registered = registered
                .iter()
                .any(|(rh, rp)| endpoints_match(rh, *rp, &host, port));
            discovered.push(DiscoveredInstance {
                host,
                port,
                status: "accepting connections".to_owned(),
                discovery_source: source,
                suggested_label: format!("pg_{port}"),
                is_primary,
                already_registered,
            });
        }
    }

    discovered.sort_by_key(|d| (!d.is_primary, d.port));
    discovered
}

async fn probe_pg_isready(pg_isready_bin: &str, host: &str, port: u16) -> bool {
    let port_str = port.to_string();
    let mut cmd = Command::new(pg_isready_bin);
    cmd.args(["-h", host, "-p", &port_str, "-t", "2"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);

    matches!(
        tokio::time::timeout(Duration::from_secs(3), cmd.status()).await,
        Ok(Ok(status)) if status.success()
    )
}

/// Verifies connectivity and dump credentials against a PostgreSQL cluster using `pg_dumpall --globals-only`.
///
/// # Errors
/// Returns [`BackupError::Config`] on invalid input or [`BackupError::Dump`] / [`BackupError::DumpTimeout`] on failure.
pub async fn test_instance_connection(
    pg_dumpall_path: &str,
    host: &str,
    port: u16,
    username: &str,
    password: &str,
) -> Result<String, BackupError> {
    let mut url = Url::parse("postgres://localhost")
        .map_err(|e| BackupError::Config(format!("internal URL build error: {e}")))?;
    url.set_host(Some(host.trim()))
        .map_err(|_| BackupError::Config("invalid host".to_owned()))?;
    url.set_port(Some(port))
        .map_err(|()| BackupError::Config("invalid port".to_owned()))?;
    url.set_username(username.trim())
        .map_err(|()| BackupError::Config("invalid username".to_owned()))?;

    let mut cmd = Command::new(pg_dumpall_path);
    cmd.args([
        "--globals-only",
        "--no-password",
        NO_ROLE_PASSWORDS,
        &format!("--dbname={url}"),
    ])
    .env("PGCONNECT_TIMEOUT", "5")
    .env("PGAPPNAME", "auto_backup_pgsql_to_ftp_test")
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::piped())
    .kill_on_drop(true);

    if !password.is_empty() {
        cmd.env("PGPASSWORD", password);
    }

    let output = tokio::time::timeout(Duration::from_secs(8), cmd.output())
        .await
        .map_err(|_| BackupError::DumpTimeout)?
        .map_err(|err| BackupError::Dump(format!("failed to start pg_dumpall: {err}")))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_owned();
        return Err(BackupError::Dump(format!(
            "pg_dumpall check failed ({}): {stderr}",
            output.status
        )));
    }

    Ok(format!(
        "Connected and verified cluster dump privileges at {host}:{port} as {username}"
    ))
}
