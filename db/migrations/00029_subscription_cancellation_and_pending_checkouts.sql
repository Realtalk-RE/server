-- +goose Up

ALTER TABLE app.subscriptions
    ADD COLUMN cancel_at_period_end boolean NOT NULL DEFAULT false,
    ADD COLUMN cancel_at timestamptz,
    ADD COLUMN state_event_at timestamptz;

CREATE TABLE app.pending_checkouts (
    account_id          uuid PRIMARY KEY REFERENCES app.accounts(id) ON DELETE CASCADE,
    attempt_id          uuid NOT NULL,
    price_id            text NOT NULL CHECK (length(price_id) BETWEEN 1 AND 255),
    stripe_customer_id  text CHECK (length(stripe_customer_id) BETWEEN 1 AND 255),
    return_base_url     text CHECK (length(return_base_url) BETWEEN 1 AND 2048),
    stripe_session_id   text CHECK (length(stripe_session_id) BETWEEN 1 AND 255),
    expires_at          timestamptz NOT NULL
);

ALTER TABLE app.pending_checkouts ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.pending_checkouts FORCE ROW LEVEL SECURITY;

CREATE POLICY pending_checkouts_select ON app.pending_checkouts
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY pending_checkouts_insert ON app.pending_checkouts
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY pending_checkouts_update ON app.pending_checkouts
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY pending_checkouts_delete ON app.pending_checkouts
    FOR DELETE TO __APP_ROLE__
    USING (account_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE, DELETE ON app.pending_checkouts TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.pending_checkouts;

ALTER TABLE app.subscriptions
    DROP COLUMN IF EXISTS state_event_at,
    DROP COLUMN IF EXISTS cancel_at,
    DROP COLUMN IF EXISTS cancel_at_period_end;
