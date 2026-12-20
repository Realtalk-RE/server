-- +goose Up

ALTER TABLE app.articles
    ADD COLUMN body jsonb NOT NULL DEFAULT '[]'::jsonb
        CHECK (jsonb_typeof(body) = 'array' AND length(body::text) <= 20000);

-- +goose Down

ALTER TABLE app.articles DROP COLUMN IF EXISTS body;
