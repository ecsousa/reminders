import React, { useState, useEffect } from 'react';
import {
  getDefaultLocalDateTimeInput,
  localInputToUtcIso,
  utcIsoToLocalInput,
} from './timezone';
import { AlertTriangleIcon, CloseIcon, GlobeIcon } from './Icons';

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
  isDeleteConfirmOpen: boolean;
  onSave: (id: number, payload: ReminderUpdatePayload) => Promise<void>;
  onRequestDelete: (reminder: ReminderItem) => void;
  onClose: () => void;
  onGoToConfig: () => void;
}

const EditReminderModal: React.FC<EditReminderModalProps> = ({
  reminder,
  activeTimezone,
  hasNotificationUrl,
  isDeleteConfirmOpen,
  onSave,
  onRequestDelete,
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
      if (e.key === 'Escape' && !saving && !isDeleteConfirmOpen) {
        onClose();
      }
    };
    window.addEventListener('keydown', onKeyDown);
    return () => window.removeEventListener('keydown', onKeyDown);
  }, [onClose, saving, isDeleteConfirmOpen]);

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
      className="modal-backdrop"
      role="dialog"
      aria-modal="true"
      aria-labelledby="edit-reminder-modal-title"
      onClick={() => {
        if (!saving && !isDeleteConfirmOpen) onClose();
      }}
    >
      <div className="card modal-card" onClick={(e) => e.stopPropagation()}>
        <div className="modal-header">
          <h2 id="edit-reminder-modal-title">Edit Reminder</h2>
          <button
            type="button"
            className="btn btn-secondary btn-icon"
            aria-label="Close"
            onClick={onClose}
            disabled={saving}
          >
            <CloseIcon size={16} />
          </button>
        </div>

        <form onSubmit={handleSubmit}>
          <div className="field">
            <label htmlFor="edit-reminder-message">Message</label>
            <input
              id="edit-reminder-message"
              type="text"
              value={message}
              onChange={(e) => {
                setMessage(e.target.value);
                if (error) setError(null);
              }}
              placeholder="Reminder message"
              autoFocus
              disabled={saving}
            />
          </div>

          <div className="field">
            <label htmlFor="edit-trigger-type">When to trigger</label>
            <select
              id="edit-trigger-type"
              value={triggerType}
              onChange={(e) => {
                setTriggerType(e.target.value as TriggerType);
                if (error) setError(null);
              }}
              disabled={saving}
            >
              <option value="webhook">When I get home</option>
              <option value="webhook_not_before">When I get home (not before)</option>
              <option value="scheduled">Specific date &amp; time</option>
              <option value="recurring">Recurring</option>
            </select>
          </div>

          {(triggerType === 'webhook_not_before' || triggerType === 'scheduled') && (
            <div className="field">
              <label htmlFor="edit-trigger-at">
                {triggerType === 'webhook_not_before' ? 'Not before' : 'Date & time'}
              </label>
              <input
                id="edit-trigger-at"
                type="datetime-local"
                value={localDateTime}
                onChange={(e) => {
                  setLocalDateTime(e.target.value);
                  if (error) setError(null);
                }}
                disabled={saving}
              />
            </div>
          )}

          {triggerType === 'recurring' && (
            <>
              <div className="field">
                <label htmlFor="edit-recurrence-time">Time</label>
                <input
                  id="edit-recurrence-time"
                  type="time"
                  value={recurrenceTime}
                  onChange={(e) => {
                    setRecurrenceTime(e.target.value);
                    if (error) setError(null);
                  }}
                  disabled={saving}
                />
              </div>

              <div className="field">
                <span className="field-label">Days of week</span>
                <div className="tag-pill-group" role="group" aria-label="Days of week">
                  {WEEKDAYS.map((day) => {
                    const selected = recurrenceDays.includes(day.key);
                    return (
                      <button
                        key={day.key}
                        type="button"
                        className={`tag-pill${selected ? ' active' : ''}`}
                        aria-pressed={selected}
                        onClick={() => toggleDay(day.key)}
                        disabled={saving}
                      >
                        {day.label}
                      </button>
                    );
                  })}
                </div>
              </div>
            </>
          )}

          <div className="tz-info-row">
            <span className="tz-info-label">
              <GlobeIcon size={14} />
              Timezone: <strong>{activeTimezone}</strong>
            </span>
            <button
              type="button"
              className="btn-link"
              onClick={() => {
                onClose();
                onGoToConfig();
              }}
              disabled={saving}
            >
              Change in Config
            </button>
          </div>

          {needsNotificationUrl && !hasNotificationUrl && (
            <div className="warning-message" role="alert">
              <AlertTriangleIcon size={16} />
              <span>
                Your Notification URL is not set yet. Scheduled and recurring reminders require a
                Notification URL in{' '}
                <button
                  type="button"
                  className="btn-link warning-link"
                  onClick={() => {
                    onClose();
                    onGoToConfig();
                  }}
                >
                  Config
                </button>
                .
              </span>
            </div>
          )}

          {error && (
            <p className="error-banner" role="alert">
              {error}
            </p>
          )}

          <div className="actions">
            <div className="actions-left">
              <button type="submit" className="btn btn-primary" disabled={saving}>
                {saving ? 'Saving…' : 'Save'}
              </button>
              <button
                type="button"
                className="btn btn-secondary"
                onClick={onClose}
                disabled={saving}
              >
                Cancel
              </button>
            </div>
            <button
              type="button"
              className="btn btn-danger"
              onClick={() => onRequestDelete(reminder)}
              disabled={saving}
            >
              Delete
            </button>
          </div>
        </form>
      </div>
    </div>
  );
};

export default EditReminderModal;
