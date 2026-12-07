use std::collections::HashSet;
use std::sync::Mutex as StdMutex;
use std::time::Duration;

use chrono::{TimeDelta, TimeZone};

use super::*;
use crate::domain::{BroadcastState, YouTubeVideo};

#[derive(Default)]
struct StubReader {
    episodes: HashMap<String, Vec<Episode>>,
    failing: StdMutex<bool>,
    calls: StdMutex<usize>,
}

#[async_trait]
impl FeedReader for StubReader {
    async fn episodes(&self, show: &Show) -> Result<Vec<Episode>, PodcastError> {
        *self.calls.lock().unwrap() += 1;
        if *self.failing.lock().unwrap() {
            return Err(PodcastError::UnexpectedStatus(503));
        }
        Ok(self.episodes.get(&show.id).cloned().unwrap_or_default())
    }
}

#[derive(Clone, Copy, Default)]
enum Failure {
    #[default]
    None,
    Quota,
    Disabled,
}

#[derive(Default)]
struct StubSource {
    playlists: StdMutex<HashMap<String, Vec<String>>>,
    videos: StdMutex<HashMap<String, YouTubeVideo>>,
    failure: Failure,
    list_calls: StdMutex<usize>,
    requested: StdMutex<Vec<String>>,
}

#[async_trait]
impl PlaylistSource for StubSource {
    async fn playlist_video_ids(&self, playlist_id: &str) -> Result<Vec<String>, PodcastError> {
        *self.list_calls.lock().unwrap() += 1;
        match self.failure {
            Failure::Quota => Err(PodcastError::UnexpectedStatus(403)),
            Failure::Disabled => Err(PodcastError::YouTubeDisabled),
            Failure::None => Ok(self
                .playlists
                .lock()
                .unwrap()
                .get(playlist_id)
                .cloned()
                .unwrap_or_default()),
        }
    }

    async fn videos(&self, ids: &[String]) -> Result<Vec<YouTubeVideo>, PodcastError> {
        self.requested.lock().unwrap().extend_from_slice(ids);
        let videos = self.videos.lock().unwrap();
        Ok(ids
            .iter()
            .filter_map(|id| videos.get(id).cloned())
            .collect())
    }
}

#[derive(Default)]
struct Stored {
    videos: HashMap<String, YouTubeVideo>,
    playlists: HashMap<String, Vec<String>>,
    synced_at: HashMap<String, DateTime<Utc>>,
}

#[derive(Default)]
struct MemoryStore(StdMutex<Stored>);

#[async_trait]
impl PlaylistStore for MemoryStore {
    async fn playlist_synced_at(
        &self,
        playlist_id: &str,
    ) -> Result<Option<DateTime<Utc>>, PodcastError> {
        Ok(self.0.lock().unwrap().synced_at.get(playlist_id).copied())
    }

    async fn settled_video_ids(&self, ids: &[String]) -> Result<HashSet<String>, PodcastError> {
        let stored = self.0.lock().unwrap();
        Ok(ids
            .iter()
            .filter(|id| {
                stored
                    .videos
                    .get(*id)
                    .is_some_and(|video| video.state == BroadcastState::None)
            })
            .cloned()
            .collect())
    }

    async fn save_videos(
        &self,
        videos: &[YouTubeVideo],
        _: DateTime<Utc>,
    ) -> Result<(), PodcastError> {
        let mut stored = self.0.lock().unwrap();
        for video in videos {
            stored.videos.insert(video.id.clone(), video.clone());
        }
        Ok(())
    }

    async fn replace_playlist(
        &self,
        playlist_id: &str,
        video_ids: &[String],
        synced_at: DateTime<Utc>,
    ) -> Result<(), PodcastError> {
        let mut stored = self.0.lock().unwrap();
        let kept = video_ids
            .iter()
            .filter(|id| stored.videos.contains_key(*id))
            .cloned()
            .collect();
        stored.playlists.insert(playlist_id.to_string(), kept);
        stored.synced_at.insert(playlist_id.to_string(), synced_at);
        Ok(())
    }

    async fn playlist_videos(
        &self,
        playlist_id: &str,
        _: usize,
    ) -> Result<Vec<YouTubeVideo>, PodcastError> {
        let stored = self.0.lock().unwrap();
        Ok(stored
            .playlists
            .get(playlist_id)
            .into_iter()
            .flatten()
            .filter_map(|id| stored.videos.get(id).cloned())
            .collect())
    }
}

type SharedClock = Arc<StdMutex<DateTime<Utc>>>;

fn start() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 10, 12, 0, 0).unwrap()
}

fn after_ttl() -> DateTime<Utc> {
    start() + FEED_TTL + TimeDelta::minutes(1)
}

fn service(
    shows: Vec<Show>,
    rss: Arc<StubReader>,
    youtube: Arc<StubSource>,
    store: Arc<MemoryStore>,
    now: DateTime<Utc>,
) -> (Service, SharedClock) {
    let clock = Arc::new(StdMutex::new(now));
    let read = clock.clone();
    let service =
        Service::new(shows, rss, youtube, store).with_clock(move || *read.lock().unwrap());
    (service, clock)
}

fn rss_show(id: &str) -> Show {
    Show {
        id: id.to_string(),
        name: id.to_uppercase(),
        feed_url: format!("https://{id}.example.com/feed"),
        ..Show::default()
    }
}

fn episode(id: &str, days: i64) -> Episode {
    Episode {
        id: id.to_string(),
        published_at: Some(start() + TimeDelta::days(days)),
        ..Episode::default()
    }
}

#[tokio::test]
async fn caches_and_picks_newest() {
    let reader = Arc::new(StubReader {
        episodes: HashMap::from([
            ("a".to_string(), vec![episode("a1", 0), episode("a2", 5)]),
            ("b".to_string(), vec![episode("b1", 3)]),
        ]),
        ..StubReader::default()
    });
    let silent = Show {
        id: "c".to_string(),
        name: "C".to_string(),
        ..Show::default()
    };
    let (service, clock) = service(
        vec![rss_show("a"), rss_show("b"), silent],
        reader.clone(),
        Arc::default(),
        Arc::default(),
        start(),
    );

    assert_eq!(service.latest().await.unwrap().id, "a2");
    let (_, episodes) = service.episodes("a", 10).await.unwrap();
    assert_eq!(episodes[0].id, "a2");
    assert_eq!(*reader.calls.lock().unwrap(), 2);
    assert!(service.episodes("nope", 1).await.is_none());
    *clock.lock().unwrap() = after_ttl();
    service.latest().await;
    assert_eq!(*reader.calls.lock().unwrap(), 4);
}

#[tokio::test]
async fn keeps_last_good_copy_and_backs_off_on_failure() {
    let reader = Arc::new(StubReader {
        episodes: HashMap::from([("a".to_string(), vec![episode("a1", 0)])]),
        ..StubReader::default()
    });
    let (service, clock) = service(
        vec![rss_show("a")],
        reader.clone(),
        Arc::default(),
        Arc::default(),
        start(),
    );
    service.latest().await;

    *reader.failing.lock().unwrap() = true;
    *clock.lock().unwrap() = after_ttl();
    assert_eq!(service.latest().await.unwrap().id, "a1");
    assert_eq!(service.latest().await.unwrap().id, "a1");
    assert_eq!(*reader.calls.lock().unwrap(), 2);
    *clock.lock().unwrap() = after_ttl() + RETRY_AFTER;
    service.latest().await;
    assert_eq!(*reader.calls.lock().unwrap(), 3);
}

fn video(id: &str, hours: i64, minutes: u64, state: BroadcastState) -> YouTubeVideo {
    YouTubeVideo {
        id: id.to_string(),
        title: id.to_string(),
        published_at: Some(start() + TimeDelta::hours(hours)),
        duration: Duration::from_secs(minutes * 60),
        state,
        ..YouTubeVideo::default()
    }
}

fn fixture(failure: Failure) -> Arc<StubSource> {
    let long = YouTubeVideo {
        title: " Mortgage Monday ".to_string(),
        description: "Rates explained.\n\nLinks".to_string(),
        large_thumbnail_url: "https://i.ytimg.com/m.jpg".to_string(),
        ..video("long", 0, 41, BroadcastState::None)
    };
    let videos = [
        long,
        video("clip", 1, 1, BroadcastState::None),
        video("soon", 2, 0, BroadcastState::Upcoming),
    ];
    Arc::new(StubSource {
        playlists: StdMutex::new(HashMap::from([(
            "PL1".to_string(),
            videos.iter().map(|video| video.id.clone()).collect(),
        )])),
        videos: StdMutex::new(
            videos
                .into_iter()
                .map(|video| (video.id.clone(), video))
                .collect(),
        ),
        failure,
        ..StubSource::default()
    })
}

fn playlist_service(
    youtube: Arc<StubSource>,
    store: Arc<MemoryStore>,
    now: DateTime<Utc>,
) -> (Service, SharedClock) {
    let show = Show {
        id: "mm".to_string(),
        name: "Mortgage Monday".to_string(),
        playlist_id: "PL1".to_string(),
        ..Show::default()
    };
    service(vec![show], Arc::default(), youtube, store, now)
}

#[tokio::test]
async fn playlist_sync_looks_up_only_videos_not_yet_stored() {
    let source = fixture(Failure::None);
    let (service, clock) = playlist_service(source.clone(), Arc::default(), start());

    let (_, episodes) = service.episodes("mm", 10).await.unwrap();
    assert_eq!(episodes.len(), 1);
    let got = &episodes[0];
    assert_eq!(got.id, "long");
    assert_eq!(got.show_id, "mm");
    assert_eq!(got.title, "Mortgage Monday");
    assert_eq!(got.summary, "Rates explained.");
    assert_eq!(got.link, "https://www.youtube.com/watch?v=long");
    assert_eq!(got.thumbnail, "https://i.ytimg.com/m.jpg");
    assert_eq!(source.requested.lock().unwrap().join(","), "long,clip,soon");

    source.requested.lock().unwrap().clear();
    source
        .playlists
        .lock()
        .unwrap()
        .get_mut("PL1")
        .unwrap()
        .insert(0, "new".to_string());
    source
        .videos
        .lock()
        .unwrap()
        .insert("new".to_string(), video("new", 3, 30, BroadcastState::None));
    *clock.lock().unwrap() = after_ttl();

    let (_, episodes) = service.episodes("mm", 10).await.unwrap();
    assert_eq!(source.requested.lock().unwrap().join(","), "new,soon");
    assert_eq!(episodes.len(), 2);
    assert_eq!(episodes[0].id, "new");
}

async fn seeded_store() -> Arc<MemoryStore> {
    let store = Arc::new(MemoryStore::default());
    let (first, _) = playlist_service(fixture(Failure::None), store.clone(), start());
    first.latest().await;
    store
}

#[tokio::test]
async fn playlist_show_answers_from_the_database_after_a_restart() {
    let store = seeded_store().await;
    let source = fixture(Failure::None);
    let (restarted, _) = playlist_service(source.clone(), store, start() + TimeDelta::minutes(10));
    assert_eq!(restarted.latest().await.unwrap().id, "long");
    assert_eq!(*source.list_calls.lock().unwrap(), 0);
    assert!(source.requested.lock().unwrap().is_empty());
}

#[tokio::test]
async fn playlist_show_keeps_stored_episodes_when_youtube_fails_or_is_disabled() {
    for failure in [Failure::Quota, Failure::Disabled] {
        let store = seeded_store().await;
        let (service, _) = playlist_service(fixture(failure), store, after_ttl());
        assert_eq!(service.latest().await.unwrap().id, "long");
    }
}
