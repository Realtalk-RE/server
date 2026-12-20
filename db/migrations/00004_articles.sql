-- +goose Up

CREATE TABLE app.articles (
    id               uuid PRIMARY KEY,
    source_url       text NOT NULL UNIQUE CHECK (length(source_url) BETWEEN 1 AND 2048),
    source_outlet    text NOT NULL CHECK (length(source_outlet) BETWEEN 1 AND 255),
    topic            text NOT NULL CHECK (topic IN ('Local', 'Market', 'Policy', 'Rates', 'Investing')),
    headline         text NOT NULL CHECK (length(headline) BETWEEN 1 AND 500),
    dek              text NOT NULL CHECK (length(dek) BETWEEN 1 AND 1000),
    sentiment        text NOT NULL DEFAULT '' CHECK (sentiment IN ('', 'up', 'down')),
    sentiment_label  text NOT NULL DEFAULT '' CHECK (length(sentiment_label) <= 100),
    status           text NOT NULL DEFAULT 'pending_review' CHECK (status IN ('pending_review', 'published')),
    published_at     timestamptz NOT NULL,
    created_at       timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX articles_status_published_at_idx ON app.articles (status, published_at DESC);

ALTER TABLE app.articles ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.articles FORCE ROW LEVEL SECURITY;

CREATE POLICY articles_select ON app.articles
    FOR SELECT TO __APP_ROLE__
    USING (status = 'published');

CREATE POLICY articles_insert ON app.articles
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (true);

CREATE POLICY articles_update ON app.articles
    FOR UPDATE TO __APP_ROLE__
    USING (true)
    WITH CHECK (true);

GRANT SELECT, INSERT, UPDATE ON app.articles TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.articles;
