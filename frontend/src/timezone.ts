const FALLBACK_TIMEZONES: string[] = [
  'UTC',
  'America/New_York',
  'America/Chicago',
  'America/Denver',
  'America/Los_Angeles',
  'America/Anchorage',
  'Pacific/Honolulu',
  'America/Toronto',
  'America/Sao_Paulo',
  'Europe/London',
  'Europe/Lisbon',
  'Europe/Dublin',
  'Europe/Paris',
  'Europe/Berlin',
  'Europe/Madrid',
  'Europe/Rome',
  'Europe/Warsaw',
  'Europe/Amsterdam',
  'Europe/Stockholm',
  'Europe/Athens',
  'Asia/Dubai',
  'Asia/Kolkata',
  'Asia/Singapore',
  'Asia/Shanghai',
  'Asia/Tokyo',
  'Asia/Seoul',
  'Australia/Sydney',
  'Pacific/Auckland',
];

export function getSupportedTimezones(): string[] {
  try {
    const intlWithSupported = Intl as typeof Intl & {
      supportedValuesOf?: (key: string) => string[];
    };
    if (typeof intlWithSupported.supportedValuesOf === 'function') {
      const list = intlWithSupported.supportedValuesOf('timeZone');
      if (Array.isArray(list) && list.length > 0) {
        return list.includes('UTC') ? list : ['UTC', ...list];
      }
    }
  } catch {
    // Fallback below
  }
  return FALLBACK_TIMEZONES;
}

export function detectBrowserTimezone(): string | null {
  try {
    const tz = Intl.DateTimeFormat().resolvedOptions().timeZone;
    if (tz && typeof tz === 'string' && tz.trim().length > 0) {
      // Verify Intl accepts it
      new Intl.DateTimeFormat(undefined, { timeZone: tz });
      return tz.trim();
    }
  } catch {
    return null;
  }
  return null;
}

interface WallClockParts {
  year: number;
  month: number;
  day: number;
  hour: number;
  minute: number;
}

function getWallClockPartsInZone(date: Date, timeZone: string): WallClockParts {
  const formatter = new Intl.DateTimeFormat('en-CA', {
    timeZone,
    year: 'numeric',
    month: '2-digit',
    day: '2-digit',
    hour: '2-digit',
    minute: '2-digit',
    hourCycle: 'h23',
  });
  const parts = formatter.formatToParts(date);
  const getNum = (type: string): number => {
    const found = parts.find((p) => p.type === type)?.value;
    return found ? parseInt(found, 10) : 0;
  };
  return {
    year: getNum('year'),
    month: getNum('month'),
    day: getNum('day'),
    hour: getNum('hour') % 24,
    minute: getNum('minute'),
  };
}

function pad2(n: number): string {
  return n.toString().padStart(2, '0');
}

/**
 * Converts a canonical UTC string (`YYYY-MM-DDTHH:MMZ`) to a `YYYY-MM-DDTHH:MM` value
 * suitable for `<input type="datetime-local">` in the given IANA timezone.
 */
export function utcIsoToLocalInput(utcIso: string, timeZone: string): string {
  const date = new Date(utcIso);
  if (Number.isNaN(date.getTime())) {
    return '';
  }
  try {
    const p = getWallClockPartsInZone(date, timeZone);
    return `${p.year}-${pad2(p.month)}-${pad2(p.day)}T${pad2(p.hour)}:${pad2(p.minute)}`;
  } catch {
    const p = getWallClockPartsInZone(date, 'UTC');
    return `${p.year}-${pad2(p.month)}-${pad2(p.day)}T${pad2(p.hour)}:${pad2(p.minute)}`;
  }
}

/**
 * Converts a wall-clock `YYYY-MM-DDTHH:MM` string interpreted in `timeZone`
 * into a canonical UTC minute-precision string `YYYY-MM-DDTHH:MMZ`.
 */
export function localInputToUtcIso(localInput: string, timeZone: string): string | null {
  const match = /^(\d{4})-(\d{2})-(\d{2})T(\d{2}):(\d{2})$/.exec(localInput.trim());
  if (!match) {
    return null;
  }
  const year = parseInt(match[1], 10);
  const month = parseInt(match[2], 10);
  const day = parseInt(match[3], 10);
  const hour = parseInt(match[4], 10);
  const minute = parseInt(match[5], 10);

  const targetAsUtcMs = Date.UTC(year, month - 1, day, hour, minute, 0);
  let candidateMs = targetAsUtcMs;

  // Two-pass fixed-point adjustment handles DST transitions cleanly
  for (let i = 0; i < 2; i++) {
    const parts = getWallClockPartsInZone(new Date(candidateMs), timeZone);
    const representedAsUtcMs = Date.UTC(
      parts.year,
      parts.month - 1,
      parts.day,
      parts.hour,
      parts.minute,
      0
    );
    const diffMs = representedAsUtcMs - targetAsUtcMs;
    candidateMs -= diffMs;
  }

  const resolved = new Date(candidateMs);
  if (Number.isNaN(resolved.getTime())) {
    return null;
  }

  return `${resolved.getUTCFullYear()}-${pad2(resolved.getUTCMonth() + 1)}-${pad2(
    resolved.getUTCDate()
  )}T${pad2(resolved.getUTCHours())}:${pad2(resolved.getUTCMinutes())}Z`;
}

export function formatUtcForDisplay(utcIso: string, timeZone: string): string {
  const date = new Date(utcIso);
  if (Number.isNaN(date.getTime())) {
    return utcIso;
  }
  try {
    return new Intl.DateTimeFormat(undefined, {
      timeZone,
      month: 'short',
      day: 'numeric',
      hour: 'numeric',
      minute: '2-digit',
    }).format(date);
  } catch {
    return date.toLocaleString();
  }
}

export function getDefaultLocalDateTimeInput(timeZone: string): string {
  // Default to 1 hour from now, rounded to the minute
  const future = new Date(Date.now() + 60 * 60 * 1000);
  future.setSeconds(0, 0);
  return utcIsoToLocalInput(future.toISOString(), timeZone);
}
