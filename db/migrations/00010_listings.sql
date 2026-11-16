-- +goose Up

-- ============================================================
-- Listings: homes for sale that members post themselves
-- ============================================================
--
-- The map (/map) merges these with third-party listings (RentCast), which
-- are never stored here. Like forum posts, a listing is public: anyone,
-- signed in or out, can read every row. Writes are pinned to
-- app.current_user_id(), so the database itself refuses a listing posted
-- or deleted in someone else's name.
--
-- Every listing links out to where the home is actually listed (Zillow,
-- Redfin, a broker's site...): listing_url is required and https-only.

CREATE TABLE app.listings (
    id              uuid PRIMARY KEY,
    author_id       uuid NOT NULL REFERENCES app.profiles(id) ON DELETE CASCADE,
    market          text NOT NULL CHECK (market IN ('PHX', 'AUS', 'DFW', 'IND', 'LAS')),
    title           text NOT NULL CHECK (length(title) BETWEEN 1 AND 120),
    address         text NOT NULL CHECK (length(address) BETWEEN 1 AND 200),
    city            text NOT NULL CHECK (length(city) BETWEEN 1 AND 80),
    state           text NOT NULL CHECK (state ~ '^[A-Z]{2}$'),
    zip_code        text NOT NULL DEFAULT '' CHECK (length(zip_code) <= 10),
    latitude        double precision NOT NULL CHECK (latitude BETWEEN -90 AND 90),
    longitude       double precision NOT NULL CHECK (longitude BETWEEN -180 AND 180),
    price           integer NOT NULL CHECK (price > 0),
    original_price  integer NOT NULL DEFAULT 0 CHECK (original_price = 0 OR original_price > price),
    bedrooms        smallint NOT NULL DEFAULT 0 CHECK (bedrooms BETWEEN 0 AND 100),
    bathrooms       numeric(4, 1) NOT NULL DEFAULT 0 CHECK (bathrooms BETWEEN 0 AND 100),
    square_feet     integer NOT NULL DEFAULT 0 CHECK (square_feet BETWEEN 0 AND 1000000),
    property_type   text NOT NULL CHECK (property_type IN
                        ('Single Family', 'Condo', 'Townhouse', 'Manufactured', 'Multi-Family', 'Land')),
    units           smallint NOT NULL DEFAULT 0 CHECK (units BETWEEN 0 AND 1000),
    rent_estimate   integer NOT NULL DEFAULT 0 CHECK (rent_estimate BETWEEN 0 AND 1000000),
    listing_url     text NOT NULL CHECK (listing_url ~ '^https://' AND length(listing_url) <= 2048),
    created_at      timestamptz NOT NULL DEFAULT now()
);

-- Serves the map's "this market, newest first" search.
CREATE INDEX listings_market_created_at_idx ON app.listings (market, created_at DESC);
-- The foreign key's cascade, and "my listings".
CREATE INDEX listings_author_id_idx ON app.listings (author_id);

ALTER TABLE app.listings ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.listings FORCE ROW LEVEL SECURITY;

CREATE POLICY listings_select ON app.listings
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY listings_insert ON app.listings
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (author_id = app.current_user_id());

CREATE POLICY listings_delete ON app.listings
    FOR DELETE TO __APP_ROLE__
    USING (author_id = app.current_user_id());

-- No UPDATE yet: editing a listing isn't built.
GRANT SELECT, INSERT, DELETE ON app.listings TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.listings;
