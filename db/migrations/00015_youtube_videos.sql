-- +goose Up

CREATE TABLE app.youtube_videos (
    video_id             text PRIMARY KEY CHECK (video_id ~ '^[A-Za-z0-9_-]{1,64}$'),
    title                text NOT NULL CHECK (length(title) <= 500),
    description          text NOT NULL DEFAULT '' CHECK (length(description) <= 10000),
    channel_title        text NOT NULL DEFAULT '' CHECK (length(channel_title) <= 500),
    published_at         timestamptz,
    duration_seconds     integer NOT NULL DEFAULT 0 CHECK (duration_seconds >= 0),
    broadcast_state      text NOT NULL CHECK (broadcast_state IN ('none', 'live', 'upcoming')),
    started_at           timestamptz,
    ended_at             timestamptz,
    is_short             boolean NOT NULL DEFAULT false,
    thumbnail_url        text NOT NULL DEFAULT ''
                             CHECK (thumbnail_url = '' OR (thumbnail_url ~ '^https://' AND length(thumbnail_url) <= 2048)),
    large_thumbnail_url  text NOT NULL DEFAULT ''
                             CHECK (large_thumbnail_url = '' OR (large_thumbnail_url ~ '^https://' AND length(large_thumbnail_url) <= 2048)),
    fetched_at           timestamptz NOT NULL DEFAULT now()
);

CREATE INDEX youtube_videos_published_at_idx ON app.youtube_videos (published_at DESC);

CREATE TABLE app.youtube_playlist_videos (
    playlist_id  text NOT NULL CHECK (playlist_id ~ '^[A-Za-z0-9_-]{2,64}$'),
    video_id     text NOT NULL REFERENCES app.youtube_videos (video_id) ON DELETE CASCADE,
    PRIMARY KEY (playlist_id, video_id)
);

CREATE INDEX youtube_playlist_videos_video_id_idx ON app.youtube_playlist_videos (video_id);

CREATE TABLE app.youtube_playlist_syncs (
    playlist_id  text PRIMARY KEY CHECK (playlist_id ~ '^[A-Za-z0-9_-]{2,64}$'),
    synced_at    timestamptz NOT NULL
);

ALTER TABLE app.youtube_videos ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.youtube_videos FORCE ROW LEVEL SECURITY;
ALTER TABLE app.youtube_playlist_videos ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.youtube_playlist_videos FORCE ROW LEVEL SECURITY;
ALTER TABLE app.youtube_playlist_syncs ENABLE ROW LEVEL SECURITY;
ALTER TABLE app.youtube_playlist_syncs FORCE ROW LEVEL SECURITY;

CREATE POLICY youtube_videos_select ON app.youtube_videos
    FOR SELECT TO __APP_ROLE__ USING (true);
CREATE POLICY youtube_videos_insert ON app.youtube_videos
    FOR INSERT TO __APP_ROLE__ WITH CHECK (true);
CREATE POLICY youtube_videos_update ON app.youtube_videos
    FOR UPDATE TO __APP_ROLE__ USING (true) WITH CHECK (true);

CREATE POLICY youtube_playlist_videos_select ON app.youtube_playlist_videos
    FOR SELECT TO __APP_ROLE__ USING (true);
CREATE POLICY youtube_playlist_videos_insert ON app.youtube_playlist_videos
    FOR INSERT TO __APP_ROLE__ WITH CHECK (true);
CREATE POLICY youtube_playlist_videos_delete ON app.youtube_playlist_videos
    FOR DELETE TO __APP_ROLE__ USING (true);

CREATE POLICY youtube_playlist_syncs_select ON app.youtube_playlist_syncs
    FOR SELECT TO __APP_ROLE__ USING (true);
CREATE POLICY youtube_playlist_syncs_insert ON app.youtube_playlist_syncs
    FOR INSERT TO __APP_ROLE__ WITH CHECK (true);
CREATE POLICY youtube_playlist_syncs_update ON app.youtube_playlist_syncs
    FOR UPDATE TO __APP_ROLE__ USING (true) WITH CHECK (true);

GRANT SELECT, INSERT, UPDATE ON app.youtube_videos TO __APP_ROLE__;
GRANT SELECT, INSERT, DELETE ON app.youtube_playlist_videos TO __APP_ROLE__;
GRANT SELECT, INSERT, UPDATE ON app.youtube_playlist_syncs TO __APP_ROLE__;

-- +goose Down

DROP TABLE IF EXISTS app.youtube_playlist_syncs;
DROP TABLE IF EXISTS app.youtube_playlist_videos;
DROP TABLE IF EXISTS app.youtube_videos;
