import React, { useState, useEffect } from 'react';
import {
  getDefaultLocalDateTimeInput,
  localInputToUtcIso,
  utcIsoToLocalInput,
} from './timezone';

export type TriggerType = 'webhook' | 'webhook_not_before' | 'scheduled' | 'recurring';

export interface ReminderItem {
  id: number;
  created_time: string;
  reminder_message: string;
  trigger_type: TriggerType;
  trigger_at: string | null;
  recurrence_time: string | null;
  recurrence_days: string[] | null;
  next_trigger_at: string | null;
  last_triggered_at: string | null;
}

export interface ReminderUpdatePayload {
  reminder_message: string;
  trigger_type: TriggerType;
  trigger_at?: string | null;
  recurrence_time?: string | null;
  recurrence_days?: string[] | null;
}

const WEEKDAYS: { key: string; label: string }[] = [
  { key: 'mon', label: 'Mon' },
  { key: 'tue', label: 'Tue' },
  { key: 'wed', label: 'Wed' },
  { key: 'thu', label: 'Thu' },
  { key: 'fri', label: 'Fri' },
  { key: 'sat', label: 'Sat' },
  { key: 'sun', label: 'Sun' },
];

interface EditReminderModalProps {
  reminder: ReminderItem;
  activeTimezone: string;
  hasNotificationUrl: boolean;
  onSave: (id: number, payload: ReminderUpdatePayload) => Promise<void>;
  onClose: () => void;
  onGoToConfig: () => void;
}

const EditReminderModal: React.FC<EditReminderModalProps> = ({
  reminder,
  activeTimezone,
  hasNotificationUrl,
  onSave,
  onClose,
  onGoToConfig,
}) => {
  const [message, setMessage] = useState(reminder.reminder_message);
  const [triggerType, setTriggerType] = useState<TriggerType>(reminder.trigger_type || 'webhook');
  const [localDateTime, setLocalDateTime] = useState(() =>
    reminder.trigger_at
      ? utcIsoToLocalInput(reminder.trigger_at, activeTimezone)
      : getDefaultLocalDateTimeInput(activeTimezone)
  );
  const [recurrenceTime, setRecurrenceTime] = useState(reminder.recurrence_time || '09:00');
  const [recurrenceDays, setRecurrenceDays] = useState<string[]>(
    reminder.recurrence_days && reminder.recurrence_days.length > 0
      ? reminder.recurrence_days
      : ['mon', 'tue', 'wed', 'thu', 'fri']
  );
  const [error, setError] = useState<string | null>(null);
  const [saving, setSaving] = useState(false);

  useEffect(() => {
    const onKeyDown = (e: KeyboardEvent) => {
      if (e.key === 'Escape' && !saving) {
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose, saving]);

  const toggleDay = (dayKey: string) => {
    setRecurrenceDays((prev) =>
      prev.includes(dayKey) ? prev.filter((d) => d !== dayKey) : [...prev, dayKey]
    );
    if (error) setError(null);
  };

  const handleSubmit = async (e: React.FormEvent) => {
    e.preventDefault();
    setError(null);

    const trimmedMsg = message.trim();
    if (!trimmedMsg) {
      setError('Reminder message cannot be empty.');
      return;
    }

    const payload: ReminderUpdatePayload = {
      reminder_message: trimmedMsg,
      trigger_type: triggerType,
    };

    if (triggerType === 'webhook_not_before' || triggerType === 'scheduled') {
      if (!localDateTime) {
        setError('Please select a date and time.');
        return;
      }
      const utcIso = localInputToUtcIso(localDateTime, activeTimezone);
      if (!utcIso) {
        setError('Please enter a valid date and time.');
        return;
      }
      payload.trigger_at = utcIso;
    } else if (triggerType === 'recurring') {
      if (!/^\d{2}:\d{2}$/.test(recurrenceTime)) {
        setError('Please select a valid time (HH:MM).');
        return;
      }
      if (recurrenceDays.length === 0) {
        setError('Please select at least one day of the week.');
        return;
      }
      payload.recurrence_time = recurrenceTime;
      payload.recurrence_days = recurrenceDays;
    }

    setSaving(true);
    try {
      await onSave(reminder.id, payload);
      onClose();
    } catch (err: any) {
      const serverMsg = err?.response?.data?.error;
      setError(serverMsg || 'Failed to save changes. Please try again.');
    } finally {
      setSaving(false);
    }
  };

  const needsNotificationUrl = triggerType === 'scheduled' || triggerType === 'recurring';

  return (
    <div
      className="modal-backdrop-custom"
      role="dialog"
      aria-modal="true"
      aria-labelledby="edit-reminder-modal-title"
      onClick={() => {
        if (!saving) onClose();
      }}
    >
      <div className="modal-card-custom" onClick={(e) => e.stopPropagation()}>
        <div className="d-flex justify-content-between align-items-center mb-3">
          <h2 id="edit-reminder-modal-title" className="h5 mb-0 fw-semibold">
            Edit Reminder
          </h2>
          <button
            type="button"
            className="btn-close"
            aria-label="Close"
            onClick={onClose}
            disabled={saving}
          />
        </div>

        <form onSubmit={handleSubmit}>
          <div className="mb-3">
            <label htmlFor="edit-reminder-message" className="form-label small fw-semibold">
              Message
            </label>
            <input
              id="edit-reminder-message"
              type="text"
              className="form-control modal-input"
              value={message}
              onChange={(e) => {
                setMessage(e.target.value);
                if (error) setError(null);
              }}
              placeholder="Reminder message"
            />
          </div>

          <div className="mb-3">
            <label htmlFor="edit-trigger-type" className="form-label small fw-semibold">
              When to trigger
            </label>
            <select
              id="edit-trigger-type"
              className="form-select modal-input"
              value={triggerType}
              onChange={(e) => {
                setTriggerType(e.target.value as TriggerType);
                if (error) setError(null);
              }}
            >
              <option value="webhook">When I get home</option>
              <option value="webhook_not_before">When I get home (not before)</option>
              <option value="scheduled">Specific date &amp; time</option>
              <option value="recurring">Recurring</option>
            </select>
          </div>

          {(triggerType === 'webhook_not_before' || triggerType === 'scheduled') && (
            <div className="mb-3">
              <label htmlFor="edit-trigger-at" className="form-label small fw-semibold">
                {triggerType === 'webhook_not_before' ? 'Not before' : 'Date & time'}
              </label>
              <input
                id="edit-trigger-at"
                type="datetime-local"
                className="form-control modal-input"
                value={localDateTime}
                onChange={(e) => {
                  setLocalDateTime(e.target.value);
                  if (error) setError(null);
                }}
              />
            </div>
          )}

          {triggerType === 'recurring' && (
            <>
              <div className="mb-3">
                <label htmlFor="edit-recurrence-time" className="form-label small fw-semibold">
                  Time
                </label>
                <input
                  id="edit-recurrence-time"
                  type="time"
                  className="form-control modal-input"
                  value={recurrenceTime}
                  onChange={(e) => {
                    setRecurrenceTime(e.target.value);
                    if (error) setError(null);
                  }}
                />
              </div>

              <div className="mb-3">
                <span className="form-label small fw-semibold d-block">Days of week</span>
                <div className="weekday-toggle-group">
                  {WEEKDAYS.map((day) => {
                    const selected = recurrenceDays.includes(day.key);
                    return (
                      <button
                        key={day.key}
                        type="button"
                        className={`btn btn-sm weekday-btn ${
                          selected ? 'btn-primary' : 'btn-outline-secondary'
                        }`}
                        aria-pressed={selected}
                        onClick={() => toggleDay(day.key)}
                      >
                        {day.label}
                      </button>
                    );
                  })}
                </div>
              </div>
            </>
          )}

          <div className="d-flex justify-content-between align-items-center text-muted small mb-3">
            <span>
              <i className="bi bi-globe2 me-1"></i>
              Timezone: <strong>{activeTimezone}</strong>
            </span>
            <button
              type="button"
              className="btn btn-link btn-sm p-0 text-decoration-none"
              onClick={() => {
                onClose();
                onGoToConfig();
              }}
            >
              Change in Config
            </button>
          </div>

          {needsNotificationUrl && !hasNotificationUrl && (
            <div className="alert alert-warning py-2 px-3 small mb-3" role="alert">
              <i className="bi bi-exclamation-triangle-fill me-2"></i>
              Your Notification URL is not set yet. Scheduled and recurring reminders require a
              Notification URL in{' '}
              <button
                type="button"
                className="btn btn-link btn-sm p-0 align-baseline text-decoration-underline"
                onClick={() => {
                  onClose();
                  onGoToConfig();
                }}
              >
                Config
              </button>
              .
            </div>
          )}

          {error && (
            <div className="alert alert-danger py-2 px-3 small mb-3" role="alert">
              {error}
            </div>
          )}

          <div className="d-flex justify-content-end gap-2">
            <button
              type="button"
              className="btn btn-outline-secondary modal-action-btn"
              onClick={onClose}
              disabled={saving}
            >
              Cancel
            </button>
            <button type="submit" className="btn btn-primary modal-action-btn" disabled={saving}>
              {saving ? 'Saving...' : 'Save'}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};

export default EditReminderModal;
