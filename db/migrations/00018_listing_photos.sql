-- +goose Up

ALTER TABLE app.listings
    ADD COLUMN image_key text NOT NULL DEFAULT ''
        CHECK (image_key = '' OR image_key ~ '^users/[0-9a-f-]{36}/[0-9a-f-]{36}\.(jpg|png|webp)$');

-- +goose Down

ALTER TABLE app.listings
    DROP COLUMN image_key;
