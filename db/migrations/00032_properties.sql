-- +goose Up

CREATE TABLE app.properties (
    id               text PRIMARY KEY CHECK (length(id) BETWEEN 1 AND 40),
    street           text NOT NULL DEFAULT '',
    unit             text NOT NULL DEFAULT '',
    city             text NOT NULL DEFAULT '',
    state            text NOT NULL CHECK (state ~ '^[A-Z]{2}$'),
    zip_code         text NOT NULL DEFAULT '',
    latitude         double precision NOT NULL CHECK (latitude BETWEEN -90 AND 90),
    longitude        double precision NOT NULL CHECK (longitude BETWEEN -180 AND 180),
    parcel_apn       text NOT NULL DEFAULT '',
    county_fips      text NOT NULL DEFAULT '',
    property_type    text NOT NULL,
    bedrooms         smallint,
    bathrooms        real,
    square_feet      integer,
    lot_square_feet  integer,
    year_built       smallint,
    heating_type     text NOT NULL DEFAULT '',
    central_air      boolean,
    pool             boolean,
    garage           boolean,
    waterfront       boolean,
    fireplace        boolean,
    basement         boolean,
    last_sold_price  integer,
    last_sold_date   date
);

CREATE INDEX properties_state_zip_idx ON app.properties (state, zip_code);

ALTER TABLE app.properties ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.properties FORCE ROW LEVEL SECURITY;

CREATE POLICY properties_select ON app.properties
    FOR SELECT TO __APP_ROLE__
    USING (true);

GRANT SELECT ON app.properties TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.properties;
