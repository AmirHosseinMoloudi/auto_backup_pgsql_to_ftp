<script setup lang="ts">
import { ref } from 'vue';
import { ApiError } from '../api/backupApi';
import { TriggerBackupResponseDto, TriggerKind } from '../types/backup';
import { formatBytes } from '../utils/format';

const props = defineProps<{
  canTrigger: boolean;
  startingBackup: boolean;
  onTrigger: (kind: TriggerKind) => Promise<TriggerBackupResponseDto>;
}>();

const busyKind = ref<TriggerKind | null>(null);
const resultMessage = ref('');
const errorMessage = ref('');

async function run(kind: TriggerKind): Promise<void> {
  busyKind.value = kind;
  resultMessage.value = '';
  errorMessage.value = '';
  try {
    const res = await props.onTrigger(kind);
    if (res.outcome === 'succeeded') {
      resultMessage.value = `Backup succeeded (run #${res.run_id}, ${formatBytes(res.size_bytes)}) → ${res.remote_path}`;
    } else if (res.outcome === 'skipped_already_done') {
      resultMessage.value = `Scheduled backup already completed for UTC period ${res.period}.`;
    } else if (res.outcome === 'canceled') {
      resultMessage.value = 'Backup canceled.';
    } else {
      resultMessage.value = 'Skipped: another backup run is currently active.';
    }
  } catch (err) {
    if (err instanceof ApiError) {
      errorMessage.value = err.message;
    } else if (err instanceof Error) {
      errorMessage.value = err.message;
    } else {
      errorMessage.value = 'Failed to trigger backup.';
    }
  } finally {
    busyKind.value = null;
  }
}
</script>

<template>
  <section class="card actions-card" aria-labelledby="actions-heading">
    <div class="actions-header">
      <div>
        <h2 id="actions-heading">Backup Controls</h2>
        <p v-if="!canTrigger" class="muted">
          Signed in as <strong>viewer</strong> (read-only). Admin token required to trigger backups.
        </p>
      </div>
      <div v-if="canTrigger" class="actions-buttons">
        <button
          type="button"
          class="btn btn-primary"
          :disabled="startingBackup || busyKind !== null"
          @click="run('manual')"
        >
          {{ busyKind === 'manual' ? 'Running Manual Backup…' : 'Run Manual Backup' }}
        </button>
        <button
          type="button"
          class="btn btn-secondary"
          :disabled="startingBackup || busyKind !== null"
          @click="run('scheduled')"
        >
          {{ busyKind === 'scheduled' ? 'Running Scheduled Check…' : 'Run Scheduled Check' }}
        </button>
      </div>
    </div>

    <p v-if="resultMessage" role="status" class="banner banner-ok">
      {{ resultMessage }}
    </p>
    <p v-if="errorMessage" role="alert" class="banner banner-error">
      {{ errorMessage }}
    </p>
  </section>
</template>
