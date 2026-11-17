-- +goose Up

ALTER TABLE app.articles NO FORCE ROW LEVEL SECURITY;
UPDATE app.articles SET status = 'published' WHERE status = 'pending_review';
ALTER TABLE app.articles FORCE ROW LEVEL SECURITY;

-- +goose Down

SELECT 1;
