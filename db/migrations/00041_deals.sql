-- +goose Up

CREATE TABLE app.deals (
    id          uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    owner_id    uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    key         text NOT NULL CHECK (length(key) BETWEEN 1 AND 200),
    kind        text NOT NULL CHECK (kind IN ('property', 'result')),
    stage       text NOT NULL CHECK (stage IN ('watch', 'analyze', 'offer', 'escrow', 'vault')),
    title       text NOT NULL CHECK (length(title) BETWEEN 1 AND 300),
    sub         text NOT NULL DEFAULT '' CHECK (length(sub) <= 300),
    value       text NOT NULL DEFAULT '' CHECK (length(value) <= 100),
    numbers     jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(numbers) = 'object'),
    snapshot    jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(snapshot) = 'object'),
    checks      jsonb NOT NULL DEFAULT '{}' CHECK (jsonb_typeof(checks) = 'object'),
    notes       text NOT NULL DEFAULT '' CHECK (length(notes) <= 10000),
    created_at  timestamptz NOT NULL DEFAULT now(),
    updated_at  timestamptz NOT NULL DEFAULT now(),
    CONSTRAINT deals_owner_key_key UNIQUE (owner_id, key)
);

CREATE TABLE app.deal_subs (
    id        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    deal_id   uuid NOT NULL REFERENCES app.deals(id) ON DELETE CASCADE,
    ref       text NOT NULL CHECK (length(ref) BETWEEN 1 AND 64),
    stage     text NOT NULL CHECK (stage IN ('offer', 'escrow')),
    title     text NOT NULL CHECK (length(title) BETWEEN 1 AND 200),
    done      boolean NOT NULL DEFAULT false,
    position  integer NOT NULL CHECK (position >= 0),
    CONSTRAINT deal_subs_deal_ref_key UNIQUE (deal_id, ref)
);

CREATE TABLE app.deal_links (
    id        uuid PRIMARY KEY DEFAULT gen_random_uuid(),
    deal_id   uuid NOT NULL REFERENCES app.deals(id) ON DELETE CASCADE,
    ref       text NOT NULL CHECK (length(ref) BETWEEN 1 AND 64),
    label     text NOT NULL DEFAULT '' CHECK (length(label) <= 200),
    href      text NOT NULL CHECK (length(href) BETWEEN 1 AND 2000 AND href ~* '^(https?://|mailto:)'),
    position  integer NOT NULL CHECK (position >= 0),
    CONSTRAINT deal_links_deal_ref_key UNIQUE (deal_id, ref)
);

ALTER TABLE app.deals ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.deals FORCE ROW LEVEL SECURITY;
ALTER TABLE app.deal_subs ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.deal_subs FORCE ROW LEVEL SECURITY;
ALTER TABLE app.deal_links ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.deal_links FORCE ROW LEVEL SECURITY;

CREATE POLICY deals_select ON app.deals
    FOR SELECT TO __APP_ROLE__
    USING (owner_id = app.current_user_id());

CREATE POLICY deals_insert ON app.deals
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (owner_id = app.current_user_id());

CREATE POLICY deals_update ON app.deals
    FOR UPDATE TO __APP_ROLE__
    USING (owner_id = app.current_user_id())
    WITH CHECK (owner_id = app.current_user_id());

CREATE POLICY deals_delete ON app.deals
    FOR DELETE TO __APP_ROLE__
    USING (owner_id = app.current_user_id());

CREATE POLICY deal_subs_select ON app.deal_subs
    FOR SELECT TO __APP_ROLE__
    USING (EXISTS (SELECT 1 FROM app.deals d WHERE d.id = deal_id AND d.owner_id = app.current_user_id()));

CREATE POLICY deal_subs_insert ON app.deal_subs
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (EXISTS (SELECT 1 FROM app.deals d WHERE d.id = deal_id AND d.owner_id = app.current_user_id()));

CREATE POLICY deal_subs_delete ON app.deal_subs
    FOR DELETE TO __APP_ROLE__
    USING (EXISTS (SELECT 1 FROM app.deals d WHERE d.id = deal_id AND d.owner_id = app.current_user_id()));

CREATE POLICY deal_links_select ON app.deal_links
    FOR SELECT TO __APP_ROLE__
    USING (EXISTS (SELECT 1 FROM app.deals d WHERE d.id = deal_id AND d.owner_id = app.current_user_id()));

CREATE POLICY deal_links_insert ON app.deal_links
    FOR INSERT TO __APP_ROLE__
    WITH CHECK (EXISTS (SELECT 1 FROM app.deals d WHERE d.id = deal_id AND d.owner_id = app.current_user_id()));

CREATE POLICY deal_links_delete ON app.deal_links
    FOR DELETE TO __APP_ROLE__
    USING (EXISTS (SELECT 1 FROM app.deals d WHERE d.id = deal_id AND d.owner_id = app.current_user_id()));

GRANT SELECT, INSERT, DELETE ON app.deals TO __APP_ROLE__;
GRANT UPDATE (kind, stage, title, sub, value, numbers, snapshot, checks, notes, updated_at) ON app.deals TO __APP_ROLE__;
GRANT SELECT, INSERT, DELETE ON app.deal_subs TO __APP_ROLE__;
GRANT SELECT, INSERT, DELETE ON app.deal_links TO __APP_ROLE__;
