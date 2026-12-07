#[path = "../../core/tests/support/mod.rs"]
mod support;

use std::time::Duration;

use chrono::{TimeDelta, TimeZone, Utc};
use rt_podcasts::{BroadcastState, PlaylistStore, PostgresPodcastStore, YouTubeVideo};

fn video(id: &str, title: &str, state: BroadcastState) -> YouTubeVideo {
    YouTubeVideo {
        id: id.to_string(),
        title: title.to_string(),
        state,
        ..YouTubeVideo::default()
    }
}

fn ids(videos: &[YouTubeVideo]) -> Vec<&str> {
    videos.iter().map(|video| video.id.as_str()).collect()
}

#[tokio::test]
async fn round_trips_a_playlist() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresPodcastStore::new(database.pool.clone());
    let playlist = support::unique("PL");
    let day = Utc.with_ymd_and_hms(2026, 11, 10, 12, 0, 0).unwrap();
    let [older, newer, upcoming] = ["old", "new", "soon"].map(support::unique);

    assert_eq!(store.playlist_synced_at(&playlist).await.unwrap(), None);
    let videos = [
        YouTubeVideo {
            description: "First.".into(),
            published_at: Some(day),
            duration: Duration::from_secs(40 * 60),
            large_thumbnail_url: "https://i.ytimg.com/o.jpg".into(),
            ..video(&older, "Older", BroadcastState::None)
        },
        YouTubeVideo {
            published_at: Some(day + TimeDelta::hours(1)),
            duration: Duration::from_secs(30 * 60),
            ..video(&newer, "Newer", BroadcastState::None)
        },
        video(&upcoming, "Soon", BroadcastState::Upcoming),
    ];
    store.save_videos(&videos, day).await.unwrap();
    let everything = [
        older.clone(),
        newer.clone(),
        upcoming.clone(),
        "never-saved".to_string(),
    ];
    store
        .replace_playlist(&playlist, &everything, day)
        .await
        .unwrap();

    let settled = store.settled_video_ids(&everything).await.unwrap();
    assert!(settled.contains(&older) && settled.contains(&newer));
    assert!(!settled.contains(&upcoming));
    let found = store.playlist_videos(&playlist, 10).await.unwrap();
    assert_eq!(
        ids(&found),
        [newer.as_str(), older.as_str(), upcoming.as_str()]
    );
    assert_eq!(found[1].description, "First.");
    assert_eq!(found[1].duration, Duration::from_secs(40 * 60));
    assert_eq!(found[1].large_thumbnail_url, "https://i.ytimg.com/o.jpg");

    let later = day + TimeDelta::hours(2);
    store
        .replace_playlist(&playlist, std::slice::from_ref(&newer), later)
        .await
        .unwrap();
    let found = store.playlist_videos(&playlist, 10).await.unwrap();
    assert_eq!(ids(&found), [newer.as_str()]);
    assert_eq!(
        store.playlist_synced_at(&playlist).await.unwrap(),
        Some(later)
    );

    store.replace_playlist(&playlist, &[], later).await.unwrap();
}
