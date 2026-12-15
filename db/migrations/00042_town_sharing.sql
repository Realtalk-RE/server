-- +goose Up

ALTER TABLE app.portfolio_properties
    ADD COLUMN latitude double precision,
    ADD COLUMN longitude double precision,
    ADD CONSTRAINT portfolio_properties_location_pair
        CHECK ((latitude IS NULL) = (longitude IS NULL)),
    ADD CONSTRAINT portfolio_properties_latitude_range
        CHECK (latitude IS NULL OR latitude BETWEEN -90 AND 90),
    ADD CONSTRAINT portfolio_properties_longitude_range
        CHECK (longitude IS NULL OR longitude BETWEEN -180 AND 180);

CREATE TABLE app.town_shares (
    id         uuid PRIMARY KEY,
    owner_id   uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    visibility text NOT NULL,
    updated_at timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT town_shares_owner_key UNIQUE (owner_id),
    CONSTRAINT town_shares_visibility_check CHECK (visibility IN ('area', 'exact'))
);

ALTER TABLE app.town_shares ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.town_shares FORCE ROW LEVEL SECURITY;

CREATE POLICY town_shares_select ON app.town_shares
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY town_shares_insert ON app.town_shares
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (owner_id = app.current_user_id());

CREATE POLICY town_shares_update ON app.town_shares
    FOR UPDATE TO __APP_ROLE__
    USING (owner_id = app.current_user_id())
    WITH CHECK (owner_id = app.current_user_id());

CREATE POLICY town_shares_delete ON app.town_shares
    FOR DELETE TO __APP_ROLE__
    USING (owner_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE, DELETE ON app.town_shares TO __APP_ROLE__;

CREATE POLICY portfolio_properties_select_town ON app.portfolio_properties
    FOR SELECT TO __APP_ROLE__
    USING (EXISTS (
        SELECT 1 FROM app.town_shares t WHERE t.owner_id = portfolio_properties.owner_id
    ));

-- +goose Down

DROP POLICY IF EXISTS portfolio_properties_select_town ON app.portfolio_properties;
DROP TABLE IF EXISTS app.town_shares;
ALTER TABLE app.portfolio_properties
    DROP CONSTRAINT IF EXISTS portfolio_properties_longitude_range,
    DROP CONSTRAINT IF EXISTS portfolio_properties_latitude_range,
    DROP CONSTRAINT IF EXISTS portfolio_properties_location_pair,
    DROP COLUMN IF EXISTS longitude,
    DROP COLUMN IF EXISTS latitude;
