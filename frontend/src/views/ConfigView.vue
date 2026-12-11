<script setup lang="ts">
import { onMounted, ref } from 'vue';
import { ApiError, fetchBackupConfig, fetchInstances, fetchOverview } from '../api/backupApi';
import FtpConfigEditorCard from '../components/FtpConfigEditorCard.vue';
import PgInstancesCard from '../components/PgInstancesCard.vue';
import ScheduleEditorCard from '../components/ScheduleEditorCard.vue';
import { useSession } from '../composables/useSession';
import { BackupConfigDto, BackupOverviewDto, InstancesListDto } from '../types/backup';

const { token, handleUnauthorized } = useSession();
const overview = ref<BackupOverviewDto | null>(null);
const backupConfig = ref<BackupConfigDto | null>(null);
const instancesData = ref<InstancesListDto | null>(null);
const error = ref('');

async function load(): Promise<void> {
  error.value = '';
  try {
    const [ov, cfg, inst] = await Promise.all([
      fetchOverview(token.value),
      fetchBackupConfig(token.value),
      fetchInstances(token.value),
    ]);
    overview.value = ov;
    backupConfig.value = cfg;
    instancesData.value = inst;
  } catch (err) {
    if (handleUnauthorized(err)) return;
    error.value = err instanceof ApiError || err instanceof Error ? err.message : 'Load failed';
  }
}

onMounted(() => {
  void load();
});
</script>

<template>
  <div class="dashboard-stack">
    <div class="toolbar">
      <h1 class="page-title">Configuration &amp; Restore Guide</h1>
      <button type="button" class="btn btn-secondary" @click="load">Refresh</button>
    </div>

    <p v-if="error" role="alert" class="banner banner-error">{{ error }}</p>

    <ScheduleEditorCard v-if="overview" :overview="overview" :token="token" @updated="load" />

    <FtpConfigEditorCard
      v-if="overview && backupConfig"
      :config="backupConfig"
      :can-manage="overview.can_manage_config"
      :token="token"
      @updated="load"
    />

    <PgInstancesCard
      v-if="instancesData"
      :instances-data="instancesData"
      :token="token"
      @updated="load"
    />

    <section v-if="overview" class="card">
      <h2>Active Backup Settings (Redacted)</h2>
      <dl class="kv-list">
        <div>
          <dt>Source Label</dt>
          <dd><code>{{ overview.label }}</code></dd>
        </div>
        <div>
          <dt>Cron Schedule</dt>
          <dd><code>{{ overview.schedule_cron }}</code> ({{ overview.schedule_timezone }})</dd>
        </div>
        <div>
          <dt>Source Cluster</dt>
          <dd><code>{{ overview.source_db_summary }}</code></dd>
        </div>
        <div>
          <dt>FTP Endpoint</dt>
          <dd>
            <code>ftp://{{ overview.ftp_host }}:{{ overview.ftp_port }}{{ overview.ftp_remote_dir }}</code>
          </dd>
        </div>
        <div>
          <dt>Plaintext Opt-In</dt>
          <dd>{{ overview.allow_insecure_plaintext ? 'Enabled (non-SSL FTP)' : 'Disabled' }}</dd>
        </div>
        <div>
          <dt>Retention Window</dt>
          <dd>Keep last {{ overview.keep_last }} succeeded backups</dd>
        </div>
      </dl>
    </section>

    <section class="card">
      <h2>Operator Notes</h2>
      <ul class="notes-list">
        <li>Credentials, database URLs with passwords, and bearer tokens are never exposed by the API.</li>
        <li>Scheduled runs deduplicate once per UTC calendar day per source label.</li>
        <li>Manual runs require an Admin bearer token and never conflict with scheduled UTC daily slots.</li>
        <li>Always download <code>.sql.gz</code> cluster archives in binary FTP mode and verify SHA-256 before replaying via <code>psql</code>.</li>
      </ul>
    </section>
  </div>
</template>
