#[path = "../../core/tests/support/mod.rs"]
mod support;

use std::time::Duration;

use chrono::{TimeDelta, TimeZone, Utc};
use rt_live::{BroadcastState, ChannelVideoStore, PostgresLiveStore, Video};

fn video(id: &str, title: &str, state: BroadcastState) -> Video {
    Video {
        id: id.to_string(),
        title: title.to_string(),
        state,
        ..Video::default()
    }
}

#[tokio::test]
async fn keeps_finished_long_form_videos() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresLiveStore::new(database.pool.clone());
    let playlist = support::unique("UU");
    let now = Utc.with_ymd_and_hms(2026, 11, 16, 17, 0, 0).unwrap();
    let [upload, stream, short, clip] = ["up", "stream", "short", "clip"].map(support::unique);

    let videos = [
        Video {
            channel: "RealTalk".into(),
            published_at: Some(now - TimeDelta::hours(2)),
            duration: Duration::from_secs(12 * 60),
            thumbnail_url: "https://i.ytimg.com/u.jpg".into(),
            ..video(&upload, "Upload", BroadcastState::None)
        },
        Video {
            started_at: Some(now - TimeDelta::hours(1)),
            ended_at: Some(now),
            published_at: Some(now - TimeDelta::hours(1)),
            ..video(&stream, "Past stream", BroadcastState::Live)
        },
        Video {
            published_at: Some(now),
            duration: Duration::from_secs(40),
            short: true,
            ..video(&short, "Short", BroadcastState::None)
        },
        Video {
            published_at: Some(now),
            duration: Duration::from_secs(60),
            ..video(&clip, "Clip", BroadcastState::None)
        },
        video(&support::unique("odd"), "Odd", BroadcastState::Unknown),
    ];
    store
        .save_channel_videos(&playlist, &videos, now)
        .await
        .unwrap();

    let asked = [
        upload.clone(),
        stream.clone(),
        short.clone(),
        "missing".to_string(),
    ];
    let stored = store
        .stored_channel_video_ids(&playlist, &asked)
        .await
        .unwrap();
    assert_eq!(stored.len(), 3);
    assert!(!stored.contains("missing"));

    let found = store.channel_videos(&playlist, 10).await.unwrap();
    let ids: Vec<&str> = found.iter().map(|video| video.id.as_str()).collect();
    assert_eq!(ids, [stream.as_str(), upload.as_str()]);
    assert_eq!(found[1].channel, "RealTalk");
    assert_eq!(found[1].duration, Duration::from_secs(12 * 60));
    assert_eq!(found[1].thumbnail_url, "https://i.ytimg.com/u.jpg");
    assert_eq!(found[0].state, BroadcastState::Live);
    assert!(found[0].ended_at.is_some());
}
