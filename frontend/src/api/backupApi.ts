import {
  AuthMeDto,
  BackupConfigDto,
  BackupInstanceDto,
  BackupOverviewDto,
  BackupRunDto,
  BackupRunListDto,
  BackupVerifyDto,
  DeleteInstanceDto,
  DiscoveredInstanceDto,
  FtpTestResultDto,
  InstancesListDto,
  ScheduleDto,
  SchedulePreviewDto,
  TestInstanceRequest,
  TriggerBackupResponseDto,
  TriggerKind,
  UpdateBackupConfigRequest,
  UpsertInstanceRequest,
  parseAuthMe,
  parseBackupConfig,
  parseBackupInstance,
  parseBackupVerify,
  parseDeleteInstance,
  parseDiscoveredInstances,
  parseFtpTestResult,
  parseInstancesList,
  parseOverview,
  parseRun,
  parseRunList,
  parseSchedule,
  parseSchedulePreview,
  parseTriggerResponse,
} from '../types/backup';

export class ApiError extends Error {
  readonly status: number;

  constructor(status: number, message: string) {
    super(message);
    this.name = 'ApiError';
    this.status = status;
  }
}

async function requestJson(
  path: string,
  token: string,
  init: RequestInit = {},
): Promise<unknown> {
  const headers = new Headers(init.headers);
  headers.set('Authorization', `Bearer ${token}`);
  if (init.body && !headers.has('Content-Type')) {
    headers.set('Content-Type', 'application/json');
  }

  let res: Response;
  try {
    res = await fetch(path, { ...init, headers });
  } catch (err) {
    const msg = err instanceof Error ? err.message : 'Network error';
    throw new ApiError(0, `Network failure: ${msg}`);
  }

  const text = await res.text();
  let parsed: unknown = null;
  if (text.length > 0) {
    try {
      parsed = JSON.parse(text);
    } catch {
      parsed = null;
    }
  }

  if (!res.ok) {
    const errMsg =
      typeof parsed === 'object' &&
      parsed !== null &&
      'error' in parsed &&
      typeof (parsed as { error: unknown }).error === 'string'
        ? (parsed as { error: string }).error
        : `HTTP ${res.status} ${res.statusText}`;
    throw new ApiError(res.status, errMsg);
  }
  return parsed;
}

export async function fetchAuthMe(token: string): Promise<AuthMeDto> {
  return parseAuthMe(await requestJson('/api/v1/auth/me', token));
}

export async function fetchOverview(token: string): Promise<BackupOverviewDto> {
  return parseOverview(await requestJson('/api/v1/backups/overview', token));
}

export interface RunsQuery {
  limit: number;
  offset: number;
  status?: string;
  trigger?: string;
}

export async function fetchRuns(token: string, query: RunsQuery): Promise<BackupRunListDto> {
  const params = new URLSearchParams();
  params.set('limit', String(query.limit));
  params.set('offset', String(query.offset));
  if (query.status) params.set('status', query.status);
  if (query.trigger) params.set('trigger', query.trigger);
  return parseRunList(await requestJson(`/api/v1/backups/runs?${params.toString()}`, token));
}

export async function fetchRun(token: string, id: number, signal: AbortSignal): Promise<BackupRunDto> {
  return parseRun(await requestJson(`/api/v1/backups/runs/${id}`, token, { signal }));
}

export async function cancelBackupRun(
  token: string,
  id: number,
  confirmWorkerStopped: boolean,
): Promise<BackupRunDto> {
  return parseRun(await requestJson(`/api/v1/backups/runs/${id}/cancel`, token, {
    method: 'POST',
    body: JSON.stringify({ confirm_worker_stopped: confirmWorkerStopped }),
    signal: AbortSignal.timeout(10_000),
  }));
}

export async function triggerBackup(
  token: string,
  trigger: TriggerKind,
): Promise<TriggerBackupResponseDto> {
  return parseTriggerResponse(
    await requestJson('/api/v1/backups/trigger', token, {
      method: 'POST',
      body: JSON.stringify({ trigger }),
    }),
  );
}

export async function previewSchedule(
  token: string,
  cronExpr: string,
  timezone: string,
): Promise<SchedulePreviewDto> {
  return parseSchedulePreview(
    await requestJson('/api/v1/backups/schedule/preview', token, {
      method: 'POST',
      body: JSON.stringify({ cron_expr: cronExpr, timezone }),
    }),
  );
}

export async function updateSchedule(
  token: string,
  cronExpr: string,
  timezone: string,
): Promise<ScheduleDto> {
  return parseSchedule(
    await requestJson('/api/v1/backups/schedule', token, {
      method: 'PUT',
      body: JSON.stringify({ cron_expr: cronExpr, timezone }),
    }),
  );
}

export async function resetSchedule(token: string): Promise<ScheduleDto> {
  return parseSchedule(
    await requestJson('/api/v1/backups/schedule', token, {
      method: 'DELETE',
    }),
  );
}

export async function fetchBackupConfig(token: string): Promise<BackupConfigDto> {
  return parseBackupConfig(await requestJson('/api/v1/backups/config', token));
}

export async function updateBackupConfig(
  token: string,
  body: UpdateBackupConfigRequest,
): Promise<BackupConfigDto> {
  return parseBackupConfig(
    await requestJson('/api/v1/backups/config', token, {
      method: 'PUT',
      body: JSON.stringify(body),
    }),
  );
}

export async function resetBackupConfig(token: string): Promise<BackupConfigDto> {
  return parseBackupConfig(
    await requestJson('/api/v1/backups/config', token, {
      method: 'DELETE',
    }),
  );
}

export async function testFtpConnection(
  token: string,
  body: UpdateBackupConfigRequest,
): Promise<FtpTestResultDto> {
  return parseFtpTestResult(
    await requestJson('/api/v1/backups/config/test-ftp', token, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  );
}

export async function fetchInstances(token: string): Promise<InstancesListDto> {
  return parseInstancesList(await requestJson('/api/v1/backups/instances', token));
}

export async function discoverInstances(token: string): Promise<DiscoveredInstanceDto[]> {
  return parseDiscoveredInstances(
    await requestJson('/api/v1/backups/instances/discover', token, {
      method: 'POST',
    }),
  );
}

export async function upsertInstance(
  token: string,
  body: UpsertInstanceRequest,
): Promise<BackupInstanceDto> {
  return parseBackupInstance(
    await requestJson('/api/v1/backups/instances', token, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  );
}

export async function deleteInstance(token: string, id: number): Promise<DeleteInstanceDto> {
  return parseDeleteInstance(
    await requestJson(`/api/v1/backups/instances/${id}`, token, {
      method: 'DELETE',
    }),
  );
}

export async function testInstance(
  token: string,
  body: TestInstanceRequest,
): Promise<FtpTestResultDto> {
  return parseFtpTestResult(
    await requestJson('/api/v1/backups/instances/test', token, {
      method: 'POST',
      body: JSON.stringify(body),
    }),
  );
}

export async function verifyBackupRun(token: string, runId: number): Promise<BackupVerifyDto> {
  return parseBackupVerify(
    await requestJson(`/api/v1/backups/runs/${runId}/verify`, token, {
      method: 'POST',
    }),
  );
}

export async function downloadBackupRun(
  token: string,
  runId: number,
  fallbackFilename: string,
): Promise<{ filename: string; bytes: number }> {
  let res: Response;
  try {
    res = await fetch(`/api/v1/backups/runs/${runId}/download`, {
      method: 'GET',
      headers: {
        Authorization: `Bearer ${token}`,
      },
    });
  } catch (err) {
    const msg = err instanceof Error ? err.message : 'Network error';
    throw new ApiError(0, `Network failure: ${msg}`);
  }

  if (!res.ok) {
    const text = await res.text();
    let errMsg = `HTTP ${res.status} ${res.statusText}`;
    try {
      const parsed: unknown = JSON.parse(text);
      if (
        typeof parsed === 'object' &&
        parsed !== null &&
        'error' in parsed &&
        typeof (parsed as { error: unknown }).error === 'string'
      ) {
        errMsg = (parsed as { error: string }).error;
      }
    } catch {
      // Keep HTTP status message if response body is not JSON
    }
    throw new ApiError(res.status, errMsg);
  }

  const disposition = res.headers.get('content-disposition') ?? '';
  const match = /filename="([^"]+)"/.exec(disposition);
  const filename = match?.[1] ?? fallbackFilename;

  const blob = await res.blob();
  const objectUrl = URL.createObjectURL(blob);
  const link = document.createElement('a');
  link.href = objectUrl;
  link.download = filename;
  link.style.display = 'none';
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  window.setTimeout(() => URL.revokeObjectURL(objectUrl), 5000);

  return { filename, bytes: blob.size };
}
