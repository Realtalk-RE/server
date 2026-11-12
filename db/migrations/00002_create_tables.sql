-- +goose Up

-- ============================================================
-- Accounts
-- ============================================================

CREATE TABLE app.accounts (
    id             uuid PRIMARY KEY,
    clerk_user_id  text NOT NULL UNIQUE CHECK (length(clerk_user_id) BETWEEN 1 AND 128),
    created_at     timestamptz NOT NULL DEFAULT now()
);

-- ============================================================
-- Row level security
-- ============================================================

ALTER TABLE app.accounts ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.accounts FORCE ROW LEVEL SECURITY;

CREATE POLICY accounts_select ON app.accounts
    FOR SELECT TO __APP_ROLE__
    USING (id = app.current_user_id());

CREATE POLICY accounts_insert ON app.accounts
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (id = app.current_user_id());

-- ============================================================
-- Grants
-- ============================================================

GRANT SELECT, INSERT ON app.accounts TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.accounts;
