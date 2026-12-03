-- +goose Up

CREATE TABLE app.index_votes (
    account_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    scope       text NOT NULL CHECK (scope IN ('US', 'PHX', 'AUS', 'DFW', 'IND', 'LAS')),
    answer      text NOT NULL CHECK (answer IN ('buy', 'rent')),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (account_id, scope)
);

CREATE INDEX index_votes_scope_answer_idx ON app.index_votes (scope, answer);

ALTER TABLE app.index_votes ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.index_votes FORCE ROW LEVEL SECURITY;

CREATE POLICY index_votes_select ON app.index_votes
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY index_votes_insert ON app.index_votes
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY index_votes_update ON app.index_votes
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY index_votes_delete ON app.index_votes
    FOR DELETE TO __APP_ROLE__
    USING (account_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE, DELETE ON app.index_votes TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.index_votes;
