use axum::Router;
use axum::extract::Query;
use axum::routing::get;

use super::*;

const FIRST_PAGE: &str = r#"{"nextPageToken":"p2","items":[
    {"contentDetails":{"videoId":"long"},"status":{"privacyStatus":"public"}},
    {"contentDetails":{"videoId":"clip"},"status":{"privacyStatus":"public"}},
    {"contentDetails":{"videoId":"hidden"},"status":{"privacyStatus":"private"}}]}"#;

const SECOND_PAGE: &str = r#"{"items":[
    {"contentDetails":{"videoId":"long"},"status":{"privacyStatus":"public"}},
    {"contentDetails":{"videoId":"live"},"status":{"privacyStatus":"public"}}]}"#;

const VIDEOS: &str = r#"{"items":[
    {"id":"long","snippet":{"title":"Mortgage Monday","description":"Rates explained.","channelTitle":"RealTalk","publishedAt":"2026-11-10T12:00:00Z","liveBroadcastContent":"none","thumbnails":{"medium":{"url":"https://i.ytimg.com/md.jpg"},"high":{"url":"https://i.ytimg.com/h.jpg"},"maxres":{"url":"https://i.ytimg.com/m.jpg"}}},"contentDetails":{"duration":"PT41M5S"}},
    {"id":"clip","snippet":{"title":"Clip","publishedAt":"2026-11-11T12:00:00Z","liveBroadcastContent":"none"},"contentDetails":{"duration":"PT1M5S"}},
    {"id":"live","snippet":{"title":"Live","publishedAt":"2026-11-12T12:00:00Z","liveBroadcastContent":"upcoming"},"contentDetails":{"duration":"P0D"}},
    {"id":"odd","snippet":{"title":"Odd","liveBroadcastContent":"premiere"},"contentDetails":{"duration":"PT9M"}}]}"#;

async fn fake_youtube() -> YouTubePlaylistReader {
    let router = Router::new()
        .route(
            "/playlistItems",
            get(|Query(query): Query<HashMap<String, String>>| async move {
                if query.contains_key("pageToken") {
                    SECOND_PAGE
                } else {
                    FIRST_PAGE
                }
            }),
        )
        .route(
            "/videos",
            get(|Query(query): Query<HashMap<String, String>>| async move {
                assert_eq!(query["id"], "long,clip,live");
                VIDEOS
            }),
        );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let base = format!("http://{}", listener.local_addr().unwrap());
    tokio::spawn(async move { axum::serve(listener, router).await });
    YouTubePlaylistReader::with_base_url("key", &base)
}

#[tokio::test]
async fn lists_each_public_video_once() {
    let ids = fake_youtube()
        .await
        .playlist_video_ids("PL1")
        .await
        .unwrap();
    assert_eq!(ids, ["long", "clip", "live"]);
}

#[tokio::test]
async fn reads_video_details_and_drops_unknown_states() {
    let ids = ["long", "clip", "live"].map(String::from);
    let videos = fake_youtube().await.videos(&ids).await.unwrap();
    assert_eq!(videos.len(), 3);
    let got = &videos[0];
    assert_eq!(got.id, "long");
    assert_eq!(got.channel_title, "RealTalk");
    assert_eq!(got.duration, Duration::from_secs(41 * 60 + 5));
    assert_eq!(got.state, BroadcastState::None);
    assert_eq!(got.thumbnail_url, "https://i.ytimg.com/md.jpg");
    assert_eq!(got.large_thumbnail_url, "https://i.ytimg.com/m.jpg");
    assert_eq!(videos[2].state, BroadcastState::Upcoming);
}

#[tokio::test]
async fn a_reader_without_a_key_is_disabled() {
    let reader = YouTubePlaylistReader::new("  ");
    assert!(matches!(
        reader.playlist_video_ids("PL1").await,
        Err(PodcastError::YouTubeDisabled)
    ));
    assert!(matches!(
        reader.videos(&["a".to_string()]).await,
        Err(PodcastError::YouTubeDisabled)
    ));
}
