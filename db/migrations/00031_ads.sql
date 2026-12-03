-- +goose Up

CREATE TABLE app.ads (
    id          uuid PRIMARY KEY,
    account_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    headline    text NOT NULL CHECK (length(headline) BETWEEN 1 AND 60),
    body        text NOT NULL CHECK (length(body) BETWEEN 1 AND 120),
    cta         text NOT NULL CHECK (length(cta) BETWEEN 1 AND 20),
    url         text NOT NULL CHECK (url ~ '^https://' AND length(url) <= 2048),
    topic       text NOT NULL CHECK (topic IN ('news', 'listings', 'forums')),
    status      text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'active', 'paused', 'rejected')),
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX ads_account_id_idx ON app.ads (account_id);
CREATE INDEX ads_serving_idx ON app.ads (topic) WHERE status = 'active';
CREATE INDEX ads_pending_idx ON app.ads (created_at) WHERE status = 'pending';

CREATE TABLE app.ad_topups (
    id                 uuid PRIMARY KEY,
    account_id         uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    stripe_session_id  text NOT NULL UNIQUE CHECK (length(stripe_session_id) BETWEEN 1 AND 255),
    amount_cents       integer NOT NULL CHECK (amount_cents > 0),
    created_at         timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX ad_topups_account_id_idx ON app.ad_topups (account_id);

CREATE TABLE app.ad_events (
    id          uuid PRIMARY KEY,
    ad_id       uuid NOT NULL REFERENCES app.ads(id) ON DELETE CASCADE,
    kind        text NOT NULL CHECK (kind IN ('impression', 'click')),
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX ad_events_ad_id_kind_idx ON app.ad_events (ad_id, kind);

ALTER TABLE app.ads ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.ads FORCE ROW LEVEL SECURITY;
ALTER TABLE app.ad_topups ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.ad_topups FORCE ROW LEVEL SECURITY;
ALTER TABLE app.ad_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.ad_events FORCE ROW LEVEL SECURITY;

CREATE POLICY ads_select ON app.ads
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY ads_insert ON app.ads
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id() AND status = 'pending');

CREATE POLICY ads_update ON app.ads
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id() OR status = 'pending')
    WITH CHECK (true);

CREATE POLICY ad_topups_select ON app.ad_topups
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY ad_topups_insert ON app.ad_topups
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY ad_events_select ON app.ad_events
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY ad_events_insert ON app.ad_events
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (true);

GRANT SELECT, INSERT, UPDATE ON app.ads TO __APP_ROLE__;
GRANT SELECT, INSERT ON app.ad_topups TO __APP_ROLE__;
GRANT SELECT, INSERT ON app.ad_events TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.ad_events;
DROP TABLE IF EXISTS app.ad_topups;
DROP TABLE IF EXISTS app.ads;
