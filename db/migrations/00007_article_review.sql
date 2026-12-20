-- +goose Up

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
