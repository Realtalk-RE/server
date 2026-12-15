-- +goose Up

CREATE TABLE app.follows (
    id           uuid PRIMARY KEY,
    follower_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    followee_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    created_at   timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT follows_not_self CHECK (follower_id <> followee_id),
    CONSTRAINT follows_follower_followee_key UNIQUE (follower_id, followee_id)
);

CREATE INDEX follows_follower_id_created_at_idx ON app.follows (follower_id, created_at DESC, id DESC);
CREATE INDEX follows_followee_id_created_at_idx ON app.follows (followee_id, created_at DESC, id DESC);

ALTER TABLE app.follows ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.follows FORCE ROW LEVEL SECURITY;

CREATE POLICY follows_select ON app.follows
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY follows_insert ON app.follows
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (follower_id = app.current_user_id());

CREATE POLICY follows_delete ON app.follows
    FOR DELETE TO __APP_ROLE__
    USING (follower_id = app.current_user_id());

GRANT SELECT, INSERT, DELETE ON app.follows TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.follows;
