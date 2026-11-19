-- +goose Up

ALTER TABLE app.articles ADD COLUMN emailed_at timestamptz;

CREATE TABLE app.notification_preferences (
    account_id      uuid PRIMARY KEY REFERENCES app.accounts (id) ON DELETE CASCADE,
    clerk_user_id   text NOT NULL CHECK (length(clerk_user_id) BETWEEN 1 AND 128),
    article_emails  boolean NOT NULL DEFAULT false,
    updated_at      timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE app.notification_preferences ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.notification_preferences FORCE ROW LEVEL SECURITY;

CREATE POLICY notification_preferences_select_own ON app.notification_preferences
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY notification_preferences_select_digest ON app.notification_preferences
    FOR SELECT TO __APP_ROLE__
    USING (article_emails AND current_setting('app.digest_run', true) = 'on');

CREATE POLICY notification_preferences_insert ON app.notification_preferences
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY notification_preferences_update ON app.notification_preferences
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE ON app.notification_preferences TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.notification_preferences;
ALTER TABLE app.articles DROP COLUMN IF EXISTS emailed_at;
