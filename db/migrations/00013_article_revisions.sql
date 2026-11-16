-- +goose Up

CREATE TABLE app.article_revisions (
    id          uuid PRIMARY KEY,
    article_id  uuid NOT NULL REFERENCES app.articles (id) ON DELETE CASCADE,
    topic       text NOT NULL CHECK (topic IN ('Local', 'Market', 'Policy', 'Rates', 'Investing')),
    headline    text NOT NULL CHECK (length(headline) BETWEEN 1 AND 500),
    dek         text NOT NULL CHECK (length(dek) BETWEEN 1 AND 1000),
    body        jsonb NOT NULL DEFAULT '[]'::jsonb
                    CHECK (jsonb_typeof(body) = 'array' AND length(body::text) <= 20000),
    edited_by   text NOT NULL CHECK (length(edited_by) BETWEEN 1 AND 255),
    edited_via  text NOT NULL CHECK (edited_via IN ('site', 'claude')),
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX article_revisions_article_id_created_at_idx
    ON app.article_revisions (article_id, created_at DESC);

ALTER TABLE app.article_revisions ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.article_revisions FORCE ROW LEVEL SECURITY;

CREATE POLICY article_revisions_select ON app.article_revisions
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY article_revisions_insert ON app.article_revisions
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (true);

GRANT SELECT, INSERT ON app.article_revisions TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.article_revisions;
