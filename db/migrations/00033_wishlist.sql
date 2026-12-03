-- +goose Up

CREATE TABLE app.wishlist_items (
    account_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    listing_id  text NOT NULL CHECK (length(listing_id) BETWEEN 1 AND 200),
    market      text NOT NULL CHECK (market IN ('PHX', 'AUS', 'DFW', 'IND', 'LAS')),
    title       text NOT NULL DEFAULT '' CHECK (length(title) <= 200),
    specs       text NOT NULL DEFAULT '' CHECK (length(specs) <= 120),
    image       text NOT NULL DEFAULT '' CHECK (length(image) <= 2048),
    price       integer NOT NULL CHECK (price > 0),
    saved_at    timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, listing_id)
);

CREATE INDEX wishlist_items_account_saved_at_idx ON app.wishlist_items (account_id, saved_at DESC);

ALTER TABLE app.wishlist_items ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.wishlist_items FORCE ROW LEVEL SECURITY;

CREATE POLICY wishlist_items_select ON app.wishlist_items
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY wishlist_items_insert ON app.wishlist_items
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY wishlist_items_update ON app.wishlist_items
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY wishlist_items_delete ON app.wishlist_items
    FOR DELETE TO __APP_ROLE__
    USING (account_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE, DELETE ON app.wishlist_items TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.wishlist_items;
