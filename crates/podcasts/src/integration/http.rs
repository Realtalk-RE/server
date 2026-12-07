use std::sync::Arc;

use axum::Router;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderValue, StatusCode, header};
use axum::response::Response;
use axum::routing::get;
use chrono::{DateTime, SecondsFormat, Utc};
use rt_core::web;
use serde::Serialize;

use crate::application::UseCases;
use crate::domain::{Episode, Show, format_length};

const CACHE_CONTROL: &str = "public, max-age=300";

pub struct HttpHandler {
    podcasts: Arc<dyn UseCases>,
}

impl HttpHandler {
    pub fn new(podcasts: Arc<dyn UseCases>) -> Self {
        Self { podcasts }
    }
}

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/podcasts", get(list))
        .route("/api/v1/podcasts/{show}/episodes", get(episodes))
        .with_state(handler)
}

#[derive(Clone, Serialize)]
struct EpisodeView {
    id: String,
    show_id: String,
    show: String,
    title: String,
    summary: String,
    length: String,
    published_at: String,
    audio_url: String,
    link: String,
    thumbnail: String,
    tone: String,
    icon: String,
}

#[derive(Serialize)]
struct ShowView {
    id: String,
    name: String,
    note: String,
    tone: String,
    icon: String,
    latest: Option<EpisodeView>,
}

#[derive(Serialize)]
struct ListBody {
    latest: Option<EpisodeView>,
    shows: Vec<ShowView>,
}

#[derive(Serialize)]
struct EpisodesBody {
    episodes: Vec<EpisodeView>,
    show: String,
}

fn episode_view(show: &Show, episode: &Episode) -> EpisodeView {
    EpisodeView {
        id: episode.id.clone(),
        show_id: show.id.clone(),
        show: show.name.clone(),
        title: episode.title.clone(),
        summary: episode.summary.clone(),
        length: format_length(episode.duration),
        published_at: episode
            .published_at
            .map(|time| time.to_rfc3339_opts(SecondsFormat::Secs, true))
            .unwrap_or_default(),
        audio_url: episode.audio_url.clone(),
        link: episode.link.clone(),
        thumbnail: episode.thumbnail.clone(),
        tone: show.tone.clone(),
        icon: show.icon.clone(),
    }
}

async fn list(State(handler): State<Arc<HttpHandler>>) -> Response {
    let (shows, latest) = handler.podcasts.shows().await;
    let mut newest: Option<(Option<DateTime<Utc>>, EpisodeView)> = None;
    let shows = shows
        .into_iter()
        .map(|show| {
            let view = latest.get(&show.id).map(|episode| {
                let view = episode_view(&show, episode);
                if newest
                    .as_ref()
                    .is_none_or(|(at, _)| episode.published_at > *at)
                {
                    newest = Some((episode.published_at, view.clone()));
                }
                view
            });
            ShowView {
                id: show.id,
                name: show.name,
                note: show.note,
                tone: show.tone,
                icon: show.icon,
                latest: view,
            }
        })
        .collect();
    cached(&ListBody {
        latest: newest.map(|(_, view)| view),
        shows,
    })
}

async fn episodes(
    State(handler): State<Arc<HttpHandler>>,
    path: Result<Path<String>, PathRejection>,
    RawQuery(query): RawQuery,
) -> Response {
    let limit = url::form_urlencoded::parse(query.unwrap_or_default().as_bytes())
        .find(|(name, _)| name == "limit")
        .and_then(|(_, value)| value.parse::<i64>().ok())
        .unwrap_or(0);
    let found = match path {
        Ok(Path(show_id)) => handler.podcasts.episodes(&show_id, limit).await,
        Err(_) => None,
    };
    let Some((show, episodes)) = found else {
        return web::error(StatusCode::NOT_FOUND, "unknown show");
    };
    cached(&EpisodesBody {
        episodes: episodes
            .iter()
            .map(|episode| episode_view(&show, episode))
            .collect(),
        show: show.id,
    })
}

fn cached<T: Serialize>(body: &T) -> Response {
    let mut response = web::json(StatusCode::OK, body);
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static(CACHE_CONTROL),
    );
    response
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;
    use std::time::Duration;

    use async_trait::async_trait;
    use axum::body::{Body, to_bytes};
    use axum::http::Request;
    use chrono::TimeZone;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    use super::*;

    struct StubPodcasts;

    fn show(id: &str) -> Show {
        Show {
            id: id.to_string(),
            name: id.to_uppercase(),
            tone: "blue".to_string(),
            icon: "growth".to_string(),
            ..Show::default()
        }
    }

    fn episode() -> Episode {
        Episode {
            id: "a1".to_string(),
            title: "Ep".to_string(),
            published_at: Some(Utc.with_ymd_and_hms(2026, 11, 10, 0, 0, 0).unwrap()),
            duration: Duration::from_secs(2292),
            audio_url: "https://cdn/x.mp3".to_string(),
            ..Episode::default()
        }
    }

    #[async_trait]
    impl UseCases for StubPodcasts {
        async fn shows(&self) -> (Vec<Show>, HashMap<String, Episode>) {
            (
                vec![show("a"), show("c")],
                HashMap::from([("a".to_string(), episode())]),
            )
        }

        async fn episodes(&self, show_id: &str, _: i64) -> Option<(Show, Vec<Episode>)> {
            (show_id == "c").then(|| (show("c"), Vec::new()))
        }
    }

    async fn call(path: &str) -> (StatusCode, Option<String>, Value) {
        let routes = public_routes(Arc::new(HttpHandler::new(Arc::new(StubPodcasts))));
        let request = Request::get(path).body(Body::empty()).unwrap();
        let response = routes.oneshot(request).await.unwrap();
        let status = response.status();
        let cache = response
            .headers()
            .get(header::CACHE_CONTROL)
            .map(|value| value.to_str().unwrap().to_string());
        let body = to_bytes(response.into_body(), usize::MAX).await.unwrap();
        (status, cache, serde_json::from_slice(&body).unwrap())
    }

    #[tokio::test]
    async fn lists_shows_with_their_newest_episode() {
        let (status, cache, body) = call("/api/v1/podcasts").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cache.as_deref(), Some(CACHE_CONTROL));
        assert_eq!(body["shows"].as_array().unwrap().len(), 2);
        assert_eq!(body["shows"][1]["latest"], Value::Null);
        assert_eq!(body["latest"]["length"], "38:12");
        assert_eq!(body["latest"]["show"], "A");
        assert_eq!(body["latest"]["tone"], "blue");
        assert_eq!(body["latest"]["published_at"], "2026-11-10T00:00:00Z");
        assert_eq!(body["latest"], body["shows"][0]["latest"]);
    }

    #[tokio::test]
    async fn answers_episodes_or_unknown_show() {
        let (status, cache, body) = call("/api/v1/podcasts/c/episodes?limit=2").await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(cache.as_deref(), Some(CACHE_CONTROL));
        assert_eq!(body, json!({"show": "c", "episodes": []}));

        let (status, cache, body) = call("/api/v1/podcasts/nope/episodes").await;
        assert_eq!(status, StatusCode::NOT_FOUND);
        assert_eq!(cache, None);
        assert_eq!(body, json!({"error": "unknown show"}));
    }
}
