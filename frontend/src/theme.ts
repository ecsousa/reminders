export type ThemeMode = 'light' | 'dark';

export const THEME_STORAGE_KEY = 'reminders-theme';

const DARK_MEDIA_QUERY = '(prefers-color-scheme: dark)';

export function getStoredTheme(): ThemeMode | null {
  try {
    const value = window.localStorage.getItem(THEME_STORAGE_KEY);
    if (value === 'light' || value === 'dark') {
      return value;
    }
  } catch {
    // Ignore storage access errors (e.g. private mode / blocked storage)
  }
  return null;
}

export function getSystemTheme(): ThemeMode {
  try {
    if (typeof window.matchMedia === 'function') {
      return window.matchMedia(DARK_MEDIA_QUERY).matches ? 'dark' : 'light';
    }
  } catch {
    // Fallback below
  }
  return 'light';
}

export function getEffectiveTheme(): ThemeMode {
  return getStoredTheme() ?? getSystemTheme();
}

export function applyThemeAttribute(theme: ThemeMode): void {
  document.documentElement.dataset.theme = theme;
  document.documentElement.style.colorScheme = theme;
}

export function saveThemePreference(theme: ThemeMode): void {
  try {
    window.localStorage.setItem(THEME_STORAGE_KEY, theme);
  } catch {
    // Ignore storage access errors
  }
  applyThemeAttribute(theme);
}

export function subscribeToSystemTheme(onChange: (theme: ThemeMode) => void): () => void {
  if (typeof window.matchMedia !== 'function') {
    return () => {};
  }
  const mql = window.matchMedia(DARK_MEDIA_QUERY);
  const handler = (event: MediaQueryListEvent) => {
    if (getStoredTheme() === null) {
      const next: ThemeMode = event.matches ? 'dark' : 'light';
      applyThemeAttribute(next);
      onChange(next);
    }
  };
  if (typeof mql.addEventListener === 'function') {
    mql.addEventListener('change', handler);
    return () => mql.removeEventListener('change', handler);
  }
  mql.addListener(handler);
  return () => mql.removeListener(handler);
}
