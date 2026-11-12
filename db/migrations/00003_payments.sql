-- +goose Up

-- ============================================================
-- Subscriptions
-- ============================================================

CREATE TABLE app.subscriptions (
    id                      uuid PRIMARY KEY,
    account_id              uuid NOT NULL REFERENCES app.accounts(id),
    stripe_customer_id      text NOT NULL CHECK (length(stripe_customer_id) BETWEEN 1 AND 255),
    stripe_subscription_id  text NOT NULL UNIQUE CHECK (length(stripe_subscription_id) BETWEEN 1 AND 255),
    price_id                text NOT NULL CHECK (length(price_id) BETWEEN 1 AND 255),
    status                  text NOT NULL CHECK (length(status) BETWEEN 1 AND 64),
    current_period_end      timestamptz,
    created_at              timestamptz NOT NULL DEFAULT now(),
    updated_at              timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX subscriptions_account_id_idx ON app.subscriptions (account_id);
CREATE INDEX subscriptions_stripe_customer_id_idx ON app.subscriptions (stripe_customer_id);

-- ============================================================
-- Purchases
-- ============================================================

CREATE TABLE app.purchases (
    id                          uuid PRIMARY KEY,
    account_id                  uuid NOT NULL REFERENCES app.accounts(id),
    stripe_checkout_session_id  text NOT NULL UNIQUE CHECK (length(stripe_checkout_session_id) BETWEEN 1 AND 255),
    price_id                    text NOT NULL CHECK (length(price_id) BETWEEN 1 AND 255),
    status                      text NOT NULL CHECK (length(status) BETWEEN 1 AND 64),
    created_at                  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX purchases_account_id_idx ON app.purchases (account_id);

-- ============================================================
-- Row level security
-- ============================================================

ALTER TABLE app.subscriptions ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.subscriptions FORCE ROW LEVEL SECURITY;

ALTER TABLE app.purchases ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.purchases FORCE ROW LEVEL SECURITY;

-- ---- subscriptions ----------------------------------------------------

CREATE POLICY subscriptions_select ON app.subscriptions
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY subscriptions_insert ON app.subscriptions
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY subscriptions_update ON app.subscriptions
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

-- ---- purchases ----------------------------------------------------------

CREATE POLICY purchases_select ON app.purchases
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY purchases_insert ON app.purchases
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY purchases_update ON app.purchases
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

-- ============================================================
-- Grants
-- ============================================================

GRANT SELECT, INSERT, UPDATE ON app.subscriptions TO __APP_ROLE__;
GRANT SELECT, INSERT, UPDATE ON app.purchases TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.purchases;
DROP TABLE IF EXISTS app.subscriptions;
