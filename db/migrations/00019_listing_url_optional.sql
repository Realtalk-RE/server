-- +goose Up

ALTER TABLE app.listings
    ALTER COLUMN listing_url SET DEFAULT '',
    DROP CONSTRAINT listings_listing_url_check,
    ADD CONSTRAINT listings_listing_url_check
        CHECK (listing_url = '' OR (listing_url ~ '^https://' AND length(listing_url) <= 2048));

-- +goose Down

ALTER TABLE app.listings
    DROP CONSTRAINT listings_listing_url_check,
    ADD CONSTRAINT listings_listing_url_check
        CHECK (listing_url ~ '^https://' AND length(listing_url) <= 2048),
    ALTER COLUMN listing_url DROP DEFAULT;
