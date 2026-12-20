-- +goose Up

ALTER TABLE app.posts
    ADD COLUMN article_id uuid REFERENCES app.articles(id) ON DELETE CASCADE;

ALTER TABLE app.posts DROP CONSTRAINT posts_category_check;
ALTER TABLE app.posts ADD CONSTRAINT posts_category_check
    CHECK (category IN ('', 'single-family', 'multifamily', 'short-term', 'fixers', 'land'));

ALTER TABLE app.posts ADD CONSTRAINT posts_article_or_category_check
    CHECK ((article_id IS NULL) = (category <> ''));

CREATE INDEX posts_article_id_created_at_idx ON app.posts (article_id, created_at DESC)
    WHERE article_id IS NOT NULL;

DROP POLICY posts_insert ON app.posts;
CREATE POLICY posts_insert ON app.posts
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (
        author_id = app.current_user_id()
        AND (
            article_id IS NULL
            OR EXISTS (
                SELECT 1 FROM app.articles a
                WHERE a.id = article_id AND a.status = 'published'
            )
        )
    );

-- +goose Down

DROP POLICY IF EXISTS posts_insert ON app.posts;
CREATE POLICY posts_insert ON app.posts
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (author_id = app.current_user_id());

DELETE FROM app.posts WHERE article_id IS NOT NULL;
DROP INDEX IF EXISTS app.posts_article_id_created_at_idx;
ALTER TABLE app.posts DROP CONSTRAINT IF EXISTS posts_article_or_category_check;
ALTER TABLE app.posts DROP CONSTRAINT posts_category_check;
ALTER TABLE app.posts ADD CONSTRAINT posts_category_check
    CHECK (category IN ('single-family', 'multifamily', 'short-term', 'fixers', 'land'));
ALTER TABLE app.posts DROP COLUMN IF EXISTS article_id;
