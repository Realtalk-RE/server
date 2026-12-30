-- +goose Up

CREATE TABLE app.reminders (
    account_id       uuid NOT NULL REFERENCES app.accounts (id) ON DELETE CASCADE,
    id               text NOT NULL CHECK (id ~ '^[A-Za-z0-9_-]{1,64}$'),
    clerk_user_id    text NOT NULL CHECK (length(clerk_user_id) BETWEEN 1 AND 128),
    deal_key         text NOT NULL DEFAULT '' CHECK (length(deal_key) <= 300),
    title            text NOT NULL CHECK (length(title) BETWEEN 1 AND 300),
    place            text NOT NULL DEFAULT '' CHECK (length(place) <= 300),
    href             text NOT NULL DEFAULT '' CHECK (length(href) <= 1000 AND (href = '' OR href ~ '^/([^/\\]|$)')),
    remind_at        timestamptz NOT NULL,
    emailed_at       timestamptz,
    email_tried_at   timestamptz,
    email_attempts   integer NOT NULL DEFAULT 0 CHECK (email_attempts >= 0),
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT reminders_pkey PRIMARY KEY (account_id, id)
);

CREATE INDEX reminders_unsent_idx ON app.reminders (remind_at) WHERE emailed_at IS NULL;

ALTER TABLE app.reminders ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.reminders FORCE ROW LEVEL SECURITY;

CREATE POLICY reminders_select_own ON app.reminders
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY reminders_select_due ON app.reminders
    FOR SELECT TO __APP_ROLE__
    USING (
        emailed_at IS NULL
        AND remind_at <= now()
        AND current_setting('app.reminder_run', true) = 'on'
    );

CREATE POLICY reminders_insert ON app.reminders
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY reminders_update ON app.reminders
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY reminders_delete ON app.reminders
    FOR DELETE TO __APP_ROLE__
    USING (account_id = app.current_user_id());

GRANT SELECT, INSERT, DELETE ON app.reminders TO __APP_ROLE__;
GRANT UPDATE (
    clerk_user_id, deal_key, title, place, href, remind_at,
    emailed_at, email_tried_at, email_attempts, updated_at
) ON app.reminders TO __APP_ROLE__;

ALTER TABLE app.notification_preferences
    ADD COLUMN reminder_emails boolean NOT NULL DEFAULT true;

CREATE POLICY notification_preferences_select_reminders ON app.notification_preferences
    FOR SELECT TO __APP_ROLE__
    USING (NOT reminder_emails AND current_setting('app.reminder_run', true) = 'on');

-- +goose Down

DROP POLICY IF EXISTS notification_preferences_select_reminders ON app.notification_preferences;
ALTER TABLE app.notification_preferences DROP COLUMN IF EXISTS reminder_emails;
DROP TABLE IF EXISTS app.reminders;
