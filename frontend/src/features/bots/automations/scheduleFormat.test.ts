import { describe, expect, it } from 'vitest';

import {
  buildCronFromEditableSchedule,
  buildIntervalSecondsFromEditableSchedule,
  formatHumanInterval,
  formatHumanSchedule,
  parseEditableSchedule,
  parseEditableScheduleFromInterval,
} from './scheduleFormat';

describe('scheduleFormat', () => {
  it('formats common cron expressions into human-readable Chinese labels in 24-hour format', () => {
    expect(formatHumanSchedule('0 9 * * *', 'zh-CN')).toBe('每天 09:00');
    expect(formatHumanSchedule('30 14 * * *', 'zh-CN')).toBe('每天 14:30');
    expect(formatHumanSchedule('0 9 * * 1-5', 'zh-CN')).toBe('工作日 09:00');
    expect(formatHumanSchedule('0 3 * * 0', 'zh-CN')).toBe('每周日 03:00');
    expect(formatHumanSchedule('0 */6 * * *', 'zh-CN')).toBe('每 6 小时');
    expect(formatHumanSchedule('*/15 * * * *', 'zh-CN')).toBe('每 15 分钟');
    expect(formatHumanSchedule('0 * * * *', 'zh-CN')).toBe('每小时');
  });

  it('formats common cron expressions into human-readable English labels', () => {
    expect(formatHumanSchedule('0 9 * * *', 'en')).toBe('Daily 9:00 AM');
    expect(formatHumanSchedule('0 3 * * *', 'en')).toBe('Daily 3:00 AM');
    expect(formatHumanSchedule('0 9 * * 1-5', 'en')).toBe('Weekdays 9:00 AM');
    expect(formatHumanSchedule('0 3 * * 0', 'en')).toBe('Sundays 3:00 AM');
    expect(formatHumanSchedule('0 */6 * * *', 'en')).toBe('Every 6 hours');
    expect(formatHumanSchedule('*/15 * * * *', 'en')).toBe('Every 15 min');
    expect(formatHumanSchedule('0 * * * *', 'en')).toBe('Hourly');
  });

  it('formats interval seconds cleanly in both locales', () => {
    expect(formatHumanInterval(3600, 'en')).toBe('Hourly');
    expect(formatHumanInterval(3600 * 6, 'zh-CN')).toBe('每 6 小时');
    expect(formatHumanInterval(900, 'en')).toBe('Every 15 min');
    expect(formatHumanInterval(86400, 'zh-CN')).toBe('每 1 天');
  });

  it('round-trips EditableSchedule to and from standard 5-field cron', () => {
    const cases = [
      '0 9 * * *',
      '30 18 * * 1-5',
      '0 3 * * 0',
      '0 */6 * * *',
      '0 * * * *',
      '*/15 * * * *',
    ];

    for (const cron of cases) {
      const parsed = parseEditableSchedule(cron);
      expect(buildCronFromEditableSchedule(parsed)).toBe(cron);
    }
  });

  it('round-trips interval seconds through EditableSchedule without coercing to daily cron', () => {
    const fifteenMin = parseEditableScheduleFromInterval(900);
    expect(fifteenMin.kind).toBe('every_minutes');
    expect(fifteenMin.intervalMinutes).toBe(15);
    expect(buildIntervalSecondsFromEditableSchedule(fifteenMin)).toBe(900);

    const fourHours = parseEditableScheduleFromInterval(4 * 3600);
    expect(fourHours.kind).toBe('every_hours');
    expect(fourHours.intervalHours).toBe(4);
    expect(buildIntervalSecondsFromEditableSchedule(fourHours)).toBe(14400);

    expect(
      buildIntervalSecondsFromEditableSchedule(
        parseEditableSchedule('0 9 * * *')
      )
    ).toBeNull();
  });
});
