-- +goose Up

CREATE TABLE app.notification_reads (
    account_id  uuid PRIMARY KEY REFERENCES app.accounts(id) ON DELETE CASCADE,
    read_at     timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE app.notification_reads ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.notification_reads FORCE ROW LEVEL SECURITY;

CREATE POLICY notification_reads_select ON app.notification_reads
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY notification_reads_insert ON app.notification_reads
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY notification_reads_update ON app.notification_reads
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE ON app.notification_reads TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.notification_reads;
