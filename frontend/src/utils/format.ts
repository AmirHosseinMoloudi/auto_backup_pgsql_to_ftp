import { BackupRunDto } from '../types/backup';

export function formatBytes(bytes: number | null): string {
  if (bytes === null || bytes < 0) return '—';
  if (bytes < 1024) return `${bytes} B`;
  const units = ['KiB', 'MiB', 'GiB', 'TiB'];
  let val = bytes / 1024;
  let idx = 0;
  while (val >= 1024 && idx < units.length - 1) {
    val /= 1024;
    idx += 1;
  }
  return `${val.toFixed(1)} ${units[idx]}`;
}

export function formatDuration(ms: number | null): string {
  if (ms === null || ms < 0) return '—';
  if (ms < 1000) return `${ms} ms`;
  const secs = ms / 1000;
  if (secs < 60) return `${secs.toFixed(1)} s`;
  const mins = Math.floor(secs / 60);
  const rem = Math.round(secs % 60);
  return `${mins}m ${rem}s`;
}

export function formatUtcTimestamp(iso: string | null): string {
  if (!iso) return '—';
  const date = new Date(iso);
  if (Number.isNaN(date.getTime())) return iso;
  return date.toISOString().replace('T', ' ').replace(/\.\d+Z$/, ' UTC');
}

export function shortHash(sha256: string | null): string {
  if (!sha256) return '—';
  return sha256.length > 16 ? `${sha256.slice(0, 12)}…${sha256.slice(-4)}` : sha256;
}

export function buildRestoreCommands(run: BackupRunDto, ftpHost: string, ftpPort: number): string {
  const remotePath = run.remote_path ?? '<remote_path>';
  const filename = remotePath.split('/').pop() ?? 'backup.sql.gz';
  const sha = run.sha256_hex ?? '<sha256_hex>';
  return [
    `# 1. Download full-cluster .sql.gz archive in binary mode from ftp://${ftpHost}:${ftpPort}`,
    `curl --ftp-pasv -u "$FTP_USERNAME:$FTP_PASSWORD" "ftp://${ftpHost}:${ftpPort}${remotePath}" -o "${filename}"`,
    '',
    '# 2. Verify SHA-256 checksum',
    `echo "${sha}  ${filename}" | sha256sum -c -`,
    '',
    '# 3. Inspect databases included in the cluster archive',
    `gzip -dc "${filename}" | grep -E '^CREATE DATABASE'`,
    '',
    '# 4. Restore entire cluster (all databases, schemas, roles, and data) to target Postgres server',
    `gzip -dc "${filename}" | psql --dbname="postgres://postgres@localhost:5432/postgres" -v ON_ERROR_STOP=1`,
  ].join('\n');
}
