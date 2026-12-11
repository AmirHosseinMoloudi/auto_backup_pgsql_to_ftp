<script setup lang="ts">
import { BackupRunDto } from '../types/backup';
import { formatBytes, formatDuration, formatUtcTimestamp, shortHash } from '../utils/format';

defineProps<{
  runs: BackupRunDto[];
  total: number;
  limit: number;
  offset: number;
  statusFilter: string;
  triggerFilter: string;
  loading: boolean;
  error: string;
  canManage: boolean;
  downloadingRunId: number | null;
  startingBackup: boolean;
  retryingRunId: number | null;
  cancelingRunId: number | null;
  actionFeedback: string;
  actionError: string;
}>();

const emit = defineEmits<{
  'update:statusFilter': [value: string];
  'update:triggerFilter': [value: string];
  'page-change': [nextOffset: number];
  retry: [];
  inspect: [run: BackupRunDto];
  download: [run: BackupRunDto];
  verify: [run: BackupRunDto];
  'run-again': [run: BackupRunDto];
  cancel: [run: BackupRunDto];
  copy: [value: string, label: string, runId: number];
}>();

function hasArchive(run: BackupRunDto): boolean {
  return run.status === 'succeeded' && !run.pruned_at && !!run.remote_path
    && !!run.sha256_hex && run.size_bytes !== null;
}
</script>

<template>
  <section class="card" aria-labelledby="runs-heading">
    <div class="table-header">
      <h2 id="runs-heading">Backup Run History ({{ total }})</h2>

      <div class="filters">
        <div class="filter-field">
          <label for="status-filter">Status</label>
          <select
            id="status-filter"
            :value="statusFilter"
            @change="emit('update:statusFilter', ($event.target as HTMLSelectElement).value)"
          >
            <option value="">All statuses</option>
            <option value="succeeded">Succeeded</option>
            <option value="failed">Failed</option>
            <option value="running">Running</option>
            <option value="abandoned">Abandoned</option>
          </select>
        </div>

        <div class="filter-field">
          <label for="trigger-filter">Trigger</label>
          <select
            id="trigger-filter"
            :value="triggerFilter"
            @change="emit('update:triggerFilter', ($event.target as HTMLSelectElement).value)"
          >
            <option value="">All triggers</option>
            <option value="manual">Manual</option>
            <option value="scheduled">Scheduled</option>
          </select>
        </div>
      </div>
    </div>

    <div v-if="actionError" role="alert" class="banner banner-error">
      {{ actionError }}
    </div>

    <div v-else-if="actionFeedback" role="status" class="banner banner-ok">
      {{ actionFeedback }}
    </div>

    <div v-if="error" role="alert" class="banner banner-error banner-row">
      <span>{{ error }}</span>
      <button type="button" class="btn btn-small" @click="emit('retry')">Retry</button>
    </div>

    <p v-else-if="loading && runs.length === 0" class="muted">Loading backup history…</p>

    <p v-else-if="runs.length === 0" class="muted">
      No backup runs match the current filters.
    </p>

    <div v-else class="table-wrap">
      <table>
        <thead>
          <tr>
            <th scope="col">ID</th>
            <th scope="col">Trigger</th>
            <th scope="col">Period</th>
            <th scope="col">Status</th>
            <th scope="col">Started (UTC)</th>
            <th scope="col">Duration</th>
            <th scope="col">Size</th>
            <th scope="col">SHA-256</th>
            <th scope="col">Actions</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="run in runs" :key="run.id">
            <td>#{{ run.id }}</td>
            <td>{{ run.trigger_kind }}</td>
            <td>{{ run.period_date ?? '—' }}</td>
            <td>
              <span class="badge" :class="`badge-${run.status}`">
                {{ run.cancellation_state === 'canceled' ? 'canceled' : run.cancellation_state === 'requested' ? 'canceling' : run.status }}
              </span>
            </td>
            <td>{{ formatUtcTimestamp(run.started_at) }}</td>
            <td>{{ formatDuration(run.duration_ms) }}</td>
            <td>{{ formatBytes(run.size_bytes) }}</td>
            <td><code>{{ shortHash(run.sha256_hex) }}</code></td>
            <td>
              <div class="mono-row">
                <button
                  type="button"
                  class="btn btn-small"
                  :aria-label="run.status === 'running' ? `View progress for run ${run.id}` : `Inspect run ${run.id}`"
                  @click="emit('inspect', run)"
                >
                  {{ run.status === 'running' ? 'View progress' : 'Inspect' }}
                </button>
                <button
                  v-if="canManage && run.status === 'running'"
                  type="button"
                  class="btn btn-small"
                  :disabled="cancelingRunId !== null"
                  :aria-label="`Hard cancel run ${run.id}`"
                  @click="emit('cancel', run)"
                >
                  {{ cancelingRunId === run.id ? 'Requesting…' : run.cancellation_state === 'requested' ? 'Check cancellation' : 'Hard cancel' }}
                </button>
                <button
                  v-if="canManage && hasArchive(run)"
                  type="button"
                  class="btn btn-small"
                  :aria-label="`Verify run ${run.id}`"
                  @click="emit('verify', run)"
                >
                  Verify
                </button>
                <button
                  v-if="canManage && hasArchive(run)"
                  type="button"
                  class="btn btn-small btn-primary"
                  :disabled="downloadingRunId !== null"
                  :aria-label="`Download run ${run.id}`"
                  @click="emit('download', run)"
                >
                  {{ downloadingRunId === run.id ? 'Downloading…' : 'Download' }}
                </button>
                <button
                  v-if="canManage && (run.status === 'failed' || run.status === 'abandoned')"
                  type="button"
                  class="btn btn-small"
                  :disabled="startingBackup"
                  :aria-label="`Run a new backup after run ${run.id}`"
                  title="Start a new manual backup with the current settings"
                  @click="emit('run-again', run)"
                >
                  {{ retryingRunId === run.id ? 'Running…' : 'Run again' }}
                </button>
                <button
                  v-if="run.sha256_hex"
                  type="button"
                  class="btn btn-small"
                  :aria-label="`Copy SHA-256 for run ${run.id}`"
                  @click="emit('copy', run.sha256_hex, 'SHA-256', run.id)"
                >
                  Copy SHA-256
                </button>
                <button
                  v-if="run.remote_path && !run.pruned_at"
                  type="button"
                  class="btn btn-small"
                  :aria-label="`Copy remote path for run ${run.id}`"
                  @click="emit('copy', run.remote_path, 'remote path', run.id)"
                >
                  Copy path
                </button>
                <button
                  v-if="run.error_message"
                  type="button"
                  class="btn btn-small"
                  :aria-label="`Copy error for run ${run.id}`"
                  @click="emit('copy', run.error_message, 'error', run.id)"
                >
                  Copy error
                </button>
              </div>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <div v-if="total > limit" class="pagination">
      <button
        type="button"
        class="btn btn-small"
        :disabled="offset <= 0 || loading"
        @click="emit('page-change', Math.max(0, offset - limit))"
      >
        Previous
      </button>
      <span class="muted">
        Showing {{ offset + 1 }}–{{ Math.min(offset + runs.length, total) }} of {{ total }}
      </span>
      <button
        type="button"
        class="btn btn-small"
        :disabled="offset + limit >= total || loading"
        @click="emit('page-change', offset + limit)"
      >
        Next
      </button>
    </div>
  </section>
</template>
