-- +goose Up

CREATE TABLE app.managers (
    id          uuid PRIMARY KEY,
    added_by    uuid NOT NULL REFERENCES app.profiles(id) ON DELETE CASCADE,
    market      text NOT NULL CHECK (market IN ('PHX', 'AUS', 'DFW', 'IND', 'LAS')),
    name        text NOT NULL CHECK (length(name) BETWEEN 2 AND 120),
    area        text NOT NULL DEFAULT '' CHECK (length(area) <= 120),
    fees        text NOT NULL DEFAULT '' CHECK (length(fees) <= 120),
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE UNIQUE INDEX managers_market_name_idx ON app.managers (market, lower(name));
CREATE INDEX managers_added_by_idx ON app.managers (added_by);

CREATE TABLE app.manager_reviews (
    manager_id      uuid NOT NULL REFERENCES app.managers(id) ON DELETE CASCADE,
    author_id       uuid NOT NULL REFERENCES app.profiles(id) ON DELETE CASCADE,
    pays_on_time    smallint NOT NULL CHECK (pays_on_time BETWEEN 1 AND 5),
    no_surprise_fees smallint NOT NULL CHECK (no_surprise_fees BETWEEN 1 AND 5),
    answers_fast    smallint NOT NULL CHECK (answers_fast BETWEEN 1 AND 5),
    good_tenants    smallint NOT NULL CHECK (good_tenants BETWEEN 1 AND 5),
    doors           smallint NOT NULL CHECK (doors BETWEEN 1 AND 1000),
    months          smallint NOT NULL CHECK (months BETWEEN 1 AND 600),
    late_months     smallint NOT NULL DEFAULT 0 CHECK (late_months >= 0 AND late_months <= months),
    body            text NOT NULL DEFAULT '' CHECK (length(body) <= 600),
    created_at      timestamptz NOT NULL DEFAULT now(),
    updated_at      timestamptz NOT NULL DEFAULT now(),
    PRIMARY KEY (manager_id, author_id)
);

CREATE INDEX manager_reviews_author_id_idx ON app.manager_reviews (author_id);

ALTER TABLE app.managers ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.managers FORCE ROW LEVEL SECURITY;
ALTER TABLE app.manager_reviews ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.manager_reviews FORCE ROW LEVEL SECURITY;

CREATE POLICY managers_select ON app.managers
    FOR SELECT TO __APP_ROLE__ USING (true);
CREATE POLICY managers_insert ON app.managers
    FOR INSERT TO __APP_ROLE__ WITH CHECK (added_by = app.current_user_id());

CREATE POLICY manager_reviews_select ON app.manager_reviews
    FOR SELECT TO __APP_ROLE__ USING (true);
CREATE POLICY manager_reviews_insert ON app.manager_reviews
    FOR INSERT TO __APP_ROLE__ WITH CHECK (author_id = app.current_user_id());
CREATE POLICY manager_reviews_update ON app.manager_reviews
    FOR UPDATE TO __APP_ROLE__
    USING (author_id = app.current_user_id())
    WITH CHECK (author_id = app.current_user_id());
CREATE POLICY manager_reviews_delete ON app.manager_reviews
    FOR DELETE TO __APP_ROLE__ USING (author_id = app.current_user_id());

GRANT SELECT, INSERT ON app.managers TO __APP_ROLE__;
GRANT SELECT, INSERT, UPDATE, DELETE ON app.manager_reviews TO __APP_ROLE__;

CREATE TABLE app.price_reports (
    id          uuid PRIMARY KEY,
    author_id   uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    zip_code    text NOT NULL CHECK (zip_code ~ '^[0-9]{5}$'),
    service     text NOT NULL CHECK (service IN (
                    'tenant-screening', 'landlord-insurance', 'plumber-visit',
                    'turnover-clean', 'rekey', 'hvac-service', 'electrician-visit',
                    'lease-up-fee', 'eviction-filing')),
    amount      integer NOT NULL CHECK (amount BETWEEN 0 AND 1000000),
    paid_on     date NOT NULL,
    created_at  timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX price_reports_zip_service_idx ON app.price_reports (zip_code, service);
CREATE INDEX price_reports_author_id_idx ON app.price_reports (author_id);

ALTER TABLE app.price_reports ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.price_reports FORCE ROW LEVEL SECURITY;

CREATE POLICY price_reports_select ON app.price_reports
    FOR SELECT TO __APP_ROLE__ USING (author_id = app.current_user_id());
CREATE POLICY price_reports_insert ON app.price_reports
    FOR INSERT TO __APP_ROLE__ WITH CHECK (author_id = app.current_user_id());
CREATE POLICY price_reports_delete ON app.price_reports
    FOR DELETE TO __APP_ROLE__ USING (author_id = app.current_user_id());

GRANT SELECT, INSERT, DELETE ON app.price_reports TO __APP_ROLE__;

CREATE POLICY price_reports_summary ON app.price_reports
    FOR SELECT TO __MIGRATOR_ROLE__ USING (true);

-- +goose StatementBegin
CREATE FUNCTION app.price_summary(zip text, min_reports integer)
RETURNS TABLE (service text, median integer, low integer, high integer, reports integer, latest date)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, app
AS $$
    SELECT r.service,
           percentile_disc(0.5) WITHIN GROUP (ORDER BY r.amount)::integer,
           percentile_disc(0.1) WITHIN GROUP (ORDER BY r.amount)::integer,
           percentile_disc(0.9) WITHIN GROUP (ORDER BY r.amount)::integer,
           count(DISTINCT r.author_id)::integer,
           max(r.paid_on)
    FROM app.price_reports r
    WHERE r.zip_code = zip
      AND r.paid_on >= current_date - interval '2 years'
    GROUP BY r.service
    HAVING count(DISTINCT r.author_id) >= greatest(min_reports, 3)
    ORDER BY r.service
$$;
-- +goose StatementEnd

-- +goose StatementBegin
CREATE FUNCTION app.price_zips(min_reports integer)
RETURNS TABLE (zip_code text, services integer)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, app
AS $$
    SELECT z.zip_code, count(*)::integer
    FROM (
        SELECT r.zip_code, r.service
        FROM app.price_reports r
        WHERE r.paid_on >= current_date - interval '2 years'
        GROUP BY r.zip_code, r.service
        HAVING count(DISTINCT r.author_id) >= greatest(min_reports, 3)
    ) z
    GROUP BY z.zip_code
    ORDER BY z.zip_code
$$;
-- +goose StatementEnd

REVOKE ALL ON FUNCTION app.price_summary(text, integer) FROM PUBLIC;
REVOKE ALL ON FUNCTION app.price_zips(integer) FROM PUBLIC;
GRANT EXECUTE ON FUNCTION app.price_summary(text, integer) TO __APP_ROLE__;
GRANT EXECUTE ON FUNCTION app.price_zips(integer) TO __APP_ROLE__;

CREATE TABLE app.shared_deals (
    id           uuid PRIMARY KEY,
    token        text NOT NULL UNIQUE CHECK (token ~ '^[A-Za-z0-9_-]{22,64}$'),
    author_id    uuid NOT NULL REFERENCES app.accounts(id) ON DELETE CASCADE,
    sender_name  text NOT NULL CHECK (length(sender_name) BETWEEN 1 AND 40),
    phone        text NOT NULL DEFAULT '' CHECK (phone ~ '^(\+?[0-9]{7,15})?$'),
    image        text NOT NULL DEFAULT '' CHECK (length(image) <= 2048),
    image_alt    text NOT NULL DEFAULT '' CHECK (length(image_alt) <= 200),
    statement    text NOT NULL CHECK (length(statement) BETWEEN 1 AND 200),
    breakdown    jsonb NOT NULL DEFAULT '[]' CHECK (jsonb_typeof(breakdown) = 'array'),
    caption      text NOT NULL DEFAULT '' CHECK (length(caption) <= 400),
    created_at   timestamptz NOT NULL DEFAULT now(),
    expires_at   timestamptz NOT NULL,
    CHECK (expires_at > created_at AND expires_at <= created_at + interval '90 days')
);

CREATE INDEX shared_deals_author_id_idx ON app.shared_deals (author_id);

ALTER TABLE app.shared_deals ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.shared_deals FORCE ROW LEVEL SECURITY;

CREATE POLICY shared_deals_select ON app.shared_deals
    FOR SELECT TO __APP_ROLE__ USING (expires_at > now() OR author_id = app.current_user_id());
CREATE POLICY shared_deals_insert ON app.shared_deals
    FOR INSERT TO __APP_ROLE__ WITH CHECK (author_id = app.current_user_id());
CREATE POLICY shared_deals_delete ON app.shared_deals
    FOR DELETE TO __APP_ROLE__ USING (author_id = app.current_user_id());

GRANT SELECT, INSERT, DELETE ON app.shared_deals TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.shared_deals;
DROP FUNCTION IF EXISTS app.price_zips(integer);
DROP FUNCTION IF EXISTS app.price_summary(text, integer);
DROP TABLE IF EXISTS app.price_reports;
DROP TABLE IF EXISTS app.manager_reviews;
DROP TABLE IF EXISTS app.managers;
