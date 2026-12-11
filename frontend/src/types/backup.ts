export type OperatorRole = 'admin' | 'viewer';
export type RunStatus = 'running' | 'succeeded' | 'failed' | 'abandoned';
export type TriggerKind = 'manual' | 'scheduled';

export interface AuthMeDto {
  role: OperatorRole;
  can_trigger: boolean;
}

export interface BackupRunDto {
  id: number;
  source_label: string;
  trigger_kind: TriggerKind;
  period_date: string | null;
  status: RunStatus;
  cancellation_state?: 'available' | 'legacy' | 'requested' | 'finalizing' | 'canceled' | null;
  started_at: string;
  archive_ready_at?: string | null;
  finished_at: string | null;
  duration_ms: number | null;
  remote_path: string | null;
  size_bytes: number | null;
  sha256_hex: string | null;
  error_message: string | null;
  pruned_at: string | null;
}

export interface BackupCountsDto {
  total: number;
  succeeded: number;
  failed: number;
  running: number;
  abandoned: number;
}

export interface BackupOverviewDto {
  role: OperatorRole;
  can_trigger: boolean;
  can_manage_schedule: boolean;
  can_manage_config: boolean;
  config_source: 'database' | 'config_default';
  label: string;
  schedule_cron: string;
  schedule_timezone: string;
  schedule_description: string;
  schedule_source: 'database' | 'config_default';
  schedule_default_cron: string;
  schedule_updated_at: string | null;
  schedule_next_runs_utc: string[];
  schedule_next_runs_local: string[];
  keep_last: number;
  source_db_summary: string;
  ftp_host: string;
  ftp_port: number;
  ftp_remote_dir: string;
  allow_insecure_plaintext: boolean;
  active_run: BackupRunDto | null;
  latest_success: BackupRunDto | null;
  counts: BackupCountsDto;
  server_time_utc: string;
}

export interface ScheduleDto {
  cron_expr: string;
  timezone: string;
  description: string;
  source: 'database' | 'config_default';
  default_cron: string;
  updated_at: string | null;
  next_runs_utc: string[];
  next_runs_local: string[];
}

export interface SchedulePreviewDto {
  valid: boolean;
  cron_expr: string;
  timezone: string;
  description: string;
  next_runs_utc: string[];
  next_runs_local: string[];
}

export interface BackupConfigDto {
  label: string;
  source: 'database' | 'config_default';
  source_db_summary: string;
  ftp_host: string;
  ftp_port: number;
  ftp_username: string;
  password_configured: boolean;
  has_password_override: boolean;
  ftp_remote_dir: string;
  allow_insecure_plaintext: boolean;
  passive_nat_workaround: boolean;
  keep_last: number;
  dump_timeout_secs: number;
  connect_timeout_secs: number;
  upload_timeout_secs: number;
  max_attempts: number;
  retry_base_delay_secs: number;
  retry_max_delay_secs: number;
  updated_at: string | null;
}

export interface UpdateBackupConfigRequest {
  ftp_host: string;
  ftp_port: number;
  ftp_username: string;
  ftp_password: string | null;
  ftp_remote_dir: string;
  allow_insecure_plaintext: boolean;
  passive_nat_workaround: boolean;
  keep_last: number;
  dump_timeout_secs: number;
  connect_timeout_secs: number;
  upload_timeout_secs: number;
  max_attempts: number;
  retry_base_delay_secs: number;
  retry_max_delay_secs: number;
}

export interface FtpTestResultDto {
  ok: boolean;
  message: string;
}

export interface PrimaryInstanceDto {
  label: string;
  host: string;
  port: number;
  source_db_summary: string;
}

export interface BackupInstanceDto {
  id: number;
  label: string;
  host: string;
  port: number;
  username: string;
  password_configured: boolean;
  enabled: boolean;
  discovery_source: string;
  updated_at: string;
}

export interface InstancesListDto {
  primary: PrimaryInstanceDto;
  instances: BackupInstanceDto[];
  can_manage: boolean;
}

export interface DiscoveredInstanceDto {
  host: string;
  port: number;
  status: string;
  discovery_source: string;
  suggested_label: string;
  is_primary: boolean;
  already_registered: boolean;
}

export interface UpsertInstanceRequest {
  label: string;
  host: string;
  port: number;
  username: string;
  password: string | null;
  enabled: boolean;
  discovery_source: string;
}

export interface TestInstanceRequest {
  host: string;
  port: number;
  username: string;
  password: string | null;
}

export interface DeleteInstanceDto {
  deleted: boolean;
}

export interface BackupRunListDto {
  items: BackupRunDto[];
  total: number;
  limit: number;
  offset: number;
}

export interface TriggerBackupResponseDto {
  outcome: 'succeeded' | 'skipped_already_done' | 'skipped_run_active' | 'canceled';
  run_id: number | null;
  remote_path: string | null;
  size_bytes: number | null;
  period: string | null;
}

export interface BackupVerifyDto {
  run_id: number;
  valid: boolean;
  size_matches: boolean;
  sha256_matches: boolean;
  gzip_valid: boolean;
  sql_valid: boolean;
  downloaded_bytes: number;
  uncompressed_bytes: number;
  databases_found: string[];
  verified_at_utc: string;
  summary: string;
}

function isObject(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function parseRun(value: unknown): BackupRunDto {
  if (
    !isObject(value) ||
    !Number.isSafeInteger(value.id) ||
    typeof value.status !== 'string' ||
    !['running', 'succeeded', 'failed', 'abandoned'].includes(value.status) ||
    (value.cancellation_state != null &&
      (typeof value.cancellation_state !== 'string' ||
        !['available', 'legacy', 'requested', 'finalizing', 'canceled'].includes(value.cancellation_state))) ||
    (value.archive_ready_at != null &&
      (typeof value.archive_ready_at !== 'string' || !Number.isFinite(Date.parse(value.archive_ready_at))))
  ) {
    throw new Error('Malformed backup run item from API');
  }
  return value as unknown as BackupRunDto;
}

export function parseAuthMe(raw: unknown): AuthMeDto {
  if (
    !isObject(raw) ||
    (raw.role !== 'admin' && raw.role !== 'viewer') ||
    typeof raw.can_trigger !== 'boolean'
  ) {
    throw new Error('Unexpected auth response shape');
  }
  return raw as unknown as AuthMeDto;
}

export function parseOverview(raw: unknown): BackupOverviewDto {
  if (
    !isObject(raw) ||
    typeof raw.label !== 'string' ||
    typeof raw.schedule_cron !== 'string' ||
    !Array.isArray(raw.schedule_next_runs_utc) ||
    !isObject(raw.counts)
  ) {
    throw new Error('Unexpected overview response shape');
  }
  if (raw.active_run !== null) parseRun(raw.active_run);
  if (raw.latest_success !== null) parseRun(raw.latest_success);
  return raw as unknown as BackupOverviewDto;
}

export function parseSchedule(raw: unknown): ScheduleDto {
  if (
    !isObject(raw) ||
    typeof raw.cron_expr !== 'string' ||
    typeof raw.description !== 'string' ||
    !Array.isArray(raw.next_runs_utc)
  ) {
    throw new Error('Unexpected schedule response shape');
  }
  return raw as unknown as ScheduleDto;
}

export function parseSchedulePreview(raw: unknown): SchedulePreviewDto {
  if (
    !isObject(raw) ||
    typeof raw.valid !== 'boolean' ||
    typeof raw.cron_expr !== 'string' ||
    !Array.isArray(raw.next_runs_utc)
  ) {
    throw new Error('Unexpected schedule preview response shape');
  }
  return raw as unknown as SchedulePreviewDto;
}

export function parseBackupConfig(raw: unknown): BackupConfigDto {
  if (
    !isObject(raw) ||
    typeof raw.ftp_host !== 'string' ||
    typeof raw.ftp_port !== 'number' ||
    typeof raw.ftp_username !== 'string' ||
    typeof raw.keep_last !== 'number'
  ) {
    throw new Error('Unexpected backup config response shape');
  }
  return raw as unknown as BackupConfigDto;
}

export function parseFtpTestResult(raw: unknown): FtpTestResultDto {
  if (!isObject(raw) || typeof raw.ok !== 'boolean' || typeof raw.message !== 'string') {
    throw new Error('Unexpected FTP test response shape');
  }
  return raw as unknown as FtpTestResultDto;
}

export function parseInstancesList(raw: unknown): InstancesListDto {
  if (!isObject(raw) || !isObject(raw.primary) || !Array.isArray(raw.instances)) {
    throw new Error('Unexpected instances list response shape');
  }
  return raw as unknown as InstancesListDto;
}

export function parseDiscoveredInstances(raw: unknown): DiscoveredInstanceDto[] {
  if (!Array.isArray(raw)) {
    throw new Error('Unexpected discovered instances response shape');
  }
  return raw as unknown as DiscoveredInstanceDto[];
}

export function parseBackupInstance(raw: unknown): BackupInstanceDto {
  if (!isObject(raw) || typeof raw.id !== 'number' || typeof raw.label !== 'string') {
    throw new Error('Unexpected instance response shape');
  }
  return raw as unknown as BackupInstanceDto;
}

export function parseDeleteInstance(raw: unknown): DeleteInstanceDto {
  if (!isObject(raw) || typeof raw.deleted !== 'boolean') {
    throw new Error('Unexpected delete instance response shape');
  }
  return raw as unknown as DeleteInstanceDto;
}

export function parseRunList(raw: unknown): BackupRunListDto {
  if (!isObject(raw) || !Array.isArray(raw.items) || typeof raw.total !== 'number') {
    throw new Error('Unexpected run list response shape');
  }
  raw.items.forEach(parseRun);
  return raw as unknown as BackupRunListDto;
}

export function parseTriggerResponse(raw: unknown): TriggerBackupResponseDto {
  if (!isObject(raw) || typeof raw.outcome !== 'string') {
    throw new Error('Unexpected trigger response shape');
  }
  return raw as unknown as TriggerBackupResponseDto;
}

export function parseBackupVerify(raw: unknown): BackupVerifyDto {
  if (
    !isObject(raw) ||
    typeof raw.run_id !== 'number' ||
    typeof raw.valid !== 'boolean' ||
    typeof raw.size_matches !== 'boolean' ||
    typeof raw.sha256_matches !== 'boolean' ||
    typeof raw.gzip_valid !== 'boolean' ||
    typeof raw.sql_valid !== 'boolean' ||
    typeof raw.downloaded_bytes !== 'number' ||
    typeof raw.uncompressed_bytes !== 'number' ||
    !Array.isArray(raw.databases_found) ||
    typeof raw.summary !== 'string'
  ) {
    throw new Error('Unexpected verify response shape');
  }
  return raw as unknown as BackupVerifyDto;
}
