export type EditableScheduleKind =
  | 'daily'
  | 'weekdays'
  | 'weekly'
  | 'every_hours'
  | 'every_minutes';

export interface EditableSchedule {
  kind: EditableScheduleKind;
  /** 24-hour HH:MM string for daily/weekdays/weekly */
  time: string;
  /** 0 = Sunday .. 6 = Saturday */
  weekday: number;
  /** 1..23 for every_hours */
  intervalHours: number;
  /** 5..59 for every_minutes */
  intervalMinutes: number;
}

const WEEKDAYS_ZH = [
  '周日',
  '周一',
  '周二',
  '周三',
  '周四',
  '周五',
  '周六',
] as const;
const WEEKDAYS_EN = [
  'Sundays',
  'Mondays',
  'Tuesdays',
  'Wednesdays',
  'Thursdays',
  'Fridays',
  'Saturdays',
] as const;

function isZhLocale(locale?: string): boolean {
  return (locale ?? '').toLowerCase().startsWith('zh');
}

export function formatTime12Hour(hour: number, minute: number): string {
  const safeHour = ((hour % 24) + 24) % 24;
  const safeMin = Math.max(0, Math.min(59, minute));
  const suffix = safeHour >= 12 ? 'PM' : 'AM';
  const hour12 = safeHour % 12 === 0 ? 12 : safeHour % 12;
  const minPadded = String(safeMin).padStart(2, '0');
  return `${hour12}:${minPadded} ${suffix}`;
}

export function formatTime24Hour(hour: number, minute: number): string {
  const safeHour = ((hour % 24) + 24) % 24;
  const safeMin = Math.max(0, Math.min(59, minute));
  return `${String(safeHour).padStart(2, '0')}:${String(safeMin).padStart(2, '0')}`;
}

function parseIntStrict(token: string): number | null {
  if (!/^\d+$/.test(token)) return null;
  const parsed = Number.parseInt(token, 10);
  return Number.isFinite(parsed) ? parsed : null;
}

function formatDayOfWeek(dow: number, zh: boolean): string {
  const idx = dow === 7 ? 0 : dow;
  if (zh) return `每${WEEKDAYS_ZH[idx] ?? '周日'}`;
  return WEEKDAYS_EN[idx] ?? 'Sundays';
}

/**
 * Converts a standard 5-field cron expression into concise, low-cognitive-load
 * human-readable text (e.g., `0 9 * * *` -> `每天 09:00` / `Daily 9:00 AM`).
 */
export function formatHumanSchedule(
  cron: string | null | undefined,
  locale?: string
): string {
  const trimmed = cron?.trim();
  if (!trimmed) return '';
  const zh = isZhLocale(locale);
  const parts = trimmed.split(/\s+/);
  if (parts.length !== 5) {
    return trimmed;
  }

  const [minPart, hourPart, domPart, monthPart, dowPart] = parts;

  // Every minute: * * * * *
  if (
    minPart === '*' &&
    hourPart === '*' &&
    domPart === '*' &&
    monthPart === '*' &&
    dowPart === '*'
  ) {
    return zh ? '每分钟' : 'Every minute';
  }

  // Every N minutes: */N * * * *
  if (
    minPart.startsWith('*/') &&
    hourPart === '*' &&
    domPart === '*' &&
    monthPart === '*' &&
    dowPart === '*'
  ) {
    const step = parseIntStrict(minPart.slice(2));
    if (step && step > 0) {
      return zh ? `每 ${step} 分钟` : `Every ${step} min`;
    }
  }

  const minute = parseIntStrict(minPart);
  if (minute === null || minute < 0 || minute > 59) {
    return trimmed;
  }

  // Hourly: 0 * * * * or M * * * *
  if (
    hourPart === '*' &&
    domPart === '*' &&
    monthPart === '*' &&
    dowPart === '*'
  ) {
    if (minute === 0) {
      return zh ? '每小时' : 'Hourly';
    }
    return zh
      ? `每小时 :${String(minute).padStart(2, '0')}`
      : `Hourly at :${String(minute).padStart(2, '0')}`;
  }

  // Every N hours: 0 */N * * *
  if (
    hourPart.startsWith('*/') &&
    domPart === '*' &&
    monthPart === '*' &&
    dowPart === '*'
  ) {
    const step = parseIntStrict(hourPart.slice(2));
    if (step && step > 0) {
      return zh
        ? `每 ${step} 小时`
        : step === 1
          ? 'Hourly'
          : `Every ${step} hours`;
    }
  }

  const hour = parseIntStrict(hourPart);
  if (hour === null || hour < 0 || hour > 23) {
    return trimmed;
  }

  const timeLabel = zh
    ? formatTime24Hour(hour, minute)
    : formatTime12Hour(hour, minute);

  // Daily: M H * * *
  if (domPart === '*' && monthPart === '*' && dowPart === '*') {
    return zh ? `每天 ${timeLabel}` : `Daily ${timeLabel}`;
  }

  // Weekdays: M H * * 1-5
  if (domPart === '*' && monthPart === '*' && dowPart === '1-5') {
    return zh ? `工作日 ${timeLabel}` : `Weekdays ${timeLabel}`;
  }

  // Single weekday: M H * * D (0-7)
  if (domPart === '*' && monthPart === '*') {
    const dow = parseIntStrict(dowPart);
    if (dow !== null && dow >= 0 && dow <= 7) {
      return `${formatDayOfWeek(dow, zh)} ${timeLabel}`;
    }
  }

  // Monthly: M H D * *
  if (monthPart === '*' && dowPart === '*') {
    const dom = parseIntStrict(domPart);
    if (dom !== null && dom >= 1 && dom <= 31) {
      return zh
        ? `每月 ${dom} 日 ${timeLabel}`
        : `Monthly day ${dom}, ${timeLabel}`;
    }
  }

  return trimmed;
}

export function formatHumanInterval(
  everySeconds: number,
  locale?: string
): string {
  const zh = isZhLocale(locale);
  if (!Number.isFinite(everySeconds) || everySeconds <= 0) {
    return zh ? '定时触发' : 'Scheduled';
  }
  if (everySeconds % 86400 === 0) {
    const days = everySeconds / 86400;
    return zh ? `每 ${days} 天` : days === 1 ? 'Daily' : `Every ${days} days`;
  }
  if (everySeconds % 3600 === 0) {
    const hours = everySeconds / 3600;
    return zh
      ? `每 ${hours} 小时`
      : hours === 1
        ? 'Hourly'
        : `Every ${hours} hours`;
  }
  if (everySeconds % 60 === 0) {
    const mins = everySeconds / 60;
    return zh
      ? `每 ${mins} 分钟`
      : mins === 1
        ? 'Every minute'
        : `Every ${mins} min`;
  }
  return zh ? `每 ${everySeconds} 秒` : `Every ${everySeconds}s`;
}

export function parseEditableSchedule(
  cron: string | null | undefined
): EditableSchedule {
  const fallback: EditableSchedule = {
    kind: 'daily',
    time: '09:00',
    weekday: 1,
    intervalHours: 6,
    intervalMinutes: 30,
  };
  const trimmed = cron?.trim();
  if (!trimmed) return fallback;
  const parts = trimmed.split(/\s+/);
  if (parts.length !== 5) return fallback;

  const [minPart, hourPart, domPart, monthPart, dowPart] = parts;

  if (
    minPart.startsWith('*/') &&
    hourPart === '*' &&
    domPart === '*' &&
    monthPart === '*' &&
    dowPart === '*'
  ) {
    const step = parseIntStrict(minPart.slice(2));
    if (step && step >= 1 && step <= 59) {
      return { ...fallback, kind: 'every_minutes', intervalMinutes: step };
    }
  }

  const minute = parseIntStrict(minPart);
  if (minute === null || minute < 0 || minute > 59) return fallback;

  if (
    hourPart === '*' &&
    domPart === '*' &&
    monthPart === '*' &&
    dowPart === '*'
  ) {
    return { ...fallback, kind: 'every_hours', intervalHours: 1 };
  }

  if (
    hourPart.startsWith('*/') &&
    domPart === '*' &&
    monthPart === '*' &&
    dowPart === '*'
  ) {
    const step = parseIntStrict(hourPart.slice(2));
    if (step && step >= 1 && step <= 23) {
      return { ...fallback, kind: 'every_hours', intervalHours: step };
    }
  }

  const hour = parseIntStrict(hourPart);
  if (hour === null || hour < 0 || hour > 23) return fallback;

  const time = `${String(hour).padStart(2, '0')}:${String(minute).padStart(2, '0')}`;

  if (domPart === '*' && monthPart === '*' && dowPart === '1-5') {
    return { ...fallback, kind: 'weekdays', time };
  }

  if (domPart === '*' && monthPart === '*') {
    const dow = parseIntStrict(dowPart);
    if (dow !== null && dow >= 0 && dow <= 7) {
      return {
        ...fallback,
        kind: 'weekly',
        time,
        weekday: dow === 7 ? 0 : dow,
      };
    }
  }

  return { ...fallback, kind: 'daily', time };
}

export function buildCronFromEditableSchedule(spec: EditableSchedule): string {
  const [rawHour = '9', rawMin = '0'] = spec.time.split(':');
  const hour = Math.max(0, Math.min(23, parseIntStrict(rawHour) ?? 9));
  const minute = Math.max(0, Math.min(59, parseIntStrict(rawMin) ?? 0));

  switch (spec.kind) {
    case 'every_minutes': {
      const mins = Math.max(1, Math.min(59, Math.round(spec.intervalMinutes)));
      return `*/${mins} * * * *`;
    }
    case 'every_hours': {
      const hours = Math.max(1, Math.min(23, Math.round(spec.intervalHours)));
      return hours === 1 ? '0 * * * *' : `0 */${hours} * * *`;
    }
    case 'weekdays':
      return `${minute} ${hour} * * 1-5`;
    case 'weekly': {
      const dow = ((Math.round(spec.weekday) % 7) + 7) % 7;
      return `${minute} ${hour} * * ${dow}`;
    }
    case 'daily':
    default:
      return `${minute} ${hour} * * *`;
  }
}

export function parseEditableScheduleFromInterval(
  everySeconds: number
): EditableSchedule {
  const fallback: EditableSchedule = {
    kind: 'every_minutes',
    time: '09:00',
    weekday: 1,
    intervalHours: 6,
    intervalMinutes: 30,
  };
  if (!Number.isFinite(everySeconds) || everySeconds <= 0) {
    return fallback;
  }
  if (everySeconds >= 3600 && everySeconds % 3600 === 0) {
    const hours = Math.max(1, Math.min(23, Math.round(everySeconds / 3600)));
    return {
      ...fallback,
      kind: 'every_hours',
      intervalHours: hours,
    };
  }
  const minutes = Math.round(everySeconds / 60);
  if (minutes >= 1 && minutes <= 59) {
    return {
      ...fallback,
      kind: 'every_minutes',
      intervalMinutes: minutes,
    };
  }
  const hours = Math.max(1, Math.min(23, Math.round(everySeconds / 3600)));
  return {
    ...fallback,
    kind: 'every_hours',
    intervalHours: hours,
  };
}

export function buildIntervalSecondsFromEditableSchedule(
  spec: EditableSchedule
): number | null {
  switch (spec.kind) {
    case 'every_minutes': {
      const mins = Math.max(1, Math.min(59, Math.round(spec.intervalMinutes)));
      return mins * 60;
    }
    case 'every_hours': {
      const hours = Math.max(1, Math.min(23, Math.round(spec.intervalHours)));
      return hours * 3600;
    }
    default:
      return null;
  }
}
