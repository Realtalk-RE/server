-- +goose Up

-- ============================================================
-- Article review (ENG-687)
-- ============================================================
--
-- Reviewers approve pending_review articles in the web app instead of with a
-- raw UPDATE. Two changes:
--
-- 1. A 'rejected' status, so a declined article leaves the queue but keeps
--    its row - the worker's source_url check still skips it, and nobody pays
--    to rewrite it again.
-- 2. The api role may now read unpublished rows, which the review queue
--    needs. Who counts as a reviewer is enforced in the handler
--    (ARTICLE_REVIEWERS); every public query already filters on
--    status = 'published' explicitly.

ALTER TABLE app.articles DROP CONSTRAINT articles_status_check;
ALTER TABLE app.articles ADD CONSTRAINT articles_status_check
    CHECK (status IN ('pending_review', 'published', 'rejected'));

CREATE POLICY articles_select_review ON app.articles
    FOR SELECT TO __APP_ROLE__
    USING (status IN ('pending_review', 'rejected'));

-- +goose Down

DROP POLICY IF EXISTS articles_select_review ON app.articles;
UPDATE app.articles SET status = 'pending_review' WHERE status = 'rejected';
ALTER TABLE app.articles DROP CONSTRAINT articles_status_check;
ALTER TABLE app.articles ADD CONSTRAINT articles_status_check
    CHECK (status IN ('pending_review', 'published'));
