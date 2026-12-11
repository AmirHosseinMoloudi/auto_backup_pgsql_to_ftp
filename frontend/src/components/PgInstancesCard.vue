<script setup lang="ts">
import { reactive, ref } from 'vue';
import {
  ApiError,
  deleteInstance,
  discoverInstances,
  testInstance,
  upsertInstance,
} from '../api/backupApi';
import { DiscoveredInstanceDto, InstancesListDto } from '../types/backup';

const props = defineProps<{
  instancesData: InstancesListDto;
  token: string;
}>();

const emit = defineEmits<{
  updated: [];
}>();

const discovered = ref<DiscoveredInstanceDto[]>([]);
const scanning = ref(false);
const busy = ref(false);
const statusMsg = ref('');
const errorMsg = ref('');

const form = reactive({
  label: '',
  host: '127.0.0.1',
  port: 5432,
  username: 'postgres',
  password: '',
  enabled: true,
  discovery_source: 'manual',
});

async function handleScan(): Promise<void> {
  scanning.value = true;
  errorMsg.value = '';
  statusMsg.value = '';
  try {
    discovered.value = await discoverInstances(props.token);
    statusMsg.value = `Scan complete: found ${discovered.value.length} live local PostgreSQL instance(s).`;
  } catch (err) {
    errorMsg.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Scan failed';
  } finally {
    scanning.value = false;
  }
}

function prefillFromDiscovered(item: DiscoveredInstanceDto): void {
  form.label = item.suggested_label;
  form.host = item.host;
  form.port = item.port;
  form.discovery_source = item.discovery_source;
  form.enabled = true;
  errorMsg.value = '';
  statusMsg.value = `Pre-filled ${item.host}:${item.port} (${item.discovery_source}). Enter cluster credentials and test before saving.`;
}

async function handleTest(): Promise<void> {
  busy.value = true;
  errorMsg.value = '';
  statusMsg.value = '';
  try {
    const res = await testInstance(props.token, {
      host: form.host,
      port: Number(form.port),
      username: form.username,
      password: form.password.length > 0 ? form.password : null,
    });
    statusMsg.value = res.message;
  } catch (err) {
    errorMsg.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Instance test failed';
  } finally {
    busy.value = false;
  }
}

async function handleSave(): Promise<void> {
  busy.value = true;
  errorMsg.value = '';
  statusMsg.value = '';
  try {
    const saved = await upsertInstance(props.token, {
      label: form.label,
      host: form.host,
      port: Number(form.port),
      username: form.username,
      password: form.password.length > 0 ? form.password : null,
      enabled: form.enabled,
      discovery_source: form.discovery_source,
    });
    form.password = '';
    statusMsg.value = `Saved local PostgreSQL instance "${saved.label}" (${saved.host}:${saved.port}). All its databases will be backed up automatically.`;
    emit('updated');
  } catch (err) {
    errorMsg.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Failed to save instance';
  } finally {
    busy.value = false;
  }
}

async function handleRemove(id: number, label: string): Promise<void> {
  busy.value = true;
  errorMsg.value = '';
  statusMsg.value = '';
  try {
    await deleteInstance(props.token, id);
    statusMsg.value = `Removed PostgreSQL instance "${label}".`;
    emit('updated');
  } catch (err) {
    errorMsg.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Failed to remove instance';
  } finally {
    busy.value = false;
  }
}
</script>

<template>
  <section class="card schedule-card" aria-labelledby="pg-instances-heading">
    <div class="toolbar">
      <div>
        <h2 id="pg-instances-heading">Local PostgreSQL Instances</h2>
        <p class="muted small-note">
          Auto-discover every running local PostgreSQL server and back up all databases on each enabled instance.
        </p>
      </div>
      <button
        v-if="instancesData.can_manage"
        type="button"
        class="btn btn-secondary"
        :disabled="scanning"
        @click="handleScan"
      >
        {{ scanning ? 'Scanning…' : 'Scan Local PostgreSQL Instances' }}
      </button>
    </div>

    <div class="preview-box">
      <strong>Primary Cluster ({{ instancesData.primary.label }})</strong>
      <span class="muted">
        <code>{{ instancesData.primary.source_db_summary }}</code>
      </span>
    </div>

    <div v-if="discovered.length > 0" class="table-wrap">
      <table>
        <thead>
          <tr>
            <th>Discovered Endpoint</th>
            <th>Source</th>
            <th>Status</th>
            <th>Action</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="item in discovered" :key="`${item.host}:${item.port}`">
            <td><code>{{ item.host }}:{{ item.port }}</code></td>
            <td>{{ item.discovery_source }}</td>
            <td>
              <span v-if="item.is_primary" class="badge badge-running">Primary</span>
              <span v-else-if="item.already_registered" class="badge badge-succeeded">Registered</span>
              <span v-else class="badge">New</span>
            </td>
            <td>
              <button
                v-if="!item.is_primary"
                type="button"
                class="btn btn-small"
                @click="prefillFromDiscovered(item)"
              >
                Add to Backups
              </button>
              <span v-else class="muted small-note">Already primary</span>
            </td>
          </tr>
        </tbody>
      </table>
    </div>

    <div v-if="instancesData.instances.length > 0" class="table-wrap">
      <table>
        <thead>
          <tr>
            <th>Label</th>
            <th>Endpoint</th>
            <th>Username</th>
            <th>Source</th>
            <th>Enabled</th>
            <th v-if="instancesData.can_manage">Actions</th>
          </tr>
        </thead>
        <tbody>
          <tr v-for="inst in instancesData.instances" :key="inst.id">
            <td><code>{{ inst.label }}</code></td>
            <td><code>{{ inst.host }}:{{ inst.port }}</code></td>
            <td>{{ inst.username }}</td>
            <td>{{ inst.discovery_source }}</td>
            <td>{{ inst.enabled ? 'Yes' : 'Paused' }}</td>
            <td v-if="instancesData.can_manage">
              <button
                type="button"
                class="btn btn-small"
                :disabled="busy"
                @click="handleRemove(inst.id, inst.label)"
              >
                Remove
              </button>
            </td>
          </tr>
        </tbody>
      </table>
    </div>
    <p v-else class="muted small-note">No additional PostgreSQL instances registered yet.</p>

    <template v-if="instancesData.can_manage">
      <div class="form-grid">
        <label class="field">
          <span>Instance Label</span>
          <input v-model="form.label" type="text" placeholder="pg_5432" autocomplete="off" />
        </label>
        <label class="field">
          <span>Instance Host</span>
          <input v-model="form.host" type="text" autocomplete="off" />
        </label>
        <label class="field">
          <span>Instance Port</span>
          <input v-model.number="form.port" type="number" min="1" max="65535" />
        </label>
        <label class="field">
          <span>Instance Username</span>
          <input v-model="form.username" type="text" autocomplete="off" />
        </label>
        <label class="field">
          <span>Instance Password</span>
          <input
            v-model="form.password"
            type="password"
            placeholder="Leave blank if peer/trust or existing"
            autocomplete="new-password"
          />
        </label>
      </div>

      <label class="toggle">
        <input v-model="form.enabled" type="checkbox" />
        <span>Enable automatic full-cluster backups for this instance</span>
      </label>

      <p v-if="errorMsg" role="alert" class="banner banner-error">{{ errorMsg }}</p>
      <p v-if="statusMsg" role="status" class="banner banner-ok">{{ statusMsg }}</p>

      <div class="actions-row">
        <button type="button" class="btn" :disabled="busy" @click="handleTest">
          Test Connection
        </button>
        <button type="button" class="btn btn-primary" :disabled="busy" @click="handleSave">
          {{ busy ? 'Working…' : 'Save Instance' }}
        </button>
      </div>
    </template>

    <p v-else class="muted small-note">
      Read-only: Admin token required to scan or register local PostgreSQL instances.
    </p>
  </section>
</template>
