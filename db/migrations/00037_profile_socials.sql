-- +goose Up

ALTER TABLE app.profiles
    ADD COLUMN instagram text CHECK (char_length(instagram) <= 200),
    ADD COLUMN linkedin  text CHECK (char_length(linkedin) <= 200),
    ADD COLUMN x         text CHECK (char_length(x) <= 200),
    ADD COLUMN youtube   text CHECK (char_length(youtube) <= 200),
    ADD COLUMN website   text CHECK (char_length(website) <= 200);

REVOKE INSERT, UPDATE ON app.profiles FROM __APP_ROLE__;
GRANT INSERT (id, handle, avatar_url, display_name, bio, location, instagram, linkedin, x, youtube, website, created_at, updated_at)
    ON app.profiles TO __APP_ROLE__;
GRANT UPDATE (handle, avatar_url, display_name, bio, location, instagram, linkedin, x, youtube, website, updated_at)
    ON app.profiles TO __APP_ROLE__;

-- +goose Down

REVOKE INSERT, UPDATE ON app.profiles FROM __APP_ROLE__;
GRANT INSERT (id, handle, avatar_url, display_name, bio, location, created_at, updated_at)
    ON app.profiles TO __APP_ROLE__;
GRANT UPDATE (handle, avatar_url, display_name, bio, location, updated_at)
    ON app.profiles TO __APP_ROLE__;

ALTER TABLE app.profiles
    DROP COLUMN instagram,
    DROP COLUMN linkedin,
    DROP COLUMN x,
    DROP COLUMN youtube,
    DROP COLUMN website;
