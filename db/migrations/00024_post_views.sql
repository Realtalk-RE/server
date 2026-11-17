-- +goose Up

CREATE TABLE app.post_views (
    post_id     uuid NOT NULL REFERENCES app.posts(id) ON DELETE CASCADE,
    viewer_key  text NOT NULL CHECK (viewer_key ~ '^[0-9a-f]{64}$'),
    created_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (post_id, viewer_key)
);

ALTER TABLE app.post_views ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.post_views FORCE ROW LEVEL SECURITY;

CREATE POLICY post_views_select ON app.post_views
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY post_views_insert ON app.post_views
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (true);

GRANT SELECT, INSERT ON app.post_views TO __APP_ROLE__;

-- +goose Down

DROP TABLE app.post_views;
