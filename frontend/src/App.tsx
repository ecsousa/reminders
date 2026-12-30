import React, { useState, useEffect, useCallback, useRef, useMemo } from 'react';
import axios from 'axios';
import EditReminderModal, {
  type ReminderItem,
  type ReminderUpdatePayload,
} from './EditReminderModal';
import ConfirmModal from './ConfirmModal';
import {
  AlertTriangleIcon,
  CheckIcon,
  ClockIcon,
  CopyIcon,
  EyeIcon,
  EyeOffIcon,
  GearIcon,
  HomeIcon,
  MoonIcon,
  RepeatIcon,
  SunIcon,
  TrashIcon,
} from './Icons';
import {
  detectBrowserTimezone,
  formatUtcForDisplay,
  getSupportedTimezones,
} from './timezone';
import {
  applyThemeAttribute,
  getEffectiveTheme,
  saveThemePreference,
  subscribeToSystemTheme,
  type ThemeMode,
} from './theme';

interface UserInfo {
  username: string;
  name: string;
  auth_mode: 'oidc' | 'dev';
}

interface UserConfig {
  api_key: string | null;
  api_key_last_used_time: string | null;
  notification_url: string | null;
  timezone: string | null;
  needs_rotation: boolean;
}

type ActiveRoute = 'reminders' | 'config';

const DAY_LABELS: Record<string, string> = {
  mon: 'Mon',
  tue: 'Tue',
  wed: 'Wed',
  thu: 'Thu',
  fri: 'Fri',
  sat: 'Sat',
  sun: 'Sun',
};

const getRouteFromPath = (pathname: string): ActiveRoute => {
  return pathname === '/config' || pathname.startsWith('/config/') ? 'config' : 'reminders';
};

const isValidHttpUrl = (value: string): boolean => {
  try {
    const parsed = new URL(value);
    return (parsed.protocol === 'http:' || parsed.protocol === 'https:') && Boolean(parsed.hostname);
  } catch {
    return false;
  }
};

const formatScheduleBadge = (reminder: ReminderItem, timeZone: string): string | null => {
  switch (reminder.trigger_type) {
    case 'webhook_not_before': {
      const when = reminder.trigger_at
        ? formatUtcForDisplay(reminder.trigger_at, timeZone)
        : 'unspecified';
      return `When home · Not before ${when}`;
    }
    case 'scheduled': {
      const when = reminder.trigger_at
        ? formatUtcForDisplay(reminder.trigger_at, timeZone)
        : 'unspecified';
      return `Scheduled · ${when}`;
    }
    case 'recurring': {
      const days =
        reminder.recurrence_days && reminder.recurrence_days.length === 7
          ? 'Every day'
          : (reminder.recurrence_days || []).map((d) => DAY_LABELS[d] || d).join(', ');
      const time = reminder.recurrence_time || '';
      return `Recurring · ${days} at ${time}`;
    }
    default:
      return null;
  }
};

const formatReminderCount = (count: number): string => {
  if (count === 0) return 'No reminders';
  if (count === 1) return '1 reminder';
  return `${count} reminders`;
};

const appVersion = (process.env.REACT_APP_VERSION || '').trim() || 'local build';

const App: React.FC = () => {
  const [theme, setTheme] = useState<ThemeMode>(() => getEffectiveTheme());
  const [route, setRoute] = useState<ActiveRoute>(() => getRouteFromPath(window.location.pathname));
  const [userInfo, setUserInfo] = useState<UserInfo | null>(null);
  const [reminders, setReminders] = useState<ReminderItem[]>([]);
  const [newMessage, setNewMessage] = useState('');
  const [addingReminder, setAddingReminder] = useState(false);
  const [addError, setAddError] = useState<string | null>(null);
  const [editingReminder, setEditingReminder] = useState<ReminderItem | null>(null);

  // Delete confirmation state
  const [deleteTarget, setDeleteTarget] = useState<{
    reminder: ReminderItem;
    fromEditModal: boolean;
  } | null>(null);
  const [deletingReminder, setDeletingReminder] = useState(false);
  const [deleteError, setDeleteError] = useState<string | null>(null);

  // Config page state
  const [config, setConfig] = useState<UserConfig | null>(null);
  const [configLoading, setConfigLoading] = useState(false);
  const [configError, setConfigError] = useState<string | null>(null);
  const [showApiKey, setShowApiKey] = useState(false);
  const [copiedKey, setCopiedKey] = useState(false);
  const [copiedCurl, setCopiedCurl] = useState(false);
  const [rotateConfirmOpen, setRotateConfirmOpen] = useState(false);
  const [rotatingKey, setRotatingKey] = useState(false);
  const [rotateError, setRotateError] = useState<string | null>(null);

  const [notificationUrl, setNotificationUrl] = useState('');
  const [savingUrl, setSavingUrl] = useState(false);
  const [urlFeedback, setUrlFeedback] = useState<{
    type: 'success' | 'error';
    message: string;
  } | null>(null);

  const [timezone, setTimezone] = useState('UTC');
  const [savingTimezone, setSavingTimezone] = useState(false);
  const [timezoneFeedback, setTimezoneFeedback] = useState<{
    type: 'success' | 'error';
    message: string;
  } | null>(null);

  const redirectingToLoginRef = useRef(false);
  const autoSavedTzRef = useRef(false);
  const initialConfigRouteLoadRef = useRef(true);

  const supportedTimezones = useMemo(() => getSupportedTimezones(), []);
  const activeTimezone = config?.timezone || 'UTC';

  useEffect(() => {
    applyThemeAttribute(theme);
    return subscribeToSystemTheme((nextTheme) => {
      setTheme(nextTheme);
    });
  }, [theme]);

  const handleToggleTheme = () => {
    const next: ThemeMode = theme === 'dark' ? 'light' : 'dark';
    saveThemePreference(next);
    setTheme(next);
  };

  useEffect(() => {
    const interceptorId = axios.interceptors.response.use(
      (response) => response,
      (error) => {
        const status = error?.response?.status;
        const reqUrl: string = error?.config?.url || '';
        if (status === 401 && reqUrl.startsWith('/api') && !redirectingToLoginRef.current) {
          redirectingToLoginRef.current = true;
          const next = `${window.location.pathname}${window.location.search}`;
          const loginUrl =
            next && next !== '/'
              ? `/auth/login?next=${encodeURIComponent(next)}`
              : '/auth/login';
          window.location.assign(loginUrl);
        }
        return Promise.reject(error);
      }
    );
    return () => {
      axios.interceptors.response.eject(interceptorId);
    };
  }, []);

  useEffect(() => {
    const onPopState = () => {
      setRoute(getRouteFromPath(window.location.pathname));
    };
    window.addEventListener('popstate', onPopState);
    return () => window.removeEventListener('popstate', onPopState);
  }, []);

  const navigate = (target: ActiveRoute) => {
    const nextPath = target === 'config' ? '/config' : '/';
    if (window.location.pathname !== nextPath) {
      window.history.pushState({}, '', nextPath);
    }
    setRoute(target);
  };

  const fetchUserInfo = useCallback(async () => {
    try {
      const response = await axios.get<UserInfo>('/api/user-info');
      setUserInfo(response.data);
    } catch (error) {
      console.error('Error fetching user info:', error);
    }
  }, []);

  const fetchReminders = useCallback(async () => {
    try {
      const response = await axios.get('/api/reminders');
      setReminders(response.data.reminders || []);
    } catch (error) {
      console.error('Error fetching reminders:', error);
    }
  }, []);

  const fetchConfig = useCallback(async () => {
    setConfigLoading(true);
    setConfigError(null);
    try {
      const response = await axios.get<UserConfig>('/api/config');
      const loaded = response.data;
      setConfig(loaded);
      setNotificationUrl(loaded.notification_url || '');
      setTimezone(loaded.timezone || 'UTC');

      // On first authenticated load, auto-detect and save browser timezone once if unset
      if (!loaded.timezone && !autoSavedTzRef.current) {
        autoSavedTzRef.current = true;
        const detected = detectBrowserTimezone();
        if (detected) {
          try {
            const tzResp = await axios.put<UserConfig>('/api/config', {
              timezone: detected,
            });
            setConfig(tzResp.data);
            setTimezone(tzResp.data.timezone || detected);
          } catch (tzErr) {
            console.error('Auto-saving detected timezone failed:', tzErr);
          }
        }
      }
    } catch (error) {
      console.error('Error fetching config:', error);
      setConfigError('Failed to load configuration. Please try again.');
    } finally {
      setConfigLoading(false);
    }
  }, []);

  useEffect(() => {
    fetchUserInfo();
    fetchConfig();
  }, [fetchUserInfo, fetchConfig]);

  useEffect(() => {
    if (route === 'config') {
      if (initialConfigRouteLoadRef.current) {
        initialConfigRouteLoadRef.current = false;
      } else {
        fetchConfig();
      }
      setUrlFeedback(null);
      setTimezoneFeedback(null);
    } else {
      initialConfigRouteLoadRef.current = false;
      fetchReminders();
    }
  }, [route, fetchConfig, fetchReminders]);

  const handleAddReminder = async (e: React.FormEvent) => {
    e.preventDefault();
    const trimmed = newMessage.trim();
    if (!trimmed || addingReminder) return;

    setAddingReminder(true);
    setAddError(null);
    try {
      await axios.post('/api/reminders', { reminderMessage: trimmed });
      setNewMessage('');
      await fetchReminders();
    } catch (error: any) {
      console.error('Error adding reminder:', error);
      const serverMsg = error?.response?.data?.error;
      setAddError(serverMsg || 'Failed to add reminder. Please try again.');
    } finally {
      setAddingReminder(false);
    }
  };

  const handleUpdateReminder = async (id: number, payload: ReminderUpdatePayload) => {
    await axios.put(`/api/reminders/${id}`, payload);
    await fetchReminders();
  };

  const openDeleteConfirm = (reminder: ReminderItem, fromEditModal: boolean) => {
    setDeleteError(null);
    setDeleteTarget({ reminder, fromEditModal });
  };

  const handleCancelDelete = () => {
    if (deletingReminder) return;
    setDeleteTarget(null);
    setDeleteError(null);
  };

  const handleConfirmDelete = async () => {
    if (!deleteTarget || deletingReminder) return;
    setDeletingReminder(true);
    setDeleteError(null);
    try {
      await axios.delete(`/api/reminders/${deleteTarget.reminder.id}`);
      const closeEdit = deleteTarget.fromEditModal;
      setDeleteTarget(null);
      if (closeEdit) {
        setEditingReminder(null);
      }
      await fetchReminders();
    } catch (error: any) {
      console.error('Error deleting reminder:', error);
      const serverMsg = error?.response?.data?.error;
      setDeleteError(serverMsg || 'Failed to delete reminder. Please try again.');
    } finally {
      setDeletingReminder(false);
    }
  };

  const copyToClipboard = async (text: string, onDone: () => void) => {
    try {
      if (navigator.clipboard && window.isSecureContext) {
        await navigator.clipboard.writeText(text);
        onDone();
        return;
      }
      const textarea = document.createElement('textarea');
      textarea.value = text;
      textarea.setAttribute('readonly', '');
      textarea.style.position = 'fixed';
      textarea.style.opacity = '0';
      document.body.appendChild(textarea);
      textarea.select();
      const copied = document.execCommand('copy');
      document.body.removeChild(textarea);
      if (copied) {
        onDone();
      }
    } catch (error) {
      console.error('Clipboard copy failed:', error);
    }
  };

  const handleCopyKey = () => {
    if (!config?.api_key) return;
    copyToClipboard(config.api_key, () => {
      setCopiedKey(true);
      setTimeout(() => setCopiedKey(false), 2000);
    });
  };

  const triggerEndpointUrl = `${window.location.origin}/api/trigger-reminders`;
  const displayedCurlSnippet = `curl -X PUT -H "Authorization: Bearer ${
    config?.api_key ? (showApiKey ? config.api_key : '<YOUR_API_KEY>') : '<YOUR_API_KEY>'
  }" ${triggerEndpointUrl}`;
  const copyableCurlSnippet = `curl -X PUT -H "Authorization: Bearer ${
    config?.api_key || '<YOUR_API_KEY>'
  }" ${triggerEndpointUrl}`;

  const handleCopyCurl = () => {
    copyToClipboard(copyableCurlSnippet, () => {
      setCopiedCurl(true);
      setTimeout(() => setCopiedCurl(false), 2000);
    });
  };

  const handleOpenRotateConfirm = () => {
    setRotateError(null);
    setRotateConfirmOpen(true);
  };

  const handleCancelRotate = () => {
    if (rotatingKey) return;
    setRotateConfirmOpen(false);
    setRotateError(null);
  };

  const handleConfirmRotateApiKey = async () => {
    if (rotatingKey) return;
    setRotatingKey(true);
    setRotateError(null);
    setConfigError(null);
    try {
      const response = await axios.post<UserConfig>('/api/config/rotate-api-key');
      setConfig(response.data);
      setShowApiKey(true);
      setRotateConfirmOpen(false);
    } catch (error: any) {
      console.error('Error rotating API key:', error);
      const serverMsg = error?.response?.data?.error;
      setRotateError(serverMsg || 'Failed to rotate API key. Please try again.');
    } finally {
      setRotatingKey(false);
    }
  };

  const handleSaveNotificationUrl = async (e: React.FormEvent) => {
    e.preventDefault();
    setUrlFeedback(null);
    const trimmed = notificationUrl.trim();
    if (trimmed && !isValidHttpUrl(trimmed)) {
      setUrlFeedback({
        type: 'error',
        message: 'Please enter a valid http:// or https:// URL (or leave blank to clear).',
      });
      return;
    }

    setSavingUrl(true);
    try {
      const response = await axios.put<UserConfig>('/api/config', {
        notification_url: trimmed || null,
      });
      setConfig(response.data);
      setNotificationUrl(response.data.notification_url || '');
      setUrlFeedback({
        type: 'success',
        message: trimmed ? 'Notification URL saved.' : 'Notification URL cleared.',
      });
    } catch (error: any) {
      const serverMsg = error?.response?.data?.error;
      setUrlFeedback({
        type: 'error',
        message: serverMsg || 'Failed to save notification URL.',
      });
    } finally {
      setSavingUrl(false);
    }
  };

  const handleSaveTimezone = async (e: React.FormEvent) => {
    e.preventDefault();
    setTimezoneFeedback(null);
    const trimmed = timezone.trim();
    if (!trimmed) {
      setTimezoneFeedback({
        type: 'error',
        message: 'Please select a valid timezone.',
      });
      return;
    }

    setSavingTimezone(true);
    try {
      const response = await axios.put<UserConfig>('/api/config', {
        timezone: trimmed,
      });
      setConfig(response.data);
      setTimezone(response.data.timezone || 'UTC');
      setTimezoneFeedback({
        type: 'success',
        message: `Timezone saved (${response.data.timezone || 'UTC'}).`,
      });
    } catch (error: any) {
      const serverMsg = error?.response?.data?.error;
      setTimezoneFeedback({
        type: 'error',
        message: serverMsg || 'Failed to save timezone.',
      });
    } finally {
      setSavingTimezone(false);
    }
  };

  const handleDetectBrowserTimezone = () => {
    const detected = detectBrowserTimezone();
    if (detected) {
      setTimezone(detected);
      setTimezoneFeedback(null);
    } else {
      setTimezoneFeedback({
        type: 'error',
        message: 'Could not detect browser timezone.',
      });
    }
  };

  const timezoneOptions = useMemo(() => {
    if (timezone && !supportedTimezones.includes(timezone)) {
      return [timezone, ...supportedTimezones];
    }
    return supportedTimezones;
  }, [supportedTimezones, timezone]);

  const themeToggleLabel = theme === 'dark' ? 'Switch to light theme' : 'Switch to dark theme';
  const remindersSubtitle = userInfo?.name
    ? `${formatReminderCount(reminders.length)} · ${userInfo.name}`
    : formatReminderCount(reminders.length);

  return (
    <div className="page-shell">
      <header className="page-header">
        <div>
          <h1>{route === 'reminders' ? 'Reminders' : 'Config'}</h1>
          <p className="muted">
            {route === 'reminders'
              ? remindersSubtitle
              : 'API access, notifications, and timezone'}
          </p>
        </div>
        <div className="header-actions">
          <button
            type="button"
            className="btn btn-secondary btn-icon"
            onClick={handleToggleTheme}
            aria-label={themeToggleLabel}
            title={themeToggleLabel}
          >
            {theme === 'dark' ? <SunIcon size={18} /> : <MoonIcon size={18} />}
          </button>
          {route === 'reminders' ? (
            <button
              type="button"
              className="btn btn-secondary btn-icon"
              onClick={() => navigate('config')}
              aria-label="Config"
              title="Config"
            >
              <GearIcon size={18} />
            </button>
          ) : (
            <button
              type="button"
              className="btn btn-secondary"
              onClick={() => navigate('reminders')}
            >
              Back
            </button>
          )}
          {userInfo?.auth_mode === 'oidc' && (
            <form method="POST" action="/auth/logout" className="logout-form">
              <button type="submit" className="btn btn-secondary">
                Logout
              </button>
            </form>
          )}
        </div>
      </header>

      {route === 'reminders' ? (
        <>
          <div className="quick-add-bar">
            <form onSubmit={handleAddReminder} className="quick-add-form">
              <input
                type="text"
                placeholder="Add a new reminder…"
                aria-label="New reminder"
                value={newMessage}
                onChange={(e) => {
                  setNewMessage(e.target.value);
                  if (addError) setAddError(null);
                }}
                disabled={addingReminder}
              />
              <button
                className="btn btn-primary"
                type="submit"
                disabled={!newMessage.trim() || addingReminder}
              >
                {addingReminder ? 'Adding…' : 'Add'}
              </button>
            </form>
            {addError && (
              <p className="inline-error" role="alert">
                {addError}
              </p>
            )}
          </div>

          {reminders.length === 0 ? (
            <div className="card empty-state">
              <p className="muted">No reminders yet. Add your first reminder above.</p>
            </div>
          ) : (
            <ul className="reminder-list">
              {reminders.map((reminder) => {
                const scheduleBadge = formatScheduleBadge(reminder, activeTimezone);
                return (
                  <li key={reminder.id} className="reminder-item">
                    <div
                      className="reminder-main"
                      role="button"
                      tabIndex={0}
                      onClick={() => setEditingReminder(reminder)}
                      onKeyDown={(e) => {
                        if (e.key === 'Enter' || e.key === ' ') {
                          e.preventDefault();
                          setEditingReminder(reminder);
                        }
                      }}
                    >
                      <div className="reminder-title-row">
                        <span className="reminder-title">{reminder.reminder_message}</span>
                        {scheduleBadge && (
                          <span className="tag-badge">
                            {reminder.trigger_type === 'recurring' ? (
                              <RepeatIcon size={12} />
                            ) : reminder.trigger_type === 'scheduled' ? (
                              <ClockIcon size={12} />
                            ) : (
                              <HomeIcon size={12} />
                            )}
                            {scheduleBadge}
                          </span>
                        )}
                      </div>
                      <span className="reminder-meta">
                        {new Date(reminder.created_time).toLocaleString()}
                      </span>
                    </div>
                    <button
                      type="button"
                      className="btn-delete-row"
                      aria-label={`Delete reminder: ${reminder.reminder_message}`}
                      title="Delete reminder"
                      onClick={() => openDeleteConfirm(reminder, false)}
                    >
                      <TrashIcon size={16} />
                    </button>
                  </li>
                );
              })}
            </ul>
          )}

          {editingReminder && (
            <EditReminderModal
              reminder={editingReminder}
              activeTimezone={activeTimezone}
              hasNotificationUrl={Boolean(config?.notification_url?.trim())}
              isDeleteConfirmOpen={Boolean(deleteTarget)}
              onSave={handleUpdateReminder}
              onRequestDelete={(reminder) => openDeleteConfirm(reminder, true)}
              onClose={() => setEditingReminder(null)}
              onGoToConfig={() => navigate('config')}
            />
          )}

          {deleteTarget && (
            <ConfirmModal
              title="Delete reminder?"
              preview={deleteTarget.reminder.reminder_message}
              description="This reminder will be permanently removed."
              confirmLabel="Delete"
              busyLabel="Deleting…"
              destructive
              busy={deletingReminder}
              error={deleteError}
              onConfirm={handleConfirmDelete}
              onCancel={handleCancelDelete}
            />
          )}
        </>
      ) : (
        <div className="config-stack">
          {configError && (
            <p className="error-banner" role="alert">
              {configError}
            </p>
          )}

          {configLoading && !config ? (
            <div className="card">
              <p className="muted">Loading…</p>
            </div>
          ) : (
            <>
              <section className="card config-card">
                <div className="config-card-header">
                  <h2>API Key</h2>
                  <button
                    type="button"
                    className="btn btn-danger-outline btn-sm"
                    onClick={handleOpenRotateConfirm}
                    disabled={rotatingKey}
                  >
                    <RepeatIcon size={13} />
                    {rotatingKey ? 'Rotating…' : 'Rotate API Key'}
                  </button>
                </div>

                <p className="config-description">
                  Use this personal key to trigger your pending reminders from cron jobs or
                  automation.
                </p>

                {config?.needs_rotation && (
                  <div className="warning-message" role="alert">
                    <AlertTriangleIcon size={16} />
                    <span>
                      Your existing API key cannot be displayed because the server encryption
                      secret changed. It still works for triggering reminders, or you can rotate it
                      to generate a new viewable key.
                    </span>
                  </div>
                )}

                <div className="field">
                  <div className="api-key-row">
                    <input
                      type={showApiKey ? 'text' : 'password'}
                      className="mono-input"
                      value={config?.api_key ?? ''}
                      placeholder={
                        config?.needs_rotation ? 'Unavailable — rotate key to view' : ''
                      }
                      readOnly
                      aria-label="API Key"
                    />
                    <button
                      type="button"
                      className="btn btn-secondary btn-icon"
                      onClick={() => setShowApiKey((prev) => !prev)}
                      disabled={!config?.api_key}
                      aria-label={showApiKey ? 'Hide API key' : 'Show API key'}
                      title={showApiKey ? 'Hide API key' : 'Show API key'}
                    >
                      {showApiKey ? <EyeOffIcon size={16} /> : <EyeIcon size={16} />}
                    </button>
                    <button
                      type="button"
                      className="btn btn-secondary"
                      onClick={handleCopyKey}
                      disabled={!config?.api_key}
                    >
                      {copiedKey ? <CheckIcon size={15} /> : <CopyIcon size={15} />}
                      {copiedKey ? 'Copied' : 'Copy'}
                    </button>
                  </div>
                </div>

                <p className="api-key-meta">
                  Last used:{' '}
                  <strong>
                    {config?.api_key_last_used_time
                      ? new Date(config.api_key_last_used_time).toLocaleString()
                      : 'Never'}
                  </strong>
                </p>

                <div className="curl-box">
                  <div className="curl-header">
                    <span className="curl-label">Trigger command</span>
                    <button type="button" className="btn-link" onClick={handleCopyCurl}>
                      {copiedCurl ? <CheckIcon size={14} /> : <CopyIcon size={14} />}
                      {copiedCurl ? 'Copied' : 'Copy curl'}
                    </button>
                  </div>
                  <pre className="curl-pre">
                    <code>{displayedCurlSnippet}</code>
                  </pre>
                </div>
              </section>

              <section className="card config-card">
                <h2>Notification URL</h2>
                <p className="config-description">
                  Reminders will be POSTed directly to this Apprise or webhook endpoint when
                  triggered.
                </p>

                <form onSubmit={handleSaveNotificationUrl}>
                  <div className="field">
                    <input
                      type="text"
                      placeholder="http://apprise:8000/notify/your-key"
                      value={notificationUrl}
                      onChange={(e) => {
                        setNotificationUrl(e.target.value);
                        if (urlFeedback) setUrlFeedback(null);
                      }}
                      aria-label="Notification URL"
                      disabled={savingUrl}
                    />
                    <span className="hint">
                      Leave blank to clear your Notification URL. Required for scheduled and
                      recurring reminders.
                    </span>
                  </div>

                  {urlFeedback && (
                    <p
                      className={
                        urlFeedback.type === 'success' ? 'status-message' : 'error-banner'
                      }
                      role={urlFeedback.type === 'success' ? 'status' : 'alert'}
                    >
                      {urlFeedback.message}
                    </p>
                  )}

                  <div className="actions-end">
                    <button type="submit" className="btn btn-primary" disabled={savingUrl}>
                      {savingUrl ? 'Saving…' : 'Save'}
                    </button>
                  </div>
                </form>
              </section>

              <section className="card config-card">
                <div className="config-card-header">
                  <h2>Timezone</h2>
                  <button
                    type="button"
                    className="btn btn-secondary btn-sm"
                    onClick={handleDetectBrowserTimezone}
                    disabled={savingTimezone}
                  >
                    Detect from browser
                  </button>
                </div>
                <p className="config-description">
                  Used for interpreting scheduled dates and recurring reminder times (including
                  daylight saving time).
                </p>

                <form onSubmit={handleSaveTimezone}>
                  <div className="field">
                    <select
                      value={timezone}
                      onChange={(e) => {
                        setTimezone(e.target.value);
                        if (timezoneFeedback) setTimezoneFeedback(null);
                      }}
                      aria-label="Timezone"
                      disabled={savingTimezone}
                    >
                      {timezoneOptions.map((tz) => (
                        <option key={tz} value={tz}>
                          {tz}
                        </option>
                      ))}
                    </select>
                    <span className="hint">
                      Times entered when scheduling or editing reminders use this timezone.
                    </span>
                  </div>

                  {timezoneFeedback && (
                    <p
                      className={
                        timezoneFeedback.type === 'success' ? 'status-message' : 'error-banner'
                      }
                      role={timezoneFeedback.type === 'success' ? 'status' : 'alert'}
                    >
                      {timezoneFeedback.message}
                    </p>
                  )}

                  <div className="actions-end">
                    <button type="submit" className="btn btn-primary" disabled={savingTimezone}>
                      {savingTimezone ? 'Saving…' : 'Save'}
                    </button>
                  </div>
                </form>
              </section>
            </>
          )}

          {rotateConfirmOpen && (
            <ConfirmModal
              title="Rotate API key?"
              description="Rotating your API key will immediately invalidate the previous key. Any automation using the old key will stop working until updated."
              confirmLabel="Rotate key"
              busyLabel="Rotating…"
              destructive
              busy={rotatingKey}
              error={rotateError}
              onConfirm={handleConfirmRotateApiKey}
              onCancel={handleCancelRotate}
            />
          )}
        </div>
      )}

      <footer className="app-footer">
        <p className="muted">Reminders &middot; {appVersion}</p>
      </footer>
    </div>
  );
};

export default App;
