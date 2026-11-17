-- +goose Up

CREATE POLICY profiles_migrator_select ON app.profiles
    FOR SELECT TO __MIGRATOR_ROLE__
    USING (true);

CREATE POLICY profiles_migrator_verify ON app.profiles
    FOR UPDATE TO __MIGRATOR_ROLE__
    USING (true)
    WITH CHECK (true);

GRANT SELECT, UPDATE (verified) ON app.profiles TO __MIGRATOR_ROLE__;

-- +goose Down

REVOKE UPDATE (verified) ON app.profiles FROM __MIGRATOR_ROLE__;
DROP POLICY profiles_migrator_verify ON app.profiles;
DROP POLICY profiles_migrator_select ON app.profiles;
