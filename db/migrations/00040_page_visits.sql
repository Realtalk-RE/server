-- +goose Up

CREATE TABLE app.page_visits (
    id          uuid PRIMARY KEY,
    path        text NOT NULL CHECK (length(path) BETWEEN 1 AND 120),
    visitor     text NOT NULL CHECK (length(visitor) BETWEEN 10 AND 70),
    visited_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX page_visits_visited_at_path_idx ON app.page_visits (visited_at DESC, path);

ALTER TABLE app.page_visits ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.page_visits FORCE ROW LEVEL SECURITY;

CREATE POLICY page_visits_select ON app.page_visits
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY page_visits_insert ON app.page_visits
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (true);

GRANT SELECT, INSERT ON app.page_visits TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.page_visits;
