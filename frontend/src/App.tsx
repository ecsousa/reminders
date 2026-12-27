import React, { useState, useEffect, useCallback, useRef, useMemo } from 'react';
import axios from 'axios';
import EditReminderModal, {
  type ReminderItem,
  type ReminderUpdatePayload,
} from './EditReminderModal';
import {
  detectBrowserTimezone,
  formatUtcForDisplay,
  getSupportedTimezones,
} from './timezone';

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

const App: React.FC = () => {
  const [route, setRoute] = useState<ActiveRoute>(() => getRouteFromPath(window.location.pathname));
  const [userInfo, setUserInfo] = useState<UserInfo | null>(null);
  const [reminders, setReminders] = useState<ReminderItem[]>([]);
  const [newMessage, setNewMessage] = useState('');
  const [selectedReminderId, setSelectedReminderId] = useState<number | null>(null);
  const [editingReminder, setEditingReminder] = useState<ReminderItem | null>(null);

  // Config page state
  const [config, setConfig] = useState<UserConfig | null>(null);
  const [configLoading, setConfigLoading] = useState(false);
  const [configError, setConfigError] = useState<string | null>(null);
  const [showApiKey, setShowApiKey] = useState(false);
  const [copiedKey, setCopiedKey] = useState(false);
  const [copiedCurl, setCopiedCurl] = useState(false);
  const [rotatingKey, setRotatingKey] = useState(false);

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
    if (!newMessage.trim()) return;
    try {
      await axios.post('/api/reminders', { reminderMessage: newMessage });
      setNewMessage('');
      fetchReminders();
    } catch (error) {
      console.error('Error adding reminder:', error);
    }
  };

  const handleUpdateReminder = async (id: number, payload: ReminderUpdatePayload) => {
    await axios.put(`/api/reminders/${id}`, payload);
    await fetchReminders();
  };

  const handleDeleteReminder = async (id: number) => {
    try {
      await axios.delete(`/api/reminders/${id}`);
      setSelectedReminderId(null);
      fetchReminders();
    } catch (error) {
      console.error('Error deleting reminder:', error);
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

  const handleRotateApiKey = async () => {
    const confirmed = window.confirm(
      'Rotating your API key will immediately invalidate the previous key. Any automation using the old key will stop working until updated. Continue?'
    );
    if (!confirmed) return;

    setRotatingKey(true);
    setConfigError(null);
    try {
      const response = await axios.post<UserConfig>('/api/config/rotate-api-key');
      setConfig(response.data);
      setShowApiKey(true);
    } catch (error) {
      console.error('Error rotating API key:', error);
      setConfigError('Failed to rotate API key. Please try again.');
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

  return (
    <div className="container app-container">
      <nav className="app-nav mb-4" aria-label="Primary navigation">
        <div className="nav-tabs-group">
          <button
            type="button"
            className={`nav-pill-btn ${route === 'reminders' ? 'active' : ''}`}
            onClick={() => navigate('reminders')}
          >
            <i className="bi bi-bell me-1"></i>
            Reminders
          </button>
          <button
            type="button"
            className={`nav-pill-btn ${route === 'config' ? 'active' : ''}`}
            onClick={() => navigate('config')}
          >
            <i className="bi bi-sliders me-1"></i>
            Config
          </button>
        </div>

        {userInfo?.auth_mode === 'oidc' && (
          <form method="POST" action="/auth/logout" className="m-0">
            <button type="submit" className="btn btn-outline-secondary btn-sm logout-btn">
              <i className="bi bi-box-arrow-right me-1"></i>
              Logout
            </button>
          </form>
        )}
      </nav>

      {route === 'reminders' ? (
        <>
          <h1 className="mb-4 text-center">Reminders for {userInfo?.name || '...'}</h1>

          <form onSubmit={handleAddReminder} className="mb-4">
            <div className="input-group">
              <input
                type="text"
                className="form-control"
                placeholder="Create new reminder"
                value={newMessage}
                onChange={(e) => setNewMessage(e.target.value)}
              />
              <button className="btn btn-primary" type="submit" aria-label="Add reminder">
                <i className="bi bi-plus-lg"></i>
              </button>
            </div>
          </form>

          <ul className="list-group">
            {reminders.map((reminder) => {
              const scheduleBadge = formatScheduleBadge(reminder, activeTimezone);
              return (
                <li
                  key={reminder.id}
                  className={`list-group-item d-flex justify-content-between align-items-center reminder-item ${
                    selectedReminderId === reminder.id ? 'active-item' : ''
                  }`}
                  onClick={() =>
                    setSelectedReminderId(selectedReminderId === reminder.id ? null : reminder.id)
                  }
                  style={{ cursor: 'pointer' }}
                >
                  <div className="me-2">
                    <span className="d-block fw-medium" style={{ fontSize: '1.1rem' }}>
                      {reminder.reminder_message}
                    </span>
                    <small className="text-muted d-block">
                      {new Date(reminder.created_time).toLocaleString()}
                    </small>
                    {scheduleBadge && (
                      <span className="schedule-badge mt-1">
                        <i
                          className={`bi ${
                            reminder.trigger_type === 'recurring'
                              ? 'bi-arrow-repeat'
                              : reminder.trigger_type === 'scheduled'
                              ? 'bi-clock'
                              : 'bi-house-check'
                          } me-1`}
                        ></i>
                        {scheduleBadge}
                      </span>
                    )}
                  </div>
                  {selectedReminderId === reminder.id && (
                    <div className="d-flex align-items-center gap-2 flex-shrink-0">
                      <button
                        type="button"
                        className="btn btn-edit-circle btn-sm"
                        aria-label="Edit reminder"
                        onClick={(e) => {
                          e.stopPropagation();
                          setEditingReminder(reminder);
                        }}
                      >
                        <i className="bi bi-pencil-fill"></i>
                      </button>
                      <button
                        type="button"
                        className="btn btn-danger btn-sm"
                        aria-label="Delete reminder"
                        onClick={(e) => {
                          e.stopPropagation();
                          handleDeleteReminder(reminder.id);
                        }}
                      >
                        <i className="bi bi-trash-fill"></i>
                      </button>
                    </div>
                  )}
                </li>
              );
            })}
          </ul>
          {reminders.length === 0 && (
            <div className="text-center empty-state mt-5 mb-3">
              <i className="bi bi-calendar-x" style={{ fontSize: '3rem', color: '#adb5bd' }}></i>
              <p className="mt-2 text-muted" style={{ fontSize: '1.1rem' }}>
                No reminders yet. Create one above!
              </p>
            </div>
          )}

          {editingReminder && (
            <EditReminderModal
              reminder={editingReminder}
              activeTimezone={activeTimezone}
              hasNotificationUrl={Boolean(config?.notification_url?.trim())}
              onSave={handleUpdateReminder}
              onClose={() => setEditingReminder(null)}
              onGoToConfig={() => navigate('config')}
            />
          )}
        </>
      ) : (
        <div className="config-page">
          <h1 className="mb-4 text-center">Config</h1>

          {configError && (
            <div className="alert alert-danger" role="alert">
              {configError}
            </div>
          )}

          {configLoading && !config ? (
            <div className="text-center py-4 text-muted">Loading configuration...</div>
          ) : (
            <>
              <section className="config-card mb-4">
                <div className="d-flex justify-content-between align-items-center mb-2">
                  <h2 className="config-card-title mb-0">
                    <i className="bi bi-key me-2"></i>
                    API Key
                  </h2>
                  <button
                    type="button"
                    className="btn btn-outline-danger btn-sm"
                    onClick={handleRotateApiKey}
                    disabled={rotatingKey}
                  >
                    <i className="bi bi-arrow-repeat me-1"></i>
                    {rotatingKey ? 'Rotating...' : 'Rotate API Key'}
                  </button>
                </div>

                <p className="text-muted small mb-3">
                  Use this personal key to trigger your pending reminders from cron jobs or
                  automation.
                </p>

                {config?.needs_rotation && (
                  <div className="alert alert-warning py-2 px-3 small" role="alert">
                    <i className="bi bi-exclamation-triangle-fill me-2"></i>
                    Your existing API key cannot be displayed because the server encryption secret
                    changed. It still works for triggering reminders, or you can rotate it to
                    generate a new viewable key.
                  </div>
                )}

                <div className="input-group mb-2 config-input-group">
                  <input
                    type={showApiKey ? 'text' : 'password'}
                    className="form-control font-monospace config-key-input"
                    value={config?.api_key ?? ''}
                    placeholder={config?.needs_rotation ? 'Unavailable — rotate key to view' : ''}
                    readOnly
                    aria-label="API Key"
                  />
                  <button
                    type="button"
                    className="btn btn-outline-secondary"
                    onClick={() => setShowApiKey((prev) => !prev)}
                    disabled={!config?.api_key}
                    title={showApiKey ? 'Hide API key' : 'Show API key'}
                  >
                    <i className={`bi ${showApiKey ? 'bi-eye-slash' : 'bi-eye'}`}></i>
                  </button>
                  <button
                    type="button"
                    className="btn btn-outline-secondary"
                    onClick={handleCopyKey}
                    disabled={!config?.api_key}
                  >
                    <i className={`bi ${copiedKey ? 'bi-check2' : 'bi-clipboard'} me-1`}></i>
                    {copiedKey ? 'Copied' : 'Copy'}
                  </button>
                </div>

                <div className="text-muted small mb-3">
                  Last used:{' '}
                  <strong>
                    {config?.api_key_last_used_time
                      ? new Date(config.api_key_last_used_time).toLocaleString()
                      : 'Never'}
                  </strong>
                </div>

                <div className="curl-box">
                  <div className="d-flex justify-content-between align-items-center mb-1">
                    <span className="small fw-semibold text-muted">Trigger command</span>
                    <button
                      type="button"
                      className="btn btn-link btn-sm p-0 text-decoration-none"
                      onClick={handleCopyCurl}
                    >
                      <i className={`bi ${copiedCurl ? 'bi-check2' : 'bi-clipboard'} me-1`}></i>
                      {copiedCurl ? 'Copied' : 'Copy curl'}
                    </button>
                  </div>
                  <pre className="curl-pre mb-0">
                    <code>{displayedCurlSnippet}</code>
                  </pre>
                </div>
              </section>

              <section className="config-card mb-4">
                <h2 className="config-card-title mb-2">
                  <i className="bi bi-broadcast me-2"></i>
                  Notification URL
                </h2>
                <p className="text-muted small mb-3">
                  Reminders will be POSTed directly to this Apprise or webhook endpoint when
                  triggered.
                </p>

                <form onSubmit={handleSaveNotificationUrl}>
                  <div className="mb-3">
                    <input
                      type="text"
                      className="form-control config-url-input"
                      placeholder="http://apprise:8000/notify/your-key"
                      value={notificationUrl}
                      onChange={(e) => {
                        setNotificationUrl(e.target.value);
                        if (urlFeedback) setUrlFeedback(null);
                      }}
                      aria-label="Notification URL"
                    />
                  </div>

                  {urlFeedback && (
                    <div
                      className={`alert py-2 px-3 small ${
                        urlFeedback.type === 'success' ? 'alert-success' : 'alert-danger'
                      }`}
                      role="alert"
                    >
                      {urlFeedback.message}
                    </div>
                  )}

                  <div className="d-flex justify-content-end">
                    <button
                      type="submit"
                      className="btn btn-primary config-save-btn"
                      disabled={savingUrl}
                    >
                      {savingUrl ? 'Saving...' : 'Save'}
                    </button>
                  </div>
                </form>
              </section>

              <section className="config-card">
                <div className="d-flex justify-content-between align-items-center mb-2">
                  <h2 className="config-card-title mb-0">
                    <i className="bi bi-globe2 me-2"></i>
                    Timezone
                  </h2>
                  <button
                    type="button"
                    className="btn btn-outline-secondary btn-sm"
                    onClick={handleDetectBrowserTimezone}
                  >
                    <i className="bi bi-crosshair me-1"></i>
                    Detect from browser
                  </button>
                </div>
                <p className="text-muted small mb-3">
                  Used for interpreting scheduled dates and recurring reminder times (including
                  daylight saving time).
                </p>

                <form onSubmit={handleSaveTimezone}>
                  <div className="mb-3">
                    <select
                      className="form-select config-url-input"
                      value={timezone}
                      onChange={(e) => {
                        setTimezone(e.target.value);
                        if (timezoneFeedback) setTimezoneFeedback(null);
                      }}
                      aria-label="Timezone"
                    >
                      {timezoneOptions.map((tz) => (
                        <option key={tz} value={tz}>
                          {tz}
                        </option>
                      ))}
                    </select>
                  </div>

                  {timezoneFeedback && (
                    <div
                      className={`alert py-2 px-3 small ${
                        timezoneFeedback.type === 'success' ? 'alert-success' : 'alert-danger'
                      }`}
                      role="alert"
                    >
                      {timezoneFeedback.message}
                    </div>
                  )}

                  <div className="d-flex justify-content-end">
                    <button
                      type="submit"
                      className="btn btn-primary config-save-btn"
                      disabled={savingTimezone}
                    >
                      {savingTimezone ? 'Saving...' : 'Save'}
                    </button>
                  </div>
                </form>
              </section>
            </>
          )}
        </div>
      )}
    </div>
  );
};

export default App;
