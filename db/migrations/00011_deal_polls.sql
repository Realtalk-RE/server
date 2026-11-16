-- +goose Up

-- ============================================================
-- Deal polls: "Would you buy this?" (canvas artboard 11, /polls)
-- ============================================================
--
-- A member posts a home with a question; everyone signed in votes Buy, Pass
-- or Counter, once each (changing a vote replaces it), and may say why in
-- one line. Polls, votes and reasons are public to read - the page shows
-- every count and reason signed out. Writes are pinned to
-- app.current_user_id(), so the database refuses a poll or vote in someone
-- else's name.
--
-- These are separate from the forum's post polls (app.polls): a deal poll
-- has fixed answers, carries a property, and keeps a reason with each vote.

CREATE TABLE app.deal_polls (
    id              uuid PRIMARY KEY,
    author_id       uuid NOT NULL REFERENCES app.profiles(id) ON DELETE CASCADE,
    market          text NOT NULL CHECK (market IN ('PHX', 'AUS', 'DFW', 'IND', 'LAS')),
    prompt          text NOT NULL CHECK (length(prompt) BETWEEN 1 AND 280),
    -- The home, as it was when the poll was posted.
    listing_id      text NOT NULL DEFAULT '' CHECK (length(listing_id) <= 200),
    image           text NOT NULL DEFAULT '' CHECK (length(image) <= 2048),
    image_alt       text NOT NULL DEFAULT '' CHECK (length(image_alt) <= 200),
    price           integer NOT NULL CHECK (price > 0),
    original_price  integer NOT NULL DEFAULT 0 CHECK (original_price = 0 OR original_price > price),
    specs           text NOT NULL DEFAULT '' CHECK (length(specs) <= 120),
    created_at      timestamptz NOT NULL DEFAULT now(),
    closes_at       timestamptz NOT NULL,
    CHECK (closes_at > created_at AND closes_at <= created_at + interval '14 days')
);

-- Serves "this market's polls, newest first" and "every poll, newest first".
CREATE INDEX deal_polls_market_created_at_idx ON app.deal_polls (market, created_at DESC);
CREATE INDEX deal_polls_created_at_idx ON app.deal_polls (created_at DESC);
CREATE INDEX deal_polls_author_id_idx ON app.deal_polls (author_id);

CREATE TABLE app.deal_poll_votes (
    poll_id     uuid NOT NULL REFERENCES app.deal_polls(id) ON DELETE CASCADE,
    account_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    answer      text NOT NULL CHECK (answer IN ('buy', 'pass', 'counter')),
    reason      text NOT NULL DEFAULT '' CHECK (length(reason) <= 280),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (poll_id, account_id)
);

-- The primary key serves per-poll counts; this serves the account cascade.
CREATE INDEX deal_poll_votes_account_id_idx ON app.deal_poll_votes (account_id);
-- Serves "this poll's latest reasons".
CREATE INDEX deal_poll_votes_reasons_idx ON app.deal_poll_votes (poll_id, updated_at DESC)
    WHERE reason <> '';

ALTER TABLE app.deal_polls ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.deal_polls FORCE ROW LEVEL SECURITY;
ALTER TABLE app.deal_poll_votes ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.deal_poll_votes FORCE ROW LEVEL SECURITY;

CREATE POLICY deal_polls_select ON app.deal_polls
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY deal_polls_insert ON app.deal_polls
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (author_id = app.current_user_id());

CREATE POLICY deal_polls_delete ON app.deal_polls
    FOR DELETE TO __APP_ROLE__
    USING (author_id = app.current_user_id());

CREATE POLICY deal_poll_votes_select ON app.deal_poll_votes
    FOR SELECT TO __APP_ROLE__
    USING (true);

-- A vote only goes on a poll that is still open.
CREATE POLICY deal_poll_votes_insert ON app.deal_poll_votes
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (
        account_id = app.current_user_id()
        AND EXISTS (SELECT 1 FROM app.deal_polls p WHERE p.id = poll_id AND p.closes_at > now())
    );

CREATE POLICY deal_poll_votes_update ON app.deal_poll_votes
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (
        account_id = app.current_user_id()
        AND EXISTS (SELECT 1 FROM app.deal_polls p WHERE p.id = poll_id AND p.closes_at > now())
    );

CREATE POLICY deal_poll_votes_delete ON app.deal_poll_votes
    FOR DELETE TO __APP_ROLE__
    USING (account_id = app.current_user_id());

GRANT SELECT, INSERT, DELETE ON app.deal_polls TO __APP_ROLE__;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.deal_poll_votes TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.deal_poll_votes;
DROP TABLE IF EXISTS app.deal_polls;
