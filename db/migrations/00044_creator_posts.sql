-- +goose Up

CREATE TABLE app.creator_posts (
    platform      text NOT NULL CHECK (platform IN ('youtube', 'podcast', 'blog', 'x', 'instagram', 'bluesky')),
    handle        text NOT NULL CHECK (length(handle) BETWEEN 1 AND 253),
    external_id   text NOT NULL CHECK (length(external_id) BETWEEN 1 AND 500),
    creator_id    text NOT NULL CHECK (creator_id ~ '^[a-z0-9-]{1,80}$'),
    title         text NOT NULL DEFAULT '' CHECK (length(title) <= 300),
    excerpt       text NOT NULL DEFAULT '' CHECK (length(excerpt) <= 300),
    url           text NOT NULL CHECK (url ~ '^https://' AND length(url) <= 2048),
    image_url     text NOT NULL DEFAULT ''
                      CHECK (image_url = '' OR (image_url ~ '^https://' AND length(image_url) <= 2048)),
    published_at  timestamptz NOT NULL,
    fetched_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (platform, handle, external_id),
    CHECK (title <> '' OR excerpt <> '')
);

CREATE INDEX creator_posts_account_published_at_idx
    ON app.creator_posts (platform, handle, published_at DESC);

ALTER TABLE app.creator_posts ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.creator_posts FORCE ROW LEVEL SECURITY;

CREATE POLICY creator_posts_select ON app.creator_posts
    FOR SELECT TO __APP_ROLE__ USING (true);
CREATE POLICY creator_posts_insert ON app.creator_posts
    FOR INSERT TO __APP_ROLE__ WITH CHECK (true);
CREATE POLICY creator_posts_delete ON app.creator_posts
    FOR DELETE TO __APP_ROLE__ USING (true);

GRANT SELECT, INSERT, DELETE ON app.creator_posts TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.creator_posts;
