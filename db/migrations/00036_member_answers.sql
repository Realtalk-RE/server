-- +goose Up

CREATE TABLE app.member_answers (
    account_id  uuid PRIMARY KEY REFERENCES app.accounts(id) ON DELETE CASCADE,
    role        text NOT NULL DEFAULT '' CHECK (role IN ('', 'new', 'investor', 'agent', 'lender', 'contractor', 'manager')),
    strategies  text[] NOT NULL DEFAULT '{}' CHECK (cardinality(strategies) <= 7),
    market_ids  text[] NOT NULL DEFAULT '{}' CHECK (cardinality(market_ids) <= 5),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

ALTER TABLE app.member_answers ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.member_answers FORCE ROW LEVEL SECURITY;

CREATE POLICY member_answers_select ON app.member_answers
    FOR SELECT TO __APP_ROLE__
    USING (account_id = app.current_user_id());

CREATE POLICY member_answers_insert ON app.member_answers
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY member_answers_update ON app.member_answers
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

GRANT SELECT, INSERT, UPDATE ON app.member_answers TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.member_answers;
