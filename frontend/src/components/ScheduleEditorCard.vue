<script setup lang="ts">
import { computed, onUnmounted, reactive, ref, watch } from 'vue';
import { ApiError, previewSchedule, resetSchedule, updateSchedule } from '../api/backupApi';
import { BackupOverviewDto, SchedulePreviewDto } from '../types/backup';
import {
  buildCronFromState,
  COMMON_TIMEZONES,
  CronBuilderState,
  detectBrowserTimezone,
  FrequencyMode,
  getOtherIanaTimezones,
  parseCronToBuilderState,
  SCHEDULE_PRESETS,
  WEEKDAY_OPTIONS,
} from '../utils/cronBuilder';
import { formatUtcTimestamp } from '../utils/format';

const props = defineProps<{
  overview: BackupOverviewDto;
  token: string;
}>();

const emit = defineEmits<{
  updated: [];
}>();

const builder = reactive<CronBuilderState>(parseCronToBuilderState(props.overview.schedule_cron));
const selectedTimezone = ref(props.overview.schedule_timezone);
const browserTz = detectBrowserTimezone();
const otherTimezones = getOtherIanaTimezones();
const preview = ref<SchedulePreviewDto | null>(null);
const previewError = ref('');
const actionError = ref('');
const statusMessage = ref('');
const saving = ref(false);
let debounceTimer: number | null = null;
let previewSeq = 0;

const generatedCron = computed(() => buildCronFromState(builder));
const hasChanges = computed(
  () =>
    generatedCron.value !== props.overview.schedule_cron ||
    selectedTimezone.value !== props.overview.schedule_timezone,
);
const canSave = computed(
  () =>
    props.overview.can_manage_schedule &&
    !saving.value &&
    previewError.value === '' &&
    generatedCron.value.length >= 9 &&
    hasChanges.value,
);

watch(
  () => [props.overview.schedule_cron, props.overview.schedule_timezone] as const,
  ([nextCron, nextTz]) => {
    Object.assign(builder, parseCronToBuilderState(nextCron));
    selectedTimezone.value = nextTz;
  },
);

watch(
  [generatedCron, selectedTimezone],
  ([nextCron, nextTz]) => {
    if (!props.overview.can_manage_schedule) return;
    if (debounceTimer !== null) window.clearTimeout(debounceTimer);
    previewError.value = '';
    const seq = ++previewSeq;
    debounceTimer = window.setTimeout(async () => {
      try {
        const res = await previewSchedule(props.token, nextCron, nextTz);
        if (seq !== previewSeq) return;
        preview.value = res;
        previewError.value = '';
      } catch (err) {
        if (seq !== previewSeq) return;
        preview.value = null;
        previewError.value =
          err instanceof ApiError || err instanceof Error ? err.message : 'Invalid cron schedule';
      }
    }, 150);
  },
  { immediate: true },
);

onUnmounted(() => {
  if (debounceTimer !== null) window.clearTimeout(debounceTimer);
});

function setFrequency(nextMode: FrequencyMode): void {
  if (nextMode === 'custom') {
    builder.customCron = buildCronFromState(builder);
  }
  builder.mode = nextMode;
  actionError.value = '';
  statusMessage.value = '';
}

function applyPreset(cron: string): void {
  Object.assign(builder, parseCronToBuilderState(cron));
  actionError.value = '';
  statusMessage.value = '';
}

function useMyTimezone(): void {
  selectedTimezone.value = browserTz;
  actionError.value = '';
  statusMessage.value = '';
}

function toggleWeekday(day: number): void {
  const exists = builder.weekdays.includes(day);
  if (exists && builder.weekdays.length === 1) return;
  builder.weekdays = exists
    ? builder.weekdays.filter((d) => d !== day)
    : [...builder.weekdays, day].sort((a, b) => a - b);
  actionError.value = '';
  statusMessage.value = '';
}

async function handleSave(): Promise<void> {
  saving.value = true;
  actionError.value = '';
  statusMessage.value = '';
  try {
    const saved = await updateSchedule(props.token, generatedCron.value, selectedTimezone.value);
    statusMessage.value = `Schedule updated to "${saved.description}" (${saved.cron_expr}). Changes take effect immediately without restarting.`;
    emit('updated');
  } catch (err) {
    actionError.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Failed to save schedule';
  } finally {
    saving.value = false;
  }
}

async function handleReset(): Promise<void> {
  saving.value = true;
  actionError.value = '';
  statusMessage.value = '';
  try {
    const res = await resetSchedule(props.token);
    Object.assign(builder, parseCronToBuilderState(res.cron_expr));
    selectedTimezone.value = res.timezone;
    statusMessage.value = `Schedule reset to config default "${res.description}" (${res.cron_expr}).`;
    emit('updated');
  } catch (err) {
    actionError.value =
      err instanceof ApiError || err instanceof Error ? err.message : 'Failed to reset schedule';
  } finally {
    saving.value = false;
  }
}
</script>

<template>
  <section class="card schedule-card" aria-labelledby="schedule-heading">
    <div class="toolbar">
      <div>
        <h2 id="schedule-heading">Automated Backup Schedule</h2>
        <p class="muted small-note">
          Evaluated live every minute in your selected timezone — saved changes apply automatically without restart.
        </p>
      </div>
      <span
        class="badge"
        :class="overview.schedule_source === 'database' ? 'badge-running' : 'badge-succeeded'"
      >
        {{ overview.schedule_source === 'database' ? 'Custom Override' : 'Config Default' }}
      </span>
    </div>

    <div class="schedule-summary">
      <div class="summary-main">
        <strong>{{ overview.schedule_description }}</strong>
        <span class="muted">
          Active cron: <code>{{ overview.schedule_cron }}</code> ({{ overview.schedule_timezone }})
        </span>
      </div>
      <div class="next-runs">
        <span class="muted small-note">Next scheduled runs ({{ overview.schedule_timezone }}):</span>
        <ul class="run-times">
          <li v-for="(localTs, idx) in overview.schedule_next_runs_local" :key="localTs">
            <code>{{ localTs }}</code>
            <span v-if="overview.schedule_timezone !== 'UTC' && overview.schedule_next_runs_utc[idx]" class="muted">
              ({{ formatUtcTimestamp(overview.schedule_next_runs_utc[idx]) }})
            </span>
          </li>
        </ul>
      </div>
    </div>

    <template v-if="overview.can_manage_schedule">
      <div class="preset-section">
        <span class="field-label">Quick Presets</span>
        <div class="chip-row">
          <button
            v-for="preset in SCHEDULE_PRESETS"
            :key="preset.id"
            type="button"
            class="btn btn-chip"
            :class="{ 'btn-chip-active': generatedCron === preset.cron }"
            :aria-pressed="generatedCron === preset.cron"
            @click="applyPreset(preset.cron)"
          >
            {{ preset.label }}
          </button>
        </div>
      </div>

      <div class="tz-row">
        <label class="field tz-field">
          <span>Schedule Timezone</span>
          <select v-model="selectedTimezone">
            <optgroup label="Common">
              <option v-for="tz in COMMON_TIMEZONES" :key="tz" :value="tz">{{ tz }}</option>
            </optgroup>
            <optgroup v-if="otherTimezones.length > 0" label="All IANA Timezones">
              <option v-for="tz in otherTimezones" :key="tz" :value="tz">{{ tz }}</option>
            </optgroup>
          </select>
        </label>
        <button type="button" class="btn btn-small tz-btn" @click="useMyTimezone">
          Use My Timezone ({{ browserTz }})
        </button>
      </div>

      <div class="builder-grid">
        <label class="field">
          <span>Frequency</span>
          <select
            :value="builder.mode"
            @change="setFrequency(($event.target as HTMLSelectElement).value as FrequencyMode)"
          >
            <option value="daily">Every day</option>
            <option value="weekdays">Weekdays (Mon–Fri)</option>
            <option value="weekly">Specific days of week</option>
            <option value="monthly">Monthly on specific day</option>
            <option value="custom">Custom 6-field cron</option>
          </select>
        </label>

        <template v-if="builder.mode !== 'custom'">
          <label class="field">
            <span>Hour</span>
            <select v-model.number="builder.hour">
              <option v-for="h in 24" :key="h - 1" :value="h - 1">
                {{ String(h - 1).padStart(2, '0') }}
              </option>
            </select>
          </label>

          <label class="field">
            <span>Minute</span>
            <select v-model.number="builder.minute">
              <option v-for="m in 60" :key="m - 1" :value="m - 1">
                {{ String(m - 1).padStart(2, '0') }}
              </option>
            </select>
          </label>

          <label v-if="builder.mode === 'monthly'" class="field">
            <span>Day of Month</span>
            <select v-model.number="builder.dayOfMonth">
              <option v-for="d in 28" :key="d" :value="d">Day {{ d }}</option>
            </select>
          </label>
        </template>

        <label v-else class="field field-wide">
          <span>Custom Cron (6-field)</span>
          <input
            v-model="builder.customCron"
            type="text"
            placeholder="0 0 2 * * *"
            autocomplete="off"
          />
          <small class="muted">Format: sec (fixed 0–59) min hour day month weekday in {{ selectedTimezone }}</small>
        </label>
      </div>

      <div v-if="builder.mode === 'weekly'" class="preset-section">
        <span class="field-label">Days of Week ({{ selectedTimezone }})</span>
        <div class="chip-row">
          <button
            v-for="day in WEEKDAY_OPTIONS"
            :key="day.value"
            type="button"
            class="btn btn-chip"
            :class="{ 'btn-chip-active': builder.weekdays.includes(day.value) }"
            :aria-pressed="builder.weekdays.includes(day.value)"
            @click="toggleWeekday(day.value)"
          >
            {{ day.label }}
          </button>
        </div>
      </div>

      <div v-if="previewError" role="alert" class="banner banner-error">
        {{ previewError }}
      </div>
      <div v-else-if="preview" class="preview-box">
        <div>
          <strong>Live Preview:</strong> {{ preview.description }}
          <span class="muted">(<code>{{ preview.cron_expr }}</code>)</span>
        </div>
        <div class="muted small-note">
          Upcoming ({{ preview.timezone }}): {{ preview.next_runs_local.join(' · ') }}
        </div>
      </div>

      <p v-if="actionError" role="alert" class="banner banner-error">{{ actionError }}</p>
      <p v-if="statusMessage" role="status" class="banner banner-ok">{{ statusMessage }}</p>

      <div class="actions-row">
        <button type="button" class="btn btn-primary" :disabled="!canSave" @click="handleSave">
          {{ saving ? 'Saving…' : 'Save Schedule' }}
        </button>
        <button
          v-if="overview.schedule_source === 'database'"
          type="button"
          class="btn"
          :disabled="saving"
          @click="handleReset"
        >
          Reset to Default ({{ overview.schedule_default_cron }} UTC)
        </button>
      </div>
      <p class="muted small-note">
        Scheduled runs deduplicate once per UTC calendar day per source label.
      </p>
    </template>

    <p v-else class="muted small-note">
      Read-only: Admin token required to change schedule.
    </p>
  </section>
</template>
