<script setup lang="ts">
import { reactive, ref, watch } from 'vue';
import {
  ApiError,
  resetBackupConfig,
  testFtpConnection,
  updateBackupConfig,
} from '../api/backupApi';
import { BackupConfigDto, UpdateBackupConfigRequest } from '../types/backup';

const props = defineProps<{
  config: BackupConfigDto;
  canManage: boolean;
  token: string;
}>();

const emit = defineEmits<{
  updated: [];
}>();

const form = reactive({
  ftp_host: props.config.ftp_host,
  ftp_port: props.config.ftp_port,
  ftp_username: props.config.ftp_username,
  ftp_password: '',
  ftp_remote_dir: props.config.ftp_remote_dir,
  allow_insecure_plaintext: props.config.allow_insecure_plaintext,
  passive_nat_workaround: props.config.passive_nat_workaround,
  keep_last: props.config.keep_last,
  dump_timeout_secs: props.config.dump_timeout_secs,
  connect_timeout_secs: props.config.connect_timeout_secs,
  upload_timeout_secs: props.config.upload_timeout_secs,
  max_attempts: props.config.max_attempts,
  retry_base_delay_secs: props.config.retry_base_delay_secs,
  retry_max_delay_secs: props.config.retry_max_delay_secs,
});

const showPassword = ref(false);
const busy = ref(false);
const statusMsg = ref('');
const errorMsg = ref('');

watch(
  () => props.config,
  (next) => {
    form.ftp_host = next.ftp_host;
    form.ftp_port = next.ftp_port;
    form.ftp_username = next.ftp_username;
    form.ftp_password = '';
    form.ftp_remote_dir = next.ftp_remote_dir;
    form.allow_insecure_plaintext = next.allow_insecure_plaintext;
    form.passive_nat_workaround = next.passive_nat_workaround;
    form.keep_last = next.keep_last;
    form.dump_timeout_secs = next.dump_timeout_secs;
    form.connect_timeout_secs = next.connect_timeout_secs;
    form.upload_timeout_secs = next.upload_timeout_secs;
    form.max_attempts = next.max_attempts;
    form.retry_base_delay_secs = next.retry_base_delay_secs;
    form.retry_max_delay_secs = next.retry_max_delay_secs;
  },
);

function buildPayload(): UpdateBackupConfigRequest {
  const pw = form.ftp_password;
  return {
    ftp_host: form.ftp_host,
    ftp_port: Number(form.ftp_port),
    ftp_username: form.ftp_username,
    ftp_password: pw.length > 0 ? pw : null,
    ftp_remote_dir: form.ftp_remote_dir,
    allow_insecure_plaintext: form.allow_insecure_plaintext,
    passive_nat_workaround: form.passive_nat_workaround,
    keep_last: Number(form.keep_last),
    dump_timeout_secs: Number(form.dump_timeout_secs),
    connect_timeout_secs: Number(form.connect_timeout_secs),
    upload_timeout_secs: Number(form.upload_timeout_secs),
    max_attempts: Number(form.max_attempts),
    retry_base_delay_secs: Number(form.retry_base_delay_secs),
    retry_max_delay_secs: Number(form.retry_max_delay_secs),
  };
}

async function handleTestFtp(): Promise<void> {
  busy.value = true;
  statusMsg.value = '';
  errorMsg.value = '';
  try {
    const res = await testFtpConnection(props.token, buildPayload());
    statusMsg.value = res.message;
  } catch (err) {
    errorMsg.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'FTP connection test failed';
  } finally {
    busy.value = false;
  }
}

async function handleSave(): Promise<void> {
  busy.value = true;
  statusMsg.value = '';
  errorMsg.value = '';
  try {
    const saved = await updateBackupConfig(props.token, buildPayload());
    form.ftp_password = '';
    statusMsg.value = `Saved FTP target ftp://${saved.ftp_host}:${saved.ftp_port}${saved.ftp_remote_dir} (keep last ${saved.keep_last}). Changes take effect immediately without restarting.`;
    emit('updated');
  } catch (err) {
    errorMsg.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Failed to save configuration';
  } finally {
    busy.value = false;
  }
}

async function handleReset(): Promise<void> {
  busy.value = true;
  statusMsg.value = '';
  errorMsg.value = '';
  try {
    const reverted = await resetBackupConfig(props.token);
    form.ftp_password = '';
    statusMsg.value = `Reset FTP & backup policy to environment defaults (ftp://${reverted.ftp_host}:${reverted.ftp_port}${reverted.ftp_remote_dir}).`;
    emit('updated');
  } catch (err) {
    errorMsg.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Failed to reset settings';
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <section class="card schedule-card" aria-labelledby="ftp-config-heading">
    <div class="toolbar">
      <div>
        <h2 id="ftp-config-heading">FTP Endpoint, Credentials &amp; Backup Policy</h2>
        <p class="muted small-note">
          Passwords are write-only and never returned by the API. Saved changes apply live.
        </p>
      </div>
      <span
        class="badge"
        :class="config.source === 'database' ? 'badge-running' : 'badge-succeeded'"
      >
        {{ config.source === 'database' ? 'Custom Override' : 'Config Default' }}
      </span>
    </div>

    <template v-if="canManage">
      <div class="form-grid">
        <label class="field">
          <span>FTP Host</span>
          <input v-model="form.ftp_host" type="text" autocomplete="off" />
        </label>

        <label class="field">
          <span>FTP Port</span>
          <input v-model.number="form.ftp_port" type="number" min="1" max="65535" />
        </label>

        <label class="field">
          <span>Remote Directory</span>
          <input v-model="form.ftp_remote_dir" type="text" autocomplete="off" />
        </label>

        <label class="field">
          <span>FTP Username</span>
          <input v-model="form.ftp_username" type="text" autocomplete="username" />
        </label>

        <label class="field">
          <span>FTP Password</span>
          <div class="pw-row">
            <input
              v-model="form.ftp_password"
              :type="showPassword ? 'text' : 'password'"
              placeholder="Leave blank to keep current password"
              autocomplete="new-password"
            />
            <button type="button" class="btn btn-small" @click="showPassword = !showPassword">
              {{ showPassword ? 'Hide' : 'Show' }}
            </button>
          </div>
        </label>

        <label class="field">
          <span>Keep Last Backups</span>
          <input v-model.number="form.keep_last" type="number" min="1" max="365" />
        </label>
      </div>

      <div class="chip-row">
        <label class="toggle">
          <input v-model="form.allow_insecure_plaintext" type="checkbox" />
          <span>Allow plaintext non-SSL FTP</span>
        </label>
        <label class="toggle">
          <input v-model="form.passive_nat_workaround" type="checkbox" />
          <span>Passive NAT workaround</span>
        </label>
      </div>

      <details class="advanced-box">
        <summary>Advanced Timeouts &amp; Retries</summary>
        <div class="form-grid">
          <label class="field">
            <span>Dump Timeout (s)</span>
            <input v-model.number="form.dump_timeout_secs" type="number" min="1" max="86400" />
          </label>
          <label class="field">
            <span>FTP Connect Timeout (s)</span>
            <input v-model.number="form.connect_timeout_secs" type="number" min="1" max="86400" />
          </label>
          <label class="field">
            <span>FTP Upload Timeout (s)</span>
            <input v-model.number="form.upload_timeout_secs" type="number" min="1" max="86400" />
          </label>
          <label class="field">
            <span>Max Retry Attempts</span>
            <input v-model.number="form.max_attempts" type="number" min="1" max="10" />
          </label>
          <label class="field">
            <span>Retry Base Delay (s)</span>
            <input v-model.number="form.retry_base_delay_secs" type="number" min="0" max="86400" />
          </label>
          <label class="field">
            <span>Retry Max Delay (s)</span>
            <input v-model.number="form.retry_max_delay_secs" type="number" min="0" max="86400" />
          </label>
        </div>
      </details>

      <p v-if="errorMsg" role="alert" class="banner banner-error">{{ errorMsg }}</p>
      <p v-if="statusMsg" role="status" class="banner banner-ok">{{ statusMsg }}</p>

      <div class="actions-row">
        <button type="button" class="btn" :disabled="busy" @click="handleTestFtp">
          Test FTP Connection
        </button>
        <button type="button" class="btn btn-primary" :disabled="busy" @click="handleSave">
          {{ busy ? 'Working…' : 'Save Settings' }}
        </button>
        <button
          v-if="config.source === 'database'"
          type="button"
          class="btn"
          :disabled="busy"
          @click="handleReset"
        >
          Reset to Default
        </button>
      </div>
    </template>

    <template v-else>
      <dl class="kv-list">
        <div>
          <dt>FTP Endpoint</dt>
          <dd><code>ftp://{{ config.ftp_host }}:{{ config.ftp_port }}{{ config.ftp_remote_dir }}</code></dd>
        </div>
        <div>
          <dt>FTP Username</dt>
          <dd><code>{{ config.ftp_username }}</code> ({{ config.password_configured ? 'password configured' : 'no password' }})</dd>
        </div>
        <div>
          <dt>Retention</dt>
          <dd>Keep last {{ config.keep_last }} succeeded backups</dd>
        </div>
      </dl>
      <p class="muted small-note">
        Read-only: Admin token required to change FTP or backup settings.
      </p>
    </template>
  </section>
</template>
