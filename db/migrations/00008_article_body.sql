-- +goose Up

-- ============================================================
-- Article body
-- ============================================================
--
-- Articles had only a headline and dek, so the story page (canvas N3/N3b)
-- ended at the dek. The rewriter now writes a short body as blocks:
-- [{"heading": "..."} | {"text": "..."}]. Rows rewritten before this keep
-- '[]' and the page still ends at the dek for them. No RLS or grant
-- changes: the column rides on app.articles' existing policies.

ALTER TABLE app.articles
    ADD COLUMN body jsonb NOT NULL DEFAULT '[]'::jsonb
        CHECK (jsonb_typeof(body) = 'array' AND length(body::text) <= 20000);

-- +goose Down

ALTER TABLE app.articles DROP COLUMN IF EXISTS body;
