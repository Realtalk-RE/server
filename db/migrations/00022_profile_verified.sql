-- +goose Up

ALTER TABLE app.profiles
    ADD COLUMN verified boolean NOT NULL DEFAULT false;

REVOKE INSERT, UPDATE ON app.profiles FROM __APP_ROLE__;
GRANT INSERT (id, handle, avatar_url, display_name, bio, location, created_at, updated_at)
    ON app.profiles TO __APP_ROLE__;
GRANT UPDATE (handle, avatar_url, display_name, bio, location, updated_at)
    ON app.profiles TO __APP_ROLE__;

-- +goose Down

REVOKE INSERT, UPDATE ON app.profiles FROM __APP_ROLE__;
GRANT INSERT, UPDATE ON app.profiles TO __APP_ROLE__;

ALTER TABLE app.profiles
    DROP COLUMN verified;
