-- +goose Up

CREATE TABLE app.meter_uses (
    id          uuid PRIMARY KEY,
    account_id  uuid NOT NULL REFERENCES app.accounts(id),
    kind        text NOT NULL CHECK (kind IN ('article', 'calculator')),
    item        text NOT NULL CHECK (length(item) BETWEEN 1 AND 255),
    period      date NOT NULL CHECK (extract(day FROM period) = 1),
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (account_id, kind, period, item)
);

ALTER TABLE app.meter_uses ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.meter_uses FORCE ROW LEVEL SECURITY;

CREATE POLICY meter_uses_select ON app.meter_uses
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY meter_uses_insert ON app.meter_uses
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

GRANT SELECT, INSERT ON app.meter_uses TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.meter_uses;
