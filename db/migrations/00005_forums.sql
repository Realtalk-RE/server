-- +goose Up

-- ============================================================
-- Forums: profiles, posts, reactions, reposts, shares, polls
-- ============================================================
--
-- Forum content is public: every signed-in or signed-out viewer can read
-- every post, reaction count and poll result. Writes are tenant data, so
-- every INSERT/UPDATE/DELETE policy below pins the row to
-- app.current_user_id() - the database itself refuses an edit or delete of
-- somebody else's post, reaction, repost, share or vote, independently of
-- the ownership checks in internal/forums.
--
-- Posts and polls reference app.profiles (a post is shown under a handle);
-- reactions, reposts, shares and votes reference app.accounts, which the
-- auth middleware always provisions, so a member can react before they have
-- picked a handle.

-- ---- profiles -------------------------------------------------------------
-- The public face of an account in the forum. Handles are unique by
-- constraint, so two concurrent sign-ups can never claim the same one.

CREATE TABLE app.profiles (
    id          uuid PRIMARY KEY REFERENCES app.accounts(id) ON DELETE CASCADE,
    handle      text NOT NULL UNIQUE CHECK (handle ~ '^[a-z0-9_]{2,30}$'),
    avatar_url  text NOT NULL DEFAULT '' CHECK (length(avatar_url) <= 2048),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now()
);

-- ---- posts ----------------------------------------------------------------
-- A reply is a post with a parent; "Add to thread" is a chain of replies by
-- the same author. Deleting a post deletes its replies with it.

CREATE TABLE app.posts (
    id               uuid PRIMARY KEY,
    author_id        uuid NOT NULL REFERENCES app.profiles(id) ON DELETE CASCADE,
    parent_id        uuid REFERENCES app.posts(id) ON DELETE CASCADE,
    category         text NOT NULL CHECK (category IN ('single-family', 'multifamily', 'short-term', 'fixers', 'land')),
    city_label       text NOT NULL DEFAULT '' CHECK (length(city_label) <= 40),
    sentiment        text NOT NULL DEFAULT '' CHECK (sentiment IN ('', 'up', 'down')),
    body             text NOT NULL CHECK (length(body) <= 2000),
    embed            jsonb CHECK (embed IS NULL OR (jsonb_typeof(embed) = 'object' AND pg_column_size(embed) <= 8192)),
    created_at       timestamptz NOT NULL DEFAULT now(),
    updated_at       timestamptz NOT NULL DEFAULT now(),
    CHECK (parent_id IS NULL OR parent_id <> id)
);

CREATE INDEX posts_author_id_idx ON app.posts (author_id);
CREATE INDEX posts_parent_id_created_at_idx ON app.posts (parent_id, created_at);
CREATE INDEX posts_feed_idx ON app.posts (created_at DESC, id DESC) WHERE parent_id IS NULL;

-- ---- reactions ------------------------------------------------------------
-- One reaction per account per post; changing it is an UPDATE of kind.

CREATE TABLE app.reactions (
    id          uuid PRIMARY KEY,
    post_id     uuid NOT NULL REFERENCES app.posts(id) ON DELETE CASCADE,
    account_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    kind        text NOT NULL CHECK (kind IN ('like', 'bull', 'bear')),
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (post_id, account_id)
);

CREATE INDEX reactions_account_id_idx ON app.reactions (account_id);

-- ---- reposts and shares ---------------------------------------------------

CREATE TABLE app.reposts (
    id          uuid PRIMARY KEY,
    post_id     uuid NOT NULL REFERENCES app.posts(id) ON DELETE CASCADE,
    account_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (post_id, account_id)
);

CREATE INDEX reposts_account_id_idx ON app.reposts (account_id);

-- A share is counted once per account, so the count can't be inflated by
-- tapping Share repeatedly.
CREATE TABLE app.shares (
    id          uuid PRIMARY KEY,
    post_id     uuid NOT NULL REFERENCES app.posts(id) ON DELETE CASCADE,
    account_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (post_id, account_id)
);

CREATE INDEX shares_account_id_idx ON app.shares (account_id);

-- ---- polls ----------------------------------------------------------------

CREATE TABLE app.polls (
    id          uuid PRIMARY KEY,
    post_id     uuid NOT NULL UNIQUE REFERENCES app.posts(id) ON DELETE CASCADE,
    author_id   uuid NOT NULL REFERENCES app.profiles(id) ON DELETE CASCADE,
    ends_at     timestamptz NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX polls_author_id_idx ON app.polls (author_id);

CREATE TABLE app.poll_options (
    id         uuid PRIMARY KEY,
    poll_id    uuid NOT NULL REFERENCES app.polls(id) ON DELETE CASCADE,
    author_id  uuid NOT NULL REFERENCES app.profiles(id) ON DELETE CASCADE,
    position   smallint NOT NULL CHECK (position BETWEEN 0 AND 3),
    label      text NOT NULL CHECK (length(label) BETWEEN 1 AND 80),
    UNIQUE (poll_id, position)
);

CREATE INDEX poll_options_author_id_idx ON app.poll_options (author_id);

-- (poll_id, id) is unique so a vote's option can be pinned to its own poll
-- by a composite foreign key - a vote can never point at another poll's
-- option.
CREATE UNIQUE INDEX poll_options_poll_id_id_idx ON app.poll_options (poll_id, id);

CREATE TABLE app.poll_votes (
    id          uuid PRIMARY KEY,
    poll_id     uuid NOT NULL REFERENCES app.polls(id) ON DELETE CASCADE,
    option_id   uuid NOT NULL,
    account_id  uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    created_at  timestamptz NOT NULL DEFAULT now(),
    UNIQUE (poll_id, account_id),
    FOREIGN KEY (poll_id, option_id) REFERENCES app.poll_options (poll_id, id) ON DELETE CASCADE
);

CREATE INDEX poll_votes_option_id_idx ON app.poll_votes (option_id);
CREATE INDEX poll_votes_account_id_idx ON app.poll_votes (account_id);

-- ============================================================
-- Row level security
-- ============================================================

ALTER TABLE app.profiles ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.profiles FORCE ROW LEVEL SECURITY;
ALTER TABLE app.posts ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.posts FORCE ROW LEVEL SECURITY;
ALTER TABLE app.reactions ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.reactions FORCE ROW LEVEL SECURITY;
ALTER TABLE app.reposts ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.reposts FORCE ROW LEVEL SECURITY;
ALTER TABLE app.shares ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.shares FORCE ROW LEVEL SECURITY;
ALTER TABLE app.polls ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.polls FORCE ROW LEVEL SECURITY;
ALTER TABLE app.poll_options ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.poll_options FORCE ROW LEVEL SECURITY;
ALTER TABLE app.poll_votes ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.poll_votes FORCE ROW LEVEL SECURITY;

-- ---- profiles -------------------------------------------------------------

CREATE POLICY profiles_select ON app.profiles
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY profiles_insert ON app.profiles
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (id = app.current_user_id());

CREATE POLICY profiles_update ON app.profiles
    FOR UPDATE TO __APP_ROLE__
    USING (id = app.current_user_id())
    WITH CHECK (id = app.current_user_id());

-- ---- posts ----------------------------------------------------------------

CREATE POLICY posts_select ON app.posts
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY posts_insert ON app.posts
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (author_id = app.current_user_id());

CREATE POLICY posts_update ON app.posts
    FOR UPDATE TO __APP_ROLE__
    USING (author_id = app.current_user_id())
    WITH CHECK (author_id = app.current_user_id());

CREATE POLICY posts_delete ON app.posts
    FOR DELETE TO __APP_ROLE__
    USING (author_id = app.current_user_id());

-- ---- reactions ------------------------------------------------------------

CREATE POLICY reactions_select ON app.reactions
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY reactions_insert ON app.reactions
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY reactions_update ON app.reactions
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY reactions_delete ON app.reactions
    FOR DELETE TO __APP_ROLE__
    USING (account_id = app.current_user_id());

-- ---- reposts --------------------------------------------------------------

CREATE POLICY reposts_select ON app.reposts
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY reposts_insert ON app.reposts
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY reposts_delete ON app.reposts
    FOR DELETE TO __APP_ROLE__
    USING (account_id = app.current_user_id());

-- ---- shares ---------------------------------------------------------------

CREATE POLICY shares_select ON app.shares
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY shares_insert ON app.shares
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

-- ---- polls ----------------------------------------------------------------

CREATE POLICY polls_select ON app.polls
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY polls_insert ON app.polls
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (author_id = app.current_user_id());

CREATE POLICY poll_options_select ON app.poll_options
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY poll_options_insert ON app.poll_options
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (author_id = app.current_user_id());

CREATE POLICY poll_votes_select ON app.poll_votes
    FOR SELECT TO __APP_ROLE__
    USING (true);

CREATE POLICY poll_votes_insert ON app.poll_votes
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY poll_votes_update ON app.poll_votes
    FOR UPDATE TO __APP_ROLE__
    USING (account_id = app.current_user_id())
    WITH CHECK (account_id = app.current_user_id());

CREATE POLICY poll_votes_delete ON app.poll_votes
    FOR DELETE TO __APP_ROLE__
    USING (account_id = app.current_user_id());

-- ============================================================
-- Grants
-- ============================================================

GRANT SELECT, INSERT, UPDATE ON app.profiles TO __APP_ROLE__;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.posts TO __APP_ROLE__;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.reactions TO __APP_ROLE__;
GRANT SELECT, INSERT, DELETE ON app.reposts TO __APP_ROLE__;
GRANT SELECT, INSERT ON app.shares TO __APP_ROLE__;
GRANT SELECT, INSERT ON app.polls TO __APP_ROLE__;
GRANT SELECT, INSERT ON app.poll_options TO __APP_ROLE__;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.poll_votes TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.poll_votes;
DROP TABLE IF EXISTS app.poll_options;
DROP TABLE IF EXISTS app.polls;
DROP TABLE IF EXISTS app.shares;
DROP TABLE IF EXISTS app.reposts;
DROP TABLE IF EXISTS app.reactions;
DROP TABLE IF EXISTS app.posts;
DROP TABLE IF EXISTS app.profiles;
