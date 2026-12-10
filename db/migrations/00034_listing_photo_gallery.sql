-- +goose Up

ALTER TABLE app.listings
    ADD COLUMN photo_urls text[] NOT NULL DEFAULT '{}'
        CHECK (
            cardinality(photo_urls) <= 10
            AND length(array_to_string(photo_urls, ' ')) <= 20480
        );

-- +goose Down

ALTER TABLE app.listings
    DROP COLUMN photo_urls;
