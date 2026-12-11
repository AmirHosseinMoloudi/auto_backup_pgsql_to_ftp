<script setup lang="ts">
import { ref } from 'vue';
import { BackupOverviewDto, BackupRunDto } from '../types/backup';
import { formatBytes, formatDuration, formatUtcTimestamp, shortHash } from '../utils/format';

defineProps<{
  overview: BackupOverviewDto;
}>();
const emit = defineEmits<{ inspect: [run: BackupRunDto] }>();

const copiedHash = ref(false);

async function copySha(sha: string | null): Promise<void> {
  if (!sha || !navigator.clipboard) return;
  await navigator.clipboard.writeText(sha);
  copiedHash.value = true;
  window.setTimeout(() => {
    copiedHash.value = false;
  }, 1500);
}
</script>

<template>
  <div class="overview-stack">
    <div v-if="overview.allow_insecure_plaintext" class="banner banner-warn" role="status">
      <strong>Plaintext FTP active:</strong> Credentials and <code>.sql.gz</code> cluster archives
      transfer without TLS encryption. Keep traffic isolated to a private network or VPN.
    </div>

    <div v-if="overview.active_run" class="banner banner-info">
      <span role="status">
        <strong>Run #{{ overview.active_run.id }}</strong>
        · {{ overview.active_run.archive_ready_at ? 'Waiting for FTP upload to finish' : 'Waiting for the PostgreSQL archive' }}
      </span>
      <button type="button" class="btn btn-small" @click="emit('inspect', overview.active_run)">
        View backup activity
      </button>
    </div>

    <div class="card-grid">
      <article class="card" aria-labelledby="card-latest">
        <h2 id="card-latest">Latest Succeeded Backup</h2>
        <template v-if="overview.latest_success">
          <dl class="kv-list">
            <div>
              <dt>Run ID</dt>
              <dd>#{{ overview.latest_success.id }} ({{ overview.latest_success.trigger_kind }})</dd>
            </div>
            <div>
              <dt>Completed</dt>
              <dd>{{ formatUtcTimestamp(overview.latest_success.finished_at) }}</dd>
            </div>
            <div>
              <dt>Archive Size</dt>
              <dd>{{ formatBytes(overview.latest_success.size_bytes) }}</dd>
            </div>
            <div>
              <dt>Duration</dt>
              <dd>{{ formatDuration(overview.latest_success.duration_ms) }}</dd>
            </div>
            <div>
              <dt>SHA-256</dt>
              <dd class="mono-row">
                <code>{{ shortHash(overview.latest_success.sha256_hex) }}</code>
                <button
                  type="button"
                  class="btn btn-small"
                  @click="copySha(overview.latest_success.sha256_hex)"
                >
                  {{ copiedHash ? 'Copied' : 'Copy SHA-256' }}
                </button>
              </dd>
            </div>
          </dl>
        </template>
        <p v-else class="muted">No succeeded backup recorded yet for label "{{ overview.label }}".</p>
      </article>

      <article class="card" aria-labelledby="card-targets">
        <div class="toolbar">
          <h2 id="card-targets">Schedule &amp; Targets</h2>
          <RouterLink v-if="overview.can_manage_schedule" to="/config" class="btn btn-small">
            Edit Schedule
          </RouterLink>
        </div>
        <dl class="kv-list">
          <div>
            <dt>Label</dt>
            <dd><code>{{ overview.label }}</code></dd>
          </div>
          <div>
            <dt>Schedule</dt>
            <dd>
              {{ overview.schedule_description }}
              (<code class="muted">{{ overview.schedule_cron }}</code>)
            </dd>
          </div>
          <div v-if="overview.schedule_next_runs_utc.length > 0">
            <dt>Next Scheduled Run</dt>
            <dd>
              {{ overview.schedule_next_runs_local[0] ?? formatUtcTimestamp(overview.schedule_next_runs_utc[0]) }}
              <span v-if="overview.schedule_timezone !== 'UTC'" class="muted">
                ({{ formatUtcTimestamp(overview.schedule_next_runs_utc[0]) }})
              </span>
            </dd>
          </div>
          <div>
            <dt>Source Cluster</dt>
            <dd><code>{{ overview.source_db_summary }}</code></dd>
          </div>
          <div>
            <dt>FTP Target</dt>
            <dd>
              <code>{{ overview.ftp_host }}:{{ overview.ftp_port }}{{ overview.ftp_remote_dir }}</code>
            </dd>
          </div>
          <div>
            <dt>Retention</dt>
            <dd>Keep last {{ overview.keep_last }} succeeded backups</dd>
          </div>
        </dl>
      </article>

      <article class="card" aria-labelledby="card-counts">
        <h2 id="card-counts">Run Ledger Summary</h2>
        <div class="stats-grid">
          <div class="stat">
            <span class="stat-val">{{ overview.counts.total }}</span>
            <span class="stat-lbl">Total</span>
          </div>
          <div class="stat stat-ok">
            <span class="stat-val">{{ overview.counts.succeeded }}</span>
            <span class="stat-lbl">Succeeded</span>
          </div>
          <div class="stat stat-err">
            <span class="stat-val">{{ overview.counts.failed }}</span>
            <span class="stat-lbl">Failed</span>
          </div>
          <div class="stat stat-warn">
            <span class="stat-val">{{ overview.counts.running + overview.counts.abandoned }}</span>
            <span class="stat-lbl">Running / Abandoned</span>
          </div>
        </div>
        <p class="muted small-note">Server UTC: {{ formatUtcTimestamp(overview.server_time_utc) }}</p>
      </article>
    </div>
  </div>
</template>
