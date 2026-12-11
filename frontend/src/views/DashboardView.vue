<script setup lang="ts">
import { onMounted, onUnmounted, ref, watch } from 'vue';
import {
  ApiError,
  cancelBackupRun,
  downloadBackupRun,
  fetchOverview,
  fetchRun,
  fetchRuns,
  triggerBackup,
} from '../api/backupApi';
import OverviewCards from '../components/OverviewCards.vue';
import RunDetailDialog from '../components/RunDetailDialog.vue';
import RunsTable from '../components/RunsTable.vue';
import TriggerActions from '../components/TriggerActions.vue';
import { useSession } from '../composables/useSession';
import {
  BackupOverviewDto,
  BackupRunDto,
  TriggerBackupResponseDto,
  TriggerKind,
} from '../types/backup';

const PAGE_SIZE = 10;
const { token, canTrigger, handleUnauthorized } = useSession();

const overview = ref<BackupOverviewDto | null>(null);
const overviewError = ref('');
const runs = ref<BackupRunDto[]>([]);
const total = ref(0);
const offset = ref(0);
const statusFilter = ref('');
const triggerFilter = ref('');
const loading = ref(false);
const runsError = ref('');
const selectedRun = ref<BackupRunDto | null>(null);
const progressError = ref('');
const autoVerifySelectedRun = ref(false);
const downloadingRunId = ref<number | null>(null);
const startingBackup = ref(false);
const retryingRunId = ref<number | null>(null);
const cancelingRunId = ref<number | null>(null);
const tableActionFeedback = ref('');
const tableActionError = ref('');
const autoRefresh = ref(false);
let timerId: number | null = null;

async function loadAll(): Promise<void> {
  if (!token.value) return;
  loading.value = true;
  overviewError.value = '';
  runsError.value = '';

  try {
    const [ov, list] = await Promise.all([
      fetchOverview(token.value),
      fetchRuns(token.value, {
        limit: PAGE_SIZE,
        offset: offset.value,
        status: statusFilter.value || undefined,
        trigger: triggerFilter.value || undefined,
      }),
    ]);
    overview.value = ov;
    runs.value = list.items;
    total.value = list.total;
  } catch (err) {
    if (handleUnauthorized(err)) return;
    const msg = err instanceof ApiError || err instanceof Error ? err.message : 'Request failed';
    overviewError.value = msg;
    runsError.value = msg;
  } finally {
    loading.value = false;
  }
}

async function handleTrigger(kind: TriggerKind): Promise<TriggerBackupResponseDto> {
  if (startingBackup.value) throw new Error('A backup request is already in progress.');
  startingBackup.value = true;
  try {
    const res = await triggerBackup(token.value, kind);
    offset.value = 0;
    await loadAll();
    return res;
  } catch (err) {
    handleUnauthorized(err);
    await loadAll();
    throw err;
  } finally {
    startingBackup.value = false;
  }
}

async function runAgain(run: BackupRunDto): Promise<void> {
  if (!canTrigger.value || startingBackup.value) return;
  retryingRunId.value = run.id;
  tableActionFeedback.value = '';
  tableActionError.value = '';
  try {
    const result = await handleTrigger('manual');
    if (result.outcome === 'succeeded') {
      tableActionFeedback.value = `Backup #${result.run_id} succeeded. Run #${run.id} remains in history.`;
    } else if (result.outcome === 'canceled') {
      tableActionFeedback.value = 'The new backup was canceled.';
    } else {
      tableActionFeedback.value = 'No new backup was started.';
    }
  } catch (err) {
    tableActionError.value = err instanceof Error ? err.message : 'Failed to start a new backup.';
  } finally {
    retryingRunId.value = null;
  }
}

async function hardCancel(run: BackupRunDto): Promise<void> {
  if (!canTrigger.value || cancelingRunId.value !== null) return;
  const legacy = run.cancellation_state === 'legacy' || run.cancellation_state == null;
  const message = legacy
    ? `Clear run #${run.id} only after verifying that its older backup worker has stopped. Has the worker stopped?`
    : `Hard cancel backup run #${run.id}?`;
  if (run.cancellation_state !== 'requested' && !window.confirm(message)) return;

  cancelingRunId.value = run.id;
  tableActionFeedback.value = '';
  tableActionError.value = '';
  try {
    const updated = await cancelBackupRun(token.value, run.id, legacy);
    await loadAll();
    if (updated.status === 'running') {
      tableActionFeedback.value = `Cancellation requested for run #${run.id}.`;
      openInspectDialog(updated);
    } else {
      if (selectedRun.value?.id === run.id) selectedRun.value = updated;
      tableActionFeedback.value = `Run #${run.id} canceled. You can start a manual backup now.`;
    }
  } catch (err) {
    if (handleUnauthorized(err)) return;
    tableActionError.value = err instanceof Error ? err.message : 'Could not cancel this backup.';
  } finally {
    cancelingRunId.value = null;
  }
}

async function copyRunValue(value: string, label: string, runId: number): Promise<void> {
  tableActionFeedback.value = '';
  tableActionError.value = '';
  try {
    await navigator.clipboard.writeText(value);
    tableActionFeedback.value = `Copied ${label} for run #${runId}.`;
  } catch {
    tableActionError.value = `Could not copy ${label}. Open the run details to select the text.`;
  }
}

function updateStatus(val: string): void {
  statusFilter.value = val;
  offset.value = 0;
  void loadAll();
}

function updateTrigger(val: string): void {
  triggerFilter.value = val;
  offset.value = 0;
  void loadAll();
}

function changePage(nextOffset: number): void {
  offset.value = nextOffset;
  void loadAll();
}

function openInspectDialog(run: BackupRunDto): void {
  autoVerifySelectedRun.value = false;
  selectedRun.value = run;
}

function openVerifyDialog(run: BackupRunDto): void {
  autoVerifySelectedRun.value = true;
  selectedRun.value = run;
}

function closeDetailDialog(): void {
  autoVerifySelectedRun.value = false;
  selectedRun.value = null;
}

watch(() => selectedRun.value?.id, (id, _, onCleanup) => {
  progressError.value = '';
  if (id === undefined || selectedRun.value?.status !== 'running') return;

  const controller = new AbortController();
  let nextPoll: number | undefined;
  onCleanup(() => {
    controller.abort();
    window.clearTimeout(nextPoll);
  });

  async function refreshProgress(runId: number): Promise<void> {
    try {
      const signal = AbortSignal.any([controller.signal, AbortSignal.timeout(10_000)]);
      const run = await fetchRun(token.value, runId, signal);
      if (controller.signal.aborted) return;
      selectedRun.value = run;
      progressError.value = '';
      if (run.status !== 'running') {
        if (run.cancellation_state === 'canceled') {
          tableActionFeedback.value = `Run #${run.id} canceled. You can start a manual backup now.`;
        }
        void loadAll();
        return;
      }
    } catch (err) {
      if (controller.signal.aborted || handleUnauthorized(err)) return;
      progressError.value = 'Could not refresh backup activity. Showing the last known state.';
    }
    nextPoll = window.setTimeout(() => void refreshProgress(runId), 5_000);
  }

  void refreshProgress(id);
});

async function handleQuickDownload(run: BackupRunDto): Promise<void> {
  if (!token.value || downloadingRunId.value !== null) return;
  downloadingRunId.value = run.id;
  tableActionFeedback.value = '';
  tableActionError.value = '';
  const fallbackName = run.remote_path?.split('/').pop() || `backup-run-${run.id}.sql.gz`;
  try {
    const out = await downloadBackupRun(token.value, run.id, fallbackName);
    tableActionFeedback.value = `Downloaded ${out.filename} (${out.bytes} bytes)`;
  } catch (err) {
    if (handleUnauthorized(err)) return;
    tableActionError.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Download failed';
  } finally {
    downloadingRunId.value = null;
  }
}

watch(autoRefresh, (enabled) => {
  if (timerId !== null) {
    window.clearInterval(timerId);
    timerId = null;
  }
  if (enabled) {
    timerId = window.setInterval(() => {
      void loadAll();
    }, 15_000);
  }
});

onMounted(() => {
  void loadAll();
});

onUnmounted(() => {
  if (timerId !== null) window.clearInterval(timerId);
});
</script>

<template>
  <div class="dashboard-stack">
    <div class="toolbar">
      <h1 class="page-title">Backup Overview</h1>
      <div class="toolbar-controls">
        <label class="toggle">
          <input v-model="autoRefresh" type="checkbox" />
          <span>Auto-refresh (15s)</span>
        </label>
        <button type="button" class="btn btn-secondary" :disabled="loading" @click="loadAll">
          {{ loading ? 'Refreshing…' : 'Refresh' }}
        </button>
      </div>
    </div>

    <div v-if="overviewError && !overview" role="alert" class="banner banner-error banner-row">
      <span>{{ overviewError }}</span>
      <button type="button" class="btn btn-small" @click="loadAll">Retry</button>
    </div>

    <OverviewCards v-if="overview" :overview="overview" @inspect="openInspectDialog" />

    <TriggerActions :can-trigger="canTrigger" :starting-backup="startingBackup" :on-trigger="handleTrigger" />

    <RunsTable
      :runs="runs"
      :total="total"
      :limit="PAGE_SIZE"
      :offset="offset"
      :status-filter="statusFilter"
      :trigger-filter="triggerFilter"
      :loading="loading"
      :error="runsError"
      :can-manage="canTrigger"
      :downloading-run-id="downloadingRunId"
      :starting-backup="startingBackup"
      :retrying-run-id="retryingRunId"
      :canceling-run-id="cancelingRunId"
      :action-feedback="tableActionFeedback"
      :action-error="tableActionError"
      @update:status-filter="updateStatus"
      @update:trigger-filter="updateTrigger"
      @page-change="changePage"
      @retry="loadAll"
      @inspect="openInspectDialog"
      @verify="openVerifyDialog"
      @download="handleQuickDownload"
      @run-again="runAgain"
      @cancel="hardCancel"
      @copy="copyRunValue"
    />

    <RunDetailDialog
      v-if="selectedRun && overview"
      :run="selectedRun"
      :ftp-host="overview.ftp_host"
      :ftp-port="overview.ftp_port"
      :can-manage="canTrigger"
      :token="token"
      :auto-verify="autoVerifySelectedRun"
      :progress-error="progressError"
      :canceling="cancelingRunId !== null"
      @close="closeDetailDialog"
      @cancel="hardCancel"
    />
  </div>
</template>
