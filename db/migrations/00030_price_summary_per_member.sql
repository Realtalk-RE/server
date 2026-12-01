-- +goose Up

-- +goose StatementBegin
CREATE OR REPLACE FUNCTION app.price_summary(zip text, min_reports integer)
RETURNS TABLE (service text, median integer, low integer, high integer, reports integer, latest date)
LANGUAGE sql STABLE SECURITY DEFINER
SET search_path = pg_catalog, app
AS $$
    WITH latest_per_member AS (
        SELECT DISTINCT ON (r.service, r.author_id)
               r.service, r.amount, r.paid_on
        FROM app.price_reports r
        WHERE r.zip_code = zip
          AND r.paid_on >= current_date - interval '2 years'
        ORDER BY r.service, r.author_id, r.created_at DESC, r.id DESC
    )
    SELECT l.service,
           percentile_disc(0.5) WITHIN GROUP (ORDER BY l.amount)::integer,
           percentile_disc(0.1) WITHIN GROUP (ORDER BY l.amount)::integer,
           percentile_disc(0.9) WITHIN GROUP (ORDER BY l.amount)::integer,
           count(*)::integer,
           max(l.paid_on)
    FROM latest_per_member l
    GROUP BY l.service
    HAVING count(*) >= greatest(min_reports, 3)
    ORDER BY l.service
$$;
-- +goose StatementEnd

-- +goose Down

-- +goose StatementBegin
CREATE OR REPLACE FUNCTION app.price_summary(zip text, min_reports integer)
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
