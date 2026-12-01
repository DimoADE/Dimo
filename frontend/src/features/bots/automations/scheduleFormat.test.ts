import { describe, expect, it } from 'vitest';

import {
  buildCronFromEditableSchedule,
  formatHumanInterval,
  formatHumanSchedule,
  parseEditableSchedule,
} from './scheduleFormat';

describe('scheduleFormat', () => {
  it('formats common cron expressions into human-readable Chinese labels', () => {
    expect(formatHumanSchedule('0 9 * * *', 'zh-CN')).toBe('每天 9:00 AM');
    expect(formatHumanSchedule('30 14 * * *', 'zh-CN')).toBe('每天 2:30 PM');
    expect(formatHumanSchedule('0 9 * * 1-5', 'zh-CN')).toBe('工作日 9:00 AM');
    expect(formatHumanSchedule('0 3 * * 0', 'zh-CN')).toBe('每周日 3:00 AM');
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
});
