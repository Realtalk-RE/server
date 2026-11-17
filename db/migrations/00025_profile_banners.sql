-- +goose Up

CREATE TABLE app.profile_banners (
    profile_id    uuid PRIMARY KEY REFERENCES app.profiles(id) ON DELETE CASCADE,
    content_type  text NOT NULL CHECK (content_type IN ('image/jpeg', 'image/png', 'image/webp')),
    image         bytea NOT NULL CHECK (octet_length(image) BETWEEN 1 AND 1048576),
    updated_at    timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE app.profile_banners ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.profile_banners FORCE ROW LEVEL SECURITY;

CREATE POLICY profile_banners_select ON app.profile_banners
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY profile_banners_insert ON app.profile_banners
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (profile_id = app.current_user_id());

CREATE POLICY profile_banners_update ON app.profile_banners
    FOR UPDATE TO __APP_ROLE__
    USING (profile_id = app.current_user_id())
    WITH CHECK (profile_id = app.current_user_id());

CREATE POLICY profile_banners_delete ON app.profile_banners
    FOR DELETE TO __APP_ROLE__
    USING (profile_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE, DELETE ON app.profile_banners TO __APP_ROLE__;

-- +goose Down

DROP TABLE app.profile_banners;
