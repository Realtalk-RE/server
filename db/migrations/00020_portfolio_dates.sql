-- +goose Up

ALTER TABLE app.portfolio_properties
    ADD COLUMN purchased_on date,
    ADD COLUMN value_as_of date;

-- +goose Down

ALTER TABLE app.portfolio_properties
    DROP COLUMN IF EXISTS value_as_of,
    DROP COLUMN IF EXISTS purchased_on;
