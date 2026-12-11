export type FrequencyMode = 'daily' | 'weekdays' | 'weekly' | 'monthly' | 'custom';

export interface CronBuilderState {
  mode: FrequencyMode;
  hour: number;
  minute: number;
  weekdays: number[];
  dayOfMonth: number;
  customCron: string;
}

export interface SchedulePreset {
  id: string;
  label: string;
  cron: string;
}

export const SCHEDULE_PRESETS: SchedulePreset[] = [
  { id: 'daily_02', label: 'Daily 02:00', cron: '0 0 2 * * *' },
  { id: 'daily_00', label: 'Daily 00:00', cron: '0 0 0 * * *' },
  { id: 'daily_04', label: 'Daily 04:00', cron: '0 0 4 * * *' },
  { id: 'weekdays_02', label: 'Weekdays 02:00', cron: '0 0 2 * * MON-FRI' },
  { id: 'weekly_sun_03', label: 'Sundays 03:00', cron: '0 0 3 * * 0' },
  { id: 'monthly_1_02', label: 'Monthly 1st 02:00', cron: '0 0 2 1 * *' },
];

export const COMMON_TIMEZONES: string[] = [
  'UTC',
  'America/New_York',
  'America/Chicago',
  'America/Denver',
  'America/Los_Angeles',
  'Europe/London',
  'Europe/Berlin',
  'Europe/Paris',
  'Asia/Tehran',
  'Asia/Dubai',
  'Asia/Kolkata',
  'Asia/Singapore',
  'Asia/Tokyo',
  'Australia/Sydney',
];

export function detectBrowserTimezone(): string {
  try {
    return Intl.DateTimeFormat().resolvedOptions().timeZone || 'UTC';
  } catch {
    return 'UTC';
  }
}

export function getOtherIanaTimezones(): string[] {
  const common = new Set(COMMON_TIMEZONES);
  const intlAny = Intl as unknown as { supportedValuesOf?: (key: string) => string[] };
  if (typeof intlAny.supportedValuesOf === 'function') {
    return intlAny.supportedValuesOf('timeZone').filter((tz) => !common.has(tz));
  }
  return [];
}

export const WEEKDAY_OPTIONS: Array<{ value: number; label: string }> = [
  { value: 0, label: 'Sun' },
  { value: 1, label: 'Mon' },
  { value: 2, label: 'Tue' },
  { value: 3, label: 'Wed' },
  { value: 4, label: 'Thu' },
  { value: 5, label: 'Fri' },
  { value: 6, label: 'Sat' },
];

const WEEKDAY_NAME_MAP: Record<string, number> = {
  SUN: 0,
  MON: 1,
  TUE: 2,
  WED: 3,
  THU: 4,
  FRI: 5,
  SAT: 6,
};

function parsePlainInt(token: string, min: number, max: number): number | null {
  if (!/^\d+$/.test(token)) return null;
  const val = Number(token);
  return val >= min && val <= max ? val : null;
}

function parseWeekdayList(token: string): number[] | null {
  const upper = token.toUpperCase();
  const parts = upper.split(',');
  const out = new Set<number>();
  for (const part of parts) {
    const named = WEEKDAY_NAME_MAP[part];
    if (named !== undefined) {
      out.add(named);
      continue;
    }
    const num = parsePlainInt(part, 0, 7);
    if (num === null) return null;
    out.add(num === 7 ? 0 : num);
  }
  return [...out].sort((a, b) => a - b);
}

export function parseCronToBuilderState(cron: string): CronBuilderState {
  const trimmed = cron.trim();
  const tokens = trimmed.split(/\s+/);
  const validLen = tokens.length === 6 || (tokens.length === 7 && tokens[6] === '*');
  if (validLen) {
    const sec = parsePlainInt(tokens[0], 0, 59);
    const minute = parsePlainInt(tokens[1], 0, 59);
    const hour = parsePlainInt(tokens[2], 0, 23);
    const dom = tokens[3] === '?' ? '*' : tokens[3];
    const month = tokens[4];
    const dow = tokens[5] === '?' ? '*' : tokens[5];

    if (sec === 0 && minute !== null && hour !== null && month === '*') {
      if (dom === '*' && dow === '*') {
        return { mode: 'daily', hour, minute, weekdays: [1, 3, 5], dayOfMonth: 1, customCron: trimmed };
      }
      if (dom === '*' && (dow === '1-5' || dow.toUpperCase() === 'MON-FRI')) {
        return {
          mode: 'weekdays',
          hour,
          minute,
          weekdays: [1, 2, 3, 4, 5],
          dayOfMonth: 1,
          customCron: trimmed,
        };
      }
      if (dom === '*') {
        const days = parseWeekdayList(dow);
        if (days && days.length > 0) {
          return { mode: 'weekly', hour, minute, weekdays: days, dayOfMonth: 1, customCron: trimmed };
        }
      }
      const domNum = parsePlainInt(dom, 1, 28);
      if (dow === '*' && domNum !== null) {
        return { mode: 'monthly', hour, minute, weekdays: [1], dayOfMonth: domNum, customCron: trimmed };
      }
    }
  }
  return {
    mode: 'custom',
    hour: 2,
    minute: 0,
    weekdays: [1, 3, 5],
    dayOfMonth: 1,
    customCron: trimmed,
  };
}

export function buildCronFromState(state: CronBuilderState): string {
  switch (state.mode) {
    case 'daily':
      return `0 ${state.minute} ${state.hour} * * *`;
    case 'weekdays':
      return `0 ${state.minute} ${state.hour} * * MON-FRI`;
    case 'weekly': {
      const days = state.weekdays.length > 0 ? [...state.weekdays].sort((a, b) => a - b).join(',') : '*';
      return `0 ${state.minute} ${state.hour} * * ${days}`;
    }
    case 'monthly':
      return `0 ${state.minute} ${state.hour} ${state.dayOfMonth} * *`;
    case 'custom':
      return state.customCron.trim();
  }
}

export function formatLocalEquivalent(hourUtc: number, minuteUtc: number): string {
  const now = new Date();
  const sample = new Date(Date.UTC(now.getUTCFullYear(), now.getUTCMonth(), now.getUTCDate(), hourUtc, minuteUtc, 0));
  return new Intl.DateTimeFormat(undefined, {
    hour: '2-digit',
    minute: '2-digit',
    hour12: false,
    timeZoneName: 'short',
  }).format(sample);
}
