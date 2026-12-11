<script setup lang="ts">
import { computed, onMounted, onUnmounted, ref, watch } from 'vue';
import { ApiError, downloadBackupRun, verifyBackupRun } from '../api/backupApi';
import { BackupRunDto, BackupVerifyDto } from '../types/backup';
import {
  buildRestoreCommands,
  formatBytes,
  formatDuration,
  formatUtcTimestamp,
} from '../utils/format';

const props = defineProps<{
  run: BackupRunDto;
  ftpHost: string;
  ftpPort: number;
  canManage: boolean;
  token: string;
  autoVerify?: boolean;
  progressError?: string;
  canceling: boolean;
}>();

const emit = defineEmits<{
  close: [];
  cancel: [run: BackupRunDto];
}>();

const copiedCmds = ref(false);
const downloading = ref(false);
const downloadMessage = ref('');
const verifying = ref(false);
const verifyResult = ref<BackupVerifyDto | null>(null);
const actionError = ref('');

const canDownloadOrVerify = computed(
  () => props.canManage && props.run.status === 'succeeded' && !props.run.pruned_at,
);

const restoreCmds = computed(() =>
  buildRestoreCommands(props.run, props.ftpHost, props.ftpPort),
);

function suggestedFilename(): string {
  const raw = props.run.remote_path?.split('/').pop();
  return raw && raw.endsWith('.sql.gz') ? raw : `backup-run-${props.run.id}.sql.gz`;
}

async function handleDownload(): Promise<void> {
  if (!canDownloadOrVerify.value || downloading.value) return;
  downloading.value = true;
  actionError.value = '';
  downloadMessage.value = '';
  try {
    const out = await downloadBackupRun(props.token, props.run.id, suggestedFilename());
    downloadMessage.value = `Downloaded ${out.filename} (${formatBytes(out.bytes)})`;
  } catch (err) {
    actionError.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Download failed';
  } finally {
    downloading.value = false;
  }
}

async function handleVerify(): Promise<void> {
  if (!canDownloadOrVerify.value || verifying.value) return;
  verifying.value = true;
  actionError.value = '';
  verifyResult.value = null;
  try {
    verifyResult.value = await verifyBackupRun(props.token, props.run.id);
  } catch (err) {
    actionError.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Verification failed';
  } finally {
    verifying.value = false;
  }
}

watch(
  () => [props.run.id, props.autoVerify] as const,
  ([, auto]) => {
    copiedCmds.value = false;
    downloading.value = false;
    downloadMessage.value = '';
    verifying.value = false;
    verifyResult.value = null;
    actionError.value = '';
    if (auto && canDownloadOrVerify.value) {
      void handleVerify();
    }
  },
  { immediate: true },
);

function onKeyDown(e: KeyboardEvent): void {
  if (e.key === 'Escape') {
    emit('close');
  }
}

async function copyRestore(): Promise<void> {
  if (!navigator.clipboard) return;
  await navigator.clipboard.writeText(restoreCmds.value);
  copiedCmds.value = true;
  window.setTimeout(() => {
    copiedCmds.value = false;
  }, 1500);
}

onMounted(() => window.addEventListener('keydown', onKeyDown));
onUnmounted(() => window.removeEventListener('keydown', onKeyDown));
</script>

<template>
  <div class="dialog-backdrop" @click.self="emit('close')">
    <div
      class="dialog"
      role="dialog"
      aria-modal="true"
      aria-labelledby="dialog-title"
    >
      <div class="dialog-header">
        <h2 id="dialog-title">Backup Run #{{ run.id }}</h2>
        <div class="mono-row">
          <button
            v-if="canManage && run.status === 'running'"
            type="button"
            class="btn btn-small"
            :disabled="canceling"
            @click="emit('cancel', run)"
          >
            {{ canceling ? 'Requesting…' : run.cancellation_state === 'requested' ? 'Check cancellation' : 'Hard cancel' }}
          </button>
          <button type="button" class="btn btn-small" @click="emit('close')">Close</button>
        </div>
      </div>

      <div v-if="canDownloadOrVerify" class="mono-row">
        <button
          type="button"
          class="btn btn-primary"
          :disabled="verifying"
          @click="handleVerify"
        >
          {{ verifying ? 'Verifying…' : 'Verify Integrity' }}
        </button>
        <button
          type="button"
          class="btn"
          :disabled="downloading"
          @click="handleDownload"
        >
          {{ downloading ? 'Downloading…' : 'Download Archive' }}
        </button>
      </div>

      <div v-if="actionError" role="alert" class="banner banner-error">
        {{ actionError }}
      </div>

      <div v-if="downloadMessage" role="status" class="banner banner-ok">
        {{ downloadMessage }}
      </div>

      <div
        v-if="verifyResult"
        :role="verifyResult.valid ? 'status' : 'alert'"
        class="banner"
        :class="verifyResult.valid ? 'banner-ok' : 'banner-error'"
      >
        <p style="margin: 0 0 0.5rem; font-weight: 600">{{ verifyResult.summary }}</p>
        <div class="chip-row" style="margin-bottom: 0.5rem">
          <span
            class="badge"
            :class="verifyResult.size_matches ? 'badge-succeeded' : 'badge-failed'"
          >
            Size Match: {{ verifyResult.size_matches ? 'OK' : 'FAIL' }}
          </span>
          <span
            class="badge"
            :class="verifyResult.sha256_matches ? 'badge-succeeded' : 'badge-failed'"
          >
            SHA-256 Match: {{ verifyResult.sha256_matches ? 'OK' : 'FAIL' }}
          </span>
          <span
            class="badge"
            :class="verifyResult.gzip_valid ? 'badge-succeeded' : 'badge-failed'"
          >
            Gzip Stream: {{ verifyResult.gzip_valid ? 'OK' : 'FAIL' }}
          </span>
          <span
            class="badge"
            :class="verifyResult.sql_valid ? 'badge-succeeded' : 'badge-failed'"
          >
            SQL Structure: {{ verifyResult.sql_valid ? 'OK' : 'FAIL' }}
          </span>
        </div>
        <p class="small-note" style="margin: 0">
          Downloaded: {{ formatBytes(verifyResult.downloaded_bytes) }} · Uncompressed SQL:
          {{ formatBytes(verifyResult.uncompressed_bytes) }}
        </p>
        <p v-if="verifyResult.databases_found.length > 0" class="small-note" style="margin: 0.35rem 0 0">
          Databases in archive ({{ verifyResult.databases_found.length }}):
          <code
            v-for="dbName in verifyResult.databases_found"
            :key="dbName"
            style="margin-right: 0.4rem"
          >{{ dbName }}</code>
        </p>
      </div>

      <section aria-labelledby="backup-activity-title" aria-live="polite">
        <h3 id="backup-activity-title">Backup activity</h3>
        <ol aria-labelledby="backup-activity-title">
          <li>Backup started · {{ formatUtcTimestamp(run.started_at) }}</li>
          <li v-if="run.archive_ready_at">
            PostgreSQL archive created · {{ formatUtcTimestamp(run.archive_ready_at) }}
          </li>
          <li v-if="run.status === 'running'">
            {{ run.cancellation_state === 'requested' ? 'Stopping the backup worker' : run.archive_ready_at ? 'Waiting for FTP upload to finish' : 'Waiting for the PostgreSQL archive' }}
          </li>
          <li v-else-if="run.status === 'succeeded'">
            FTP upload committed and backup completed · {{ formatUtcTimestamp(run.finished_at) }}
          </li>
          <li v-else>
            {{ run.cancellation_state === 'canceled' ? 'Backup canceled' : run.status === 'abandoned' ? 'Backup abandoned' : 'Backup failed' }}
            · {{ formatUtcTimestamp(run.finished_at) }}
          </li>
        </ol>
        <p v-if="progressError" class="small-note" role="status">{{ progressError }}</p>
        <p v-else-if="run.status === 'running'" class="small-note">Updates every 5 seconds.</p>
      </section>

      <dl class="kv-list">
        <div>
          <dt>Label</dt>
          <dd><code>{{ run.source_label }}</code></dd>
        </div>
        <div>
          <dt>Trigger / Period</dt>
          <dd>{{ run.trigger_kind }} ({{ run.period_date ?? 'none' }})</dd>
        </div>
        <div>
          <dt>Status</dt>
          <dd><span class="badge" :class="`badge-${run.status}`">{{ run.cancellation_state === 'canceled' ? 'canceled' : run.status }}</span></dd>
        </div>
        <div>
          <dt>Started / Finished</dt>
          <dd>
            {{ formatUtcTimestamp(run.started_at) }} → {{ formatUtcTimestamp(run.finished_at) }}
            ({{ formatDuration(run.duration_ms) }})
          </dd>
        </div>
        <div>
          <dt>Remote Path</dt>
          <dd><code>{{ run.remote_path ?? '—' }}</code></dd>
        </div>
        <div>
          <dt>Size / SHA-256</dt>
          <dd>{{ formatBytes(run.size_bytes) }} · <code>{{ run.sha256_hex ?? '—' }}</code></dd>
        </div>
        <div>
          <dt>Pruned</dt>
          <dd>{{ formatUtcTimestamp(run.pruned_at) }}</dd>
        </div>
        <div v-if="run.error_message">
          <dt>Error</dt>
          <dd class="error-text">{{ run.error_message }}</dd>
        </div>
      </dl>

      <div v-if="run.status === 'succeeded' && run.remote_path" class="restore-box">
        <div class="restore-header">
          <h3>Restore Runbook Commands</h3>
          <button type="button" class="btn btn-small" @click="copyRestore">
            {{ copiedCmds ? 'Copied' : 'Copy Commands' }}
          </button>
        </div>
        <pre><code>{{ restoreCmds }}</code></pre>
      </div>
    </div>
  </div>
</template>
