use std::sync::Mutex as StdMutex;
use std::time::Duration;

use chrono::TimeZone;

use super::*;
use crate::domain::{BroadcastState, FeedVideo};

const STUB_UPLOADS_PLAYLIST: &str = "UUchannel";

#[derive(Default)]
struct StubSource {
    videos: StdMutex<Vec<Video>>,
    failing: StdMutex<bool>,
    calls: StdMutex<usize>,
    lookups: StdMutex<Vec<String>>,
}

#[async_trait]
impl VideoSource for StubSource {
    async fn recent_uploads(&self) -> Result<ChannelUploads, LiveError> {
        *self.calls.lock().unwrap() += 1;
        if *self.failing.lock().unwrap() {
            return Err(LiveError::UnexpectedStatus(500));
        }
        Ok(ChannelUploads {
            playlist_id: STUB_UPLOADS_PLAYLIST.to_string(),
            videos: self
                .videos
                .lock()
                .unwrap()
                .iter()
                .map(|video| FeedVideo {
                    id: video.id.clone(),
                    short: video.short,
                })
                .collect(),
        })
    }

    async fn videos(&self, ids: &[String]) -> Result<Vec<Video>, LiveError> {
        self.lookups.lock().unwrap().extend_from_slice(ids);
        Ok(self
            .videos
            .lock()
            .unwrap()
            .iter()
            .filter(|video| ids.contains(&video.id))
            .cloned()
            .collect())
    }
}

#[derive(Default)]
struct MemoryStore {
    videos: StdMutex<HashMap<String, HashMap<String, Video>>>,
}

#[async_trait]
impl ChannelVideoStore for MemoryStore {
    async fn stored_channel_video_ids(
        &self,
        playlist_id: &str,
        ids: &[String],
    ) -> Result<HashSet<String>, LiveError> {
        let videos = self.videos.lock().unwrap();
        Ok(ids
            .iter()
            .filter(|id| {
                videos
                    .get(playlist_id)
                    .is_some_and(|playlist| playlist.contains_key(*id))
            })
            .cloned()
            .collect())
    }

    async fn save_channel_videos(
        &self,
        playlist_id: &str,
        videos: &[Video],
        _: DateTime<Utc>,
    ) -> Result<(), LiveError> {
        let mut stored = self.videos.lock().unwrap();
        let playlist = stored.entry(playlist_id.to_string()).or_default();
        for video in videos {
            playlist.insert(video.id.clone(), video.clone());
        }
        Ok(())
    }

    async fn channel_videos(&self, playlist_id: &str, _: usize) -> Result<Vec<Video>, LiveError> {
        Ok(self
            .videos
            .lock()
            .unwrap()
            .get(playlist_id)
            .map(|playlist| playlist.values().cloned().collect())
            .unwrap_or_default())
    }
}

fn source(videos: Vec<Video>) -> Arc<StubSource> {
    Arc::new(StubSource {
        videos: StdMutex::new(videos),
        ..StubSource::default()
    })
}

fn start() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 12, 17, 0, 0).unwrap()
}

fn service_at(
    source: Arc<StubSource>,
    store: Arc<MemoryStore>,
) -> (LiveService, Arc<StdMutex<DateTime<Utc>>>) {
    let clock = Arc::new(StdMutex::new(start()));
    let read = clock.clone();
    let service = LiveService::new(source, store).with_clock(move || *read.lock().unwrap());
    (service, clock)
}

fn test_service(source: Arc<StubSource>) -> (LiveService, Arc<StdMutex<DateTime<Utc>>>) {
    service_at(source, Arc::new(MemoryStore::default()))
}

fn video(id: &str, state: BroadcastState) -> Video {
    Video {
        id: id.to_string(),
        state,
        ..Video::default()
    }
}

fn upload(id: &str, ago: TimeDelta, minutes: u64) -> Video {
    Video {
        published_at: Some(start() - ago),
        duration: Duration::from_secs(minutes * 60),
        ..video(id, BroadcastState::None)
    }
}

fn ids(items: &[VideoItem]) -> String {
    let ids: Vec<&str> = items.iter().map(|item| item.id.as_str()).collect();
    ids.join(",")
}

fn on_air() -> Video {
    Video {
        started_at: Some(start()),
        ..video("b", BroadcastState::Live)
    }
}

#[tokio::test]
async fn status_checks_youtube_at_most_once_per_ttl() {
    let source = source(vec![on_air()]);
    let (service, clock) = test_service(source.clone());
    assert!(service.status().await.live);
    service.status().await;
    assert_eq!(*source.calls.lock().unwrap(), 1);

    *clock.lock().unwrap() = start() + STATUS_TTL;
    source.videos.lock().unwrap().clear();
    assert!(!service.status().await.live);
    assert_eq!(*source.calls.lock().unwrap(), 2);
}

#[tokio::test]
async fn status_keeps_last_known_on_error() {
    let source = source(vec![on_air()]);
    let (service, clock) = test_service(source.clone());
    service.status().await;
    *clock.lock().unwrap() = start() + STATUS_TTL;
    *source.failing.lock().unwrap() = true;
    assert!(service.status().await.live);
}

#[tokio::test]
async fn videos_lists_only_finished_videos_newest_first() {
    let past_stream = Video {
        started_at: Some(start() - TimeDelta::hours(3)),
        ended_at: Some(start() - TimeDelta::hours(2)),
        published_at: Some(start() - TimeDelta::hours(3)),
        ..video("past-stream", BroadcastState::Live)
    };
    let newest = Video {
        title: "Mesa 3/2".to_string(),
        thumbnail_url: "https://i.ytimg.com/x.jpg".to_string(),
        duration: Duration::from_secs(768),
        ..upload("new", TimeDelta::hours(1), 0)
    };
    let source = source(vec![
        upload("old", TimeDelta::hours(48), 8),
        Video {
            published_at: Some(start()),
            ..on_air()
        },
        Video {
            published_at: Some(start() + TimeDelta::hours(1)),
            ..video("soon", BroadcastState::Upcoming)
        },
        past_stream,
        newest,
    ]);
    let (service, _) = test_service(source.clone());

    let items = service.videos(10).await;
    assert_eq!(ids(&items), "new,past-stream,old");
    assert_eq!(items[0].duration, "12:48");
    assert_eq!(items[0].url, "https://www.youtube.com/watch?v=new");
    assert_eq!(items[0].published_at, "2026-11-12T16:00:00Z");
    assert!(!items[0].thumbnail.is_empty());
    assert_eq!(service.videos(1).await.len(), 1);
    service.status().await;
    assert_eq!(*source.calls.lock().unwrap(), 1);
}

#[tokio::test]
async fn videos_leaves_out_shorts() {
    let short = Video {
        short: true,
        duration: Duration::from_secs(40),
        ..upload("short", TimeDelta::zero(), 0)
    };
    let (service, _) = test_service(source(vec![short, upload("long", TimeDelta::hours(1), 22)]));
    assert_eq!(ids(&service.videos(10).await), "long");
}

#[tokio::test]
async fn videos_leaves_out_clips_under_three_minutes() {
    let clip = Video {
        duration: Duration::from_secs(65),
        ..upload("clip", TimeDelta::zero(), 0)
    };
    let (service, _) = test_service(source(vec![
        clip,
        upload("edge", TimeDelta::minutes(1), 3),
        upload("unknown", TimeDelta::minutes(2), 0),
    ]));
    assert_eq!(ids(&service.videos(10).await), "edge,unknown");
}

#[tokio::test]
async fn refresh_looks_up_only_videos_not_yet_stored() {
    let soon = Video {
        published_at: Some(start() + TimeDelta::hours(1)),
        ..video("soon", BroadcastState::Upcoming)
    };
    let source = source(vec![upload("done", TimeDelta::hours(1), 20), soon]);
    let (service, clock) = test_service(source.clone());
    service.status().await;

    source.lookups.lock().unwrap().clear();
    *clock.lock().unwrap() = start() + STATUS_TTL;
    let items = service.videos(10).await;
    assert_eq!(source.lookups.lock().unwrap().join(","), "soon");
    assert_eq!(ids(&items), "done");
}

#[tokio::test]
async fn refresh_with_everything_stored_spends_no_quota() {
    let source = source(vec![upload("done", TimeDelta::zero(), 20)]);
    let store = Arc::new(MemoryStore::default());
    let (first, _) = service_at(source.clone(), store.clone());
    first.status().await;

    source.lookups.lock().unwrap().clear();
    let (restarted, _) = service_at(source.clone(), store);
    let items = restarted.videos(10).await;
    assert!(source.lookups.lock().unwrap().is_empty());
    assert_eq!(ids(&items), "done");
    assert!(!restarted.status().await.live);
}
