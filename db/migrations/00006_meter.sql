-- +goose Up

-- ============================================================
-- Meter: free article views and calculator runs (ENG-699)
-- ============================================================
--
-- One row per counted use. Non-members get 5 articles and 4 calculator runs
-- each calendar month (period = the first day of that month, UTC). Members
-- are never written here. Re-reading the same article in the same month
-- does not count again, which the unique key enforces; each calculator run
-- carries its own id, so every run counts once even if the request retries.

CREATE TABLE app.meter_uses (
    id          uuid PRIMARY KEY,
    account_id  uuid NOT NULL REFERENCES app.accounts(id),
    kind        text NOT NULL CHECK (kind IN ('article', 'calculator')),
    item        text NOT NULL CHECK (length(item) BETWEEN 1 AND 255),
    period      date NOT NULL CHECK (extract(day FROM period) = 1),
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (account_id, kind, period, item)
);

-- The unique key's index also serves the per-month count
-- (account_id, kind, period).

ALTER TABLE app.meter_uses ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.meter_uses FORCE ROW LEVEL SECURITY;

CREATE POLICY meter_uses_select ON app.meter_uses
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY meter_uses_insert ON app.meter_uses
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

-- Uses are never edited or deleted by the API.
GRANT SELECT, INSERT ON app.meter_uses TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.meter_uses;
