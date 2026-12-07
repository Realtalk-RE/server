use axum::Router;
use axum::extract::RawQuery;
use axum::routing::get;

use super::*;

#[tokio::test]
async fn unconfigured_source_reports_nothing() {
    let uploads = YouTubeVideoSource::new(Config::default())
        .recent_uploads()
        .await
        .unwrap();
    assert_eq!(uploads, ChannelUploads::default());
}

#[test]
fn config_trims_values() {
    let config = Config::from_lookup(|name| format!(" {name} "));
    assert_eq!(config.api_key, "YOUTUBE_API_KEY");
    assert_eq!(config.channel_id, "YOUTUBE_CHANNEL_ID");
}

#[test]
fn channel_ids_are_told_from_handles() {
    for (value, want) in [
        ("UCIjA0OsOnhxNI520ENsW8Yw", true),
        ("davidgreene24", false),
        ("@davidgreene24", false),
        ("UCshort", false),
    ] {
        assert_eq!(is_channel_id(value), want, "{value}");
    }
}

#[test]
fn parses_iso_durations() {
    for (value, seconds) in [
        ("PT12M48S", 768),
        ("PT1H2M5S", 3725),
        ("PT45S", 45),
        ("P1DT2H", 26 * 3600),
        ("P0D", 0),
        ("", 0),
        ("12:48", 0),
    ] {
        assert_eq!(
            parse_iso_duration(value),
            Duration::from_secs(seconds),
            "{value}"
        );
    }
}

#[test]
fn playlist_ids_swap_the_channel_prefix() {
    let channel = "UCIjA0OsOnhxNI520ENsW8Yw";
    assert_eq!(long_form_playlist_id(channel), "UULFIjA0OsOnhxNI520ENsW8Yw");
    assert_eq!(uploads_playlist_id(channel), "UUIjA0OsOnhxNI520ENsW8Yw");
}

const FEED: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom" xmlns:yt="http://www.youtube.com/xml/schemas/2015">
<entry><yt:videoId>s1</yt:videoId><link rel="alternate" href="https://www.youtube.com/shorts/s1"/></entry>
<entry><yt:videoId>l1</yt:videoId><link rel="alternate" href="https://www.youtube.com/watch?v=l1"/></entry>
</feed>"#;

#[test]
fn merging_feeds_marks_shorts_and_drops_duplicates() {
    let long_form = ["l1", "l2"]
        .map(|id| FeedEntry {
            video_id: id.to_string(),
            short: false,
        })
        .into();
    let merged = merge_feed_entries(&[parse_feed(FEED.as_bytes()).unwrap(), long_form]);
    let summary: Vec<(&str, bool)> = merged
        .iter()
        .map(|video| (video.id.as_str(), video.short))
        .collect();
    assert_eq!(summary, [("s1", true), ("l1", false), ("l2", false)]);
}

#[test]
fn broken_feeds_are_errors() {
    for body in ["", "<feed>", "<feed>&nbsp;</feed>", "<feed></other>"] {
        assert!(parse_feed(body.as_bytes()).is_err(), "{body}");
    }
}

async fn serve(router: Router) -> String {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    format!("http://{address}")
}

#[tokio::test]
async fn reads_a_channel_by_handle_from_youtube() {
    let router = Router::new()
        .route(
            "/youtube/v3/channels",
            get(|RawQuery(query): RawQuery| async move {
                assert!(query.unwrap().contains("forHandle=%40someone"));
                r#"{"items":[{"id":"UCIjA0OsOnhxNI520ENsW8Yw"}]}"#
            }),
        )
        .route("/feeds/videos.xml", get(|| async { FEED }))
        .route(
            "/youtube/v3/videos",
            get(|| async {
                r#"{"items":[{"id":"s1","snippet":{"title":"On air","channelTitle":"RealTalk","publishedAt":"2026-11-12T12:00:00Z","liveBroadcastContent":"live","thumbnails":{"medium":{"url":"http://insecure"},"high":{"url":"https://i.ytimg.com/h.jpg"}}},"liveStreamingDetails":{"actualStartTime":"2026-11-12T12:00:00Z","concurrentViewers":"184"},"contentDetails":{"duration":"P0D"}}]}"#
            }),
        );
    let base = serve(router).await;
    let config = Config {
        api_key: "key".to_string(),
        channel_id: "@someone".to_string(),
    };
    let source = YouTubeVideoSource::with_base_urls(config, &base, &base);

    let uploads = source.recent_uploads().await.unwrap();
    assert_eq!(uploads.playlist_id, "UUIjA0OsOnhxNI520ENsW8Yw");
    assert_eq!(uploads.videos.len(), 2);

    let videos = source.videos(&["s1".to_string()]).await.unwrap();
    assert_eq!(videos[0].state, BroadcastState::Live);
    assert_eq!(videos[0].viewers, 184);
    assert_eq!(videos[0].thumbnail_url, "https://i.ytimg.com/h.jpg");
    assert!(videos[0].started_at.is_some() && videos[0].ended_at.is_none());
}
