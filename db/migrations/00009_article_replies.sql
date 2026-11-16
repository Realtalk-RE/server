-- +goose Up

-- ============================================================
-- Article replies: forum posts attached to a news story
-- ============================================================
--
-- A take on a story (N3b, /news/[slug]/discussion) is an app.posts row with
-- article_id set. It is a top-level post (parent_id IS NULL) of that
-- article's discussion, and replies under it inherit the article_id, so a
-- whole conversation stays with its story. Article posts belong to no forum:
-- their category is '' and the forum feed leaves them out.
--
-- No new table, so no new grants: the column rides on app.posts' existing
-- grants and policies. posts_insert is tightened so the database itself
-- refuses a take on an article that isn't published - app.articles'
-- articles_select_review policy lets the app role see pending_review rows,
-- so the subquery names status = 'published' explicitly rather than relying
-- on articles_select.

ALTER TABLE app.posts
    ADD COLUMN article_id uuid REFERENCES app.articles(id) ON DELETE CASCADE;

ALTER TABLE app.posts DROP CONSTRAINT posts_category_check;
ALTER TABLE app.posts ADD CONSTRAINT posts_category_check
    CHECK (category IN ('', 'single-family', 'multifamily', 'short-term', 'fixers', 'land'));

-- A post is either in a forum (has a category) or on an article (has
-- article_id) - never both, never neither.
ALTER TABLE app.posts ADD CONSTRAINT posts_article_or_category_check
    CHECK ((article_id IS NULL) = (category <> ''));

-- Serves "this article's takes" (WHERE article_id = $1 AND parent_id IS
-- NULL) for both sorts, and the foreign key's cascade.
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
