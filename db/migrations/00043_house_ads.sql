-- +goose Up

CREATE TABLE app.house_ads (
    id          uuid PRIMARY KEY,
    sponsor     text NOT NULL CHECK (length(sponsor) BETWEEN 1 AND 40),
    headline    text NOT NULL CHECK (length(headline) BETWEEN 1 AND 60),
    body        text NOT NULL CHECK (length(body) BETWEEN 1 AND 120),
    cta         text NOT NULL CHECK (length(cta) BETWEEN 1 AND 20),
    url         text NOT NULL CHECK (url ~ '^https://' AND length(url) <= 2048),
    image       text NOT NULL CHECK (image ~ '^/ads/[a-z0-9-]+\.(png|jpg|webp)$' AND length(image) <= 120),
    placements  text[] NOT NULL CHECK (
        cardinality(placements) BETWEEN 1 AND 2
        AND placements <@ ARRAY['feed', 'short_term']
    ),
    status      text NOT NULL DEFAULT 'paused' CHECK (status IN ('active', 'paused')),
    updated_by  uuid REFERENCES app.accounts(id) ON DELETE SET NULL,
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX house_ads_updated_by_idx ON app.house_ads (updated_by);
CREATE INDEX house_ads_active_idx ON app.house_ads (id) WHERE status = 'active';

CREATE TABLE app.house_ad_events (
    id          uuid PRIMARY KEY,
    ad_id       uuid NOT NULL REFERENCES app.house_ads(id) ON DELETE CASCADE,
    placement   text NOT NULL CHECK (placement IN ('feed', 'short_term')),
    kind        text NOT NULL CHECK (kind IN ('impression', 'click')),
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX house_ad_events_ad_id_created_at_idx ON app.house_ad_events (ad_id, created_at);
CREATE INDEX house_ad_events_created_at_idx ON app.house_ad_events (created_at);

ALTER TABLE app.house_ads ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.house_ads FORCE ROW LEVEL SECURITY;
ALTER TABLE app.house_ad_events ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.house_ad_events FORCE ROW LEVEL SECURITY;

CREATE POLICY house_ads_select ON app.house_ads
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY house_ads_insert ON app.house_ads
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (updated_by = app.current_user_id());

CREATE POLICY house_ads_update ON app.house_ads
    FOR UPDATE TO __APP_ROLE__
    USING (app.current_user_id() IS NOT NULL)
    WITH CHECK (updated_by = app.current_user_id());

CREATE POLICY house_ads_seed ON app.house_ads
    FOR INSERT TO __MIGRATOR_ROLE__
    WITH CHECK (updated_by IS NULL);

CREATE POLICY house_ad_events_select ON app.house_ad_events
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY house_ad_events_insert ON app.house_ad_events
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (true);

GRANT SELECT, INSERT, UPDATE ON app.house_ads TO __APP_ROLE__;
GRANT SELECT, INSERT ON app.house_ad_events TO __APP_ROLE__;

INSERT INTO app.house_ads (id, sponsor, headline, body, cta, url, image, placements, status)
VALUES
    (
        'b6a7c1de-5a0f-4c53-9a55-0f1c5a1e0001',
        'Better Guests',
        'Know who’s booking your rental',
        'See each guest’s profile and score before you say yes.',
        'Get early access',
        'https://www.better-guests.com',
        '/ads/better-guests-request.webp',
        ARRAY['feed', 'short_term'],
        'active'
    ),
    (
        'b6a7c1de-5a0f-4c53-9a55-0f1c5a1e0002',
        'Better Guests',
        'Good guests should pay less',
        'Pick a percent off for each guest tier. Better guests get more off.',
        'Get early access',
        'https://www.better-guests.com',
        '/ads/better-guests-otter.webp',
        ARRAY['feed', 'short_term'],
        'active'
    );

-- +goose Down

DROP TABLE IF EXISTS app.house_ad_events;
DROP TABLE IF EXISTS app.house_ads;
