-- +goose Up

-- ============================================================
-- Articles
-- ============================================================
--
-- Rewritten real-estate news items for the home feed. Unlike
-- subscriptions/purchases/accounts, these rows have no owning account - the
-- content is public, not tenant data - so row-level security here scopes on
-- status rather than on app.current_user_id(). Only app.articles_worker
-- (see apps/server/cmd/articles-worker) writes rows; the api service only
-- reads published ones.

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

-- ============================================================
-- Row level security
-- ============================================================

ALTER TABLE app.articles ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.articles FORCE ROW LEVEL SECURITY;

-- Public, unauthenticated reads only ever see published rows - a
-- pending_review row is never returned to a client, regardless of caller.
CREATE POLICY articles_select ON app.articles
    FOR SELECT TO __APP_ROLE__
    USING (status = 'published');

-- Writes aren't scoped to a user (there is none for this table); only
-- cmd/articles-worker's code path ever calls Insert, which the database
-- grant alone doesn't restrict - the same way other stores' grants are
-- already broader than any one caller's actual usage.
CREATE POLICY articles_insert ON app.articles
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (true);

CREATE POLICY articles_update ON app.articles
    FOR UPDATE TO __APP_ROLE__
    USING (true)
    WITH CHECK (true);

-- ============================================================
-- Grants
-- ============================================================

GRANT SELECT, INSERT, UPDATE ON app.articles TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.articles;
