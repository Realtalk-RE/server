-- +goose Up

ALTER TABLE app.listings
    ADD COLUMN image_url text NOT NULL DEFAULT ''
        CHECK (image_url = '' OR image_url ~ '^https://[^/]+/.+');

-- +goose Down

ALTER TABLE app.listings
    DROP COLUMN image_url;
