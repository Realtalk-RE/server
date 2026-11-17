-- +goose Up

ALTER TABLE app.profiles
    ADD COLUMN display_name text NOT NULL DEFAULT '' CHECK (char_length(display_name) <= 50),
    ADD COLUMN bio          text NOT NULL DEFAULT '' CHECK (char_length(bio) <= 160),
    ADD COLUMN location     text NOT NULL DEFAULT '' CHECK (char_length(location) <= 40);

-- +goose Down

ALTER TABLE app.profiles
    DROP COLUMN display_name,
    DROP COLUMN bio,
    DROP COLUMN location;
