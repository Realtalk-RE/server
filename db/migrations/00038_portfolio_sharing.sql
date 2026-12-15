-- +goose Up

ALTER TABLE app.portfolio_properties
    ADD COLUMN is_public boolean NOT NULL DEFAULT false;

CREATE INDEX portfolio_properties_public_owner_id_created_at_idx
    ON app.portfolio_properties (owner_id, created_at)
    WHERE is_public;

CREATE POLICY portfolio_properties_select_public ON app.portfolio_properties
    FOR SELECT TO __APP_ROLE__
    USING (is_public);

-- +goose Down

DROP POLICY IF EXISTS portfolio_properties_select_public ON app.portfolio_properties;
DROP INDEX IF EXISTS app.portfolio_properties_public_owner_id_created_at_idx;
ALTER TABLE app.portfolio_properties DROP COLUMN IF EXISTS is_public;
