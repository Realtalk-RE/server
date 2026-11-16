-- +goose Up

CREATE TABLE app.portfolio_properties (
    id                uuid PRIMARY KEY,
    owner_id          uuid NOT NULL REFERENCES app.accounts (id) ON DELETE CASCADE,
    name              text NOT NULL CHECK (length(name) BETWEEN 1 AND 80),
    address           text NOT NULL DEFAULT '' CHECK (length(address) <= 200),
    city              text NOT NULL CHECK (length(city) BETWEEN 1 AND 80),
    market            text NOT NULL DEFAULT '' CHECK (market IN ('', 'PHX', 'AUS', 'DFW', 'IND', 'LAS')),
    property_type     text NOT NULL CHECK (property_type IN
                          ('single-family', 'multifamily', 'duplex', 'short-term', 'fixer', 'land', 'commercial')),
    units             smallint NOT NULL DEFAULT 1 CHECK (units BETWEEN 1 AND 1000),
    purchase_price    integer NOT NULL DEFAULT 0 CHECK (purchase_price BETWEEN 0 AND 1000000000),
    current_value     integer NOT NULL DEFAULT 0 CHECK (current_value BETWEEN 0 AND 1000000000),
    loan_balance      integer NOT NULL DEFAULT 0 CHECK (loan_balance BETWEEN 0 AND 1000000000),
    monthly_rent      integer NOT NULL DEFAULT 0 CHECK (monthly_rent BETWEEN 0 AND 10000000),
    monthly_mortgage  integer NOT NULL DEFAULT 0 CHECK (monthly_mortgage BETWEEN 0 AND 10000000),
    monthly_expenses  integer NOT NULL DEFAULT 0 CHECK (monthly_expenses BETWEEN 0 AND 10000000),
    created_at        timestamptz NOT NULL DEFAULT now(),
    updated_at        timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX portfolio_properties_owner_id_created_at_idx
    ON app.portfolio_properties (owner_id, created_at);

ALTER TABLE app.portfolio_properties ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.portfolio_properties FORCE ROW LEVEL SECURITY;

CREATE POLICY portfolio_properties_select ON app.portfolio_properties
    FOR SELECT TO __APP_ROLE__
    USING (owner_id = app.current_user_id());

CREATE POLICY portfolio_properties_insert ON app.portfolio_properties
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (owner_id = app.current_user_id());

CREATE POLICY portfolio_properties_update ON app.portfolio_properties
    FOR UPDATE TO __APP_ROLE__
    USING (owner_id = app.current_user_id())
    WITH CHECK (owner_id = app.current_user_id());

CREATE POLICY portfolio_properties_delete ON app.portfolio_properties
    FOR DELETE TO __APP_ROLE__
    USING (owner_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE, DELETE ON app.portfolio_properties TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.portfolio_properties;
