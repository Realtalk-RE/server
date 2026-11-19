-- +goose Up

ALTER TABLE app.posts
    ADD COLUMN episode_id text;

ALTER TABLE app.posts ADD CONSTRAINT posts_episode_id_length_check
    CHECK (episode_id IS NULL OR char_length(episode_id) BETWEEN 1 AND 200);

ALTER TABLE app.posts DROP CONSTRAINT posts_article_or_category_check;
ALTER TABLE app.posts ADD CONSTRAINT posts_one_home_check
    CHECK (
        (category <> '' AND article_id IS NULL AND episode_id IS NULL)
        OR (category = '' AND (article_id IS NOT NULL) <> (episode_id IS NOT NULL))
    );

CREATE INDEX posts_episode_id_created_at_idx ON app.posts (episode_id, created_at DESC)
    WHERE episode_id IS NOT NULL;

-- +goose Down

DELETE FROM app.posts WHERE episode_id IS NOT NULL;
DROP INDEX IF EXISTS app.posts_episode_id_created_at_idx;
ALTER TABLE app.posts DROP CONSTRAINT IF EXISTS posts_one_home_check;
ALTER TABLE app.posts ADD CONSTRAINT posts_article_or_category_check
    CHECK ((article_id IS NULL) = (category <> ''));
ALTER TABLE app.posts DROP CONSTRAINT IF EXISTS posts_episode_id_length_check;
ALTER TABLE app.posts DROP COLUMN IF EXISTS episode_id;
