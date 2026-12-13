-- +goose Up

CREATE TABLE app.pros (
    id          uuid PRIMARY KEY REFERENCES app.profiles(id) ON DELETE CASCADE,
    role        text NOT NULL CHECK (role IN ('agent', 'lender', 'contractor', 'manager')),
    name        text NOT NULL CHECK (length(name) BETWEEN 2 AND 80),
    market      text NOT NULL CHECK (market IN ('PHX', 'AUS', 'DFW', 'IND', 'LAS')),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX pros_role_market_idx ON app.pros (role, market);

CREATE TABLE app.squad_invites (
    id            uuid PRIMARY KEY,
    owner_id      uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    pro_id        uuid NOT NULL REFERENCES app.pros(id) ON DELETE CASCADE,
    status        text NOT NULL DEFAULT 'pending' CHECK (status IN ('pending', 'accepted', 'declined')),
    created_at    timestamptz NOT NULL DEFAULT now(),
    responded_at  timestamptz,
    CONSTRAINT squad_invites_not_self CHECK (owner_id <> pro_id),
    CONSTRAINT squad_invites_responded CHECK ((status = 'pending') = (responded_at IS NULL)),
    CONSTRAINT squad_invites_owner_pro_key UNIQUE (owner_id, pro_id)
);

CREATE INDEX squad_invites_pro_status_idx ON app.squad_invites (pro_id, status);

ALTER TABLE app.pros ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.pros FORCE ROW LEVEL SECURITY;
ALTER TABLE app.squad_invites ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.squad_invites FORCE ROW LEVEL SECURITY;

CREATE POLICY pros_select ON app.pros
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY pros_insert ON app.pros
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (id = app.current_user_id());

CREATE POLICY pros_update ON app.pros
    FOR UPDATE TO __APP_ROLE__
    USING (id = app.current_user_id())
    WITH CHECK (id = app.current_user_id());

CREATE POLICY pros_delete ON app.pros
    FOR DELETE TO __APP_ROLE__
    USING (id = app.current_user_id());

CREATE POLICY squad_invites_select ON app.squad_invites
    FOR SELECT TO __APP_ROLE__
    USING (owner_id = app.current_user_id() OR pro_id = app.current_user_id());

CREATE POLICY squad_invites_insert ON app.squad_invites
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (owner_id = app.current_user_id() AND status = 'pending' AND responded_at IS NULL);

CREATE POLICY squad_invites_update ON app.squad_invites
    FOR UPDATE TO __APP_ROLE__
    USING (pro_id = app.current_user_id())
    WITH CHECK (pro_id = app.current_user_id());

CREATE POLICY squad_invites_delete ON app.squad_invites
    FOR DELETE TO __APP_ROLE__
    USING (owner_id = app.current_user_id() OR pro_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE, DELETE ON app.pros TO __APP_ROLE__;
GRANT SELECT, INSERT, DELETE ON app.squad_invites TO __APP_ROLE__;
GRANT UPDATE (status, responded_at) ON app.squad_invites TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.squad_invites;
DROP TABLE IF EXISTS app.pros;
