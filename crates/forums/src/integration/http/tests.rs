use std::sync::{Arc, Mutex, MutexGuard};

use async_trait::async_trait;
use axum::body::{Body, to_bytes};
use axum::http::{Method, Request, StatusCode, header};
use axum::response::Response;
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use rt_core::accounts::Identity;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use super::*;
use crate::domain::*;
use crate::integration::views::poll_view;

type Outcome<T> = Result<T, ForumError>;

#[derive(Clone, Copy)]
enum Failure {
    Forbidden,
    NotFound,
    InvalidPost,
    InvalidBanner,
    PollClosed,
    ProfileMissing,
    SelfFollow,
    Internal,
}

#[derive(Default)]
struct Recorded {
    post: Post,
    failure: Option<Failure>,
    created: Option<NewPost>,
    actor: Option<Uuid>,
    viewer: Option<Uuid>,
    deleted: Option<Uuid>,
    article_id: Uuid,
    episode_id: String,
    sort: String,
    limit: i64,
    offset: i64,
    more: bool,
    body: String,
    handle: String,
    role: String,
    market: String,
}

#[derive(Default)]
struct Stub(Mutex<Recorded>);

impl Stub {
    fn with(recorded: Recorded) -> Arc<Self> {
        Arc::new(Self(Mutex::new(recorded)))
    }

    fn failing(failure: Failure) -> Arc<Self> {
        Self::with(Recorded {
            failure: Some(failure),
            ..Recorded::default()
        })
    }

    fn state(&self) -> MutexGuard<'_, Recorded> {
        self.0.lock().unwrap()
    }

    fn outcome<T>(&self, value: T) -> Outcome<T> {
        match self.state().failure {
            None => Ok(value),
            Some(Failure::Forbidden) => Err(ForumError::Forbidden),
            Some(Failure::NotFound) => Err(ForumError::NotFound),
            Some(Failure::InvalidPost) => Err(ForumError::InvalidPost(Detail::default())),
            Some(Failure::InvalidBanner) => Err(ForumError::InvalidBanner),
            Some(Failure::PollClosed) => Err(ForumError::PollClosed),
            Some(Failure::ProfileMissing) => Err(ForumError::ProfileMissing),
            Some(Failure::SelfFollow) => Err(ForumError::SelfFollow),
            Some(Failure::Internal) => Err(ForumError::Internal(anyhow::anyhow!("deadline"))),
        }
    }

    fn post_outcome(&self) -> Outcome<Post> {
        let post = self.state().post.clone();
        self.outcome(post)
    }
}

#[async_trait]
impl ForumUseCases for Stub {
    async fn profile(&self, _: Uuid, _: Option<&str>) -> Outcome<Profile> {
        self.outcome(Profile {
            handle: "jason".into(),
            banner_version: 42,
            ..Profile::default()
        })
    }
    async fn public_profile(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
        _: &str,
        _: i64,
    ) -> Outcome<(PublicProfile, Vec<Post>)> {
        self.state().viewer = viewer;
        let profile = PublicProfile {
            handle: handle.into(),
            joined_at: fixed_now(),
            posts: 1,
            followers: 7,
            following: 3,
            is_following: viewer.is_some(),
            ..PublicProfile::default()
        };
        let posts = vec![self.state().post.clone()];
        self.outcome((profile, posts))
    }
    async fn save_profile(&self, _: Uuid, input: ProfileInput) -> Outcome<Profile> {
        self.outcome(Profile {
            handle: input.handle,
            ..Profile::default()
        })
    }
    async fn set_banner(&self, _: Uuid, image: Vec<u8>) -> Outcome<()> {
        self.state().body = String::from_utf8_lossy(&image).into_owned();
        self.outcome(())
    }
    async fn remove_banner(&self, _: Uuid) -> Outcome<()> {
        self.outcome(())
    }
    async fn banner(&self, _: &str) -> Outcome<Banner> {
        self.outcome(Banner {
            content_type: "image/png".into(),
            image: b"png-bytes".to_vec(),
            ..Banner::default()
        })
    }
    async fn feed(&self, viewer: Option<Uuid>, _: &str, limit: i64) -> Outcome<Vec<Post>> {
        self.state().viewer = viewer;
        self.state().limit = limit;
        let posts = vec![self.state().post.clone()];
        self.outcome(posts)
    }
    async fn followed_feed(&self, actor: Uuid, _: &str, limit: i64) -> Outcome<Vec<Post>> {
        self.state().viewer = Some(actor);
        self.state().limit = limit;
        let posts = vec![Post {
            following: true,
            ..self.state().post.clone()
        }];
        self.outcome(posts)
    }
    async fn notifications(&self, actor: Uuid, limit: i64) -> Outcome<Vec<Notification>> {
        self.state().viewer = Some(actor);
        self.state().limit = limit;
        self.outcome(vec![Notification {
            post_id: Uuid::nil(),
            actor_handle: "ben".into(),
            actor_avatar_url: String::new(),
            body: format!("Closed\n\ntoday {}", "x".repeat(200)),
            created_at: DateTime::UNIX_EPOCH,
            read: false,
        }])
    }
    async fn mark_notifications_read(&self, actor: Uuid) -> Outcome<()> {
        self.state().viewer = Some(actor);
        self.outcome(())
    }
    async fn post(&self, _: Option<Uuid>, _: Uuid) -> Outcome<Post> {
        self.post_outcome()
    }
    async fn replies(&self, _: Option<Uuid>, _: Uuid, _: i64) -> Outcome<Vec<Post>> {
        self.outcome(Vec::new())
    }
    async fn article_replies(
        &self,
        viewer: Option<Uuid>,
        article_id: Uuid,
        sort: &str,
        _: i64,
        offset: i64,
    ) -> Outcome<(Vec<Post>, bool)> {
        let result = {
            let mut state = self.state();
            state.viewer = viewer;
            state.article_id = article_id;
            state.sort = sort.into();
            state.offset = offset;
            (vec![state.post.clone()], state.more)
        };
        self.outcome(result)
    }
    async fn reply_to_article(&self, actor: Uuid, article_id: Uuid, body: &str) -> Outcome<Post> {
        {
            let mut state = self.state();
            state.actor = Some(actor);
            state.article_id = article_id;
            state.body = body.into();
        }
        self.post_outcome()
    }
    async fn episode_replies(
        &self,
        viewer: Option<Uuid>,
        episode_id: &str,
        sort: &str,
        _: i64,
        offset: i64,
    ) -> Outcome<(Vec<Post>, bool)> {
        let result = {
            let mut state = self.state();
            state.viewer = viewer;
            state.episode_id = episode_id.into();
            state.sort = sort.into();
            state.offset = offset;
            (vec![state.post.clone()], state.more)
        };
        self.outcome(result)
    }
    async fn reply_to_episode(&self, actor: Uuid, episode_id: &str, body: &str) -> Outcome<Post> {
        {
            let mut state = self.state();
            state.actor = Some(actor);
            state.episode_id = episode_id.into();
            state.body = body.into();
        }
        self.post_outcome()
    }
    async fn create_post(&self, _: Uuid, input: NewPost) -> Outcome<Post> {
        self.state().created = Some(input);
        self.post_outcome()
    }
    async fn reply(&self, _: Uuid, _: Uuid, _: &str) -> Outcome<Post> {
        self.post_outcome()
    }
    async fn edit_post(&self, actor: Uuid, _: Uuid, _: &str, _: &str) -> Outcome<Post> {
        self.state().actor = Some(actor);
        self.post_outcome()
    }
    async fn delete_post(&self, _: Uuid, post_id: Uuid) -> Outcome<()> {
        self.state().deleted = Some(post_id);
        self.outcome(())
    }
    async fn react(&self, _: Uuid, _: Uuid, _: &str) -> Outcome<()> {
        self.outcome(())
    }
    async fn unreact(&self, _: Uuid, _: Uuid) -> Outcome<()> {
        self.outcome(())
    }
    async fn repost(&self, _: Uuid, _: Uuid) -> Outcome<()> {
        self.outcome(())
    }
    async fn unrepost(&self, _: Uuid, _: Uuid) -> Outcome<()> {
        self.outcome(())
    }
    async fn share(&self, _: Uuid, _: Uuid) -> Outcome<()> {
        self.outcome(())
    }
    async fn record_view(&self, _: Option<Uuid>, _: Uuid, token: &str) -> Outcome<()> {
        self.state().body = token.into();
        self.outcome(())
    }
    async fn vote(&self, _: Uuid, _: Uuid, _: Uuid) -> Outcome<()> {
        self.outcome(())
    }
    async fn unvote(&self, _: Uuid, _: Uuid) -> Outcome<()> {
        self.outcome(())
    }
    async fn people(
        &self,
        viewer: Option<Uuid>,
        text: &str,
        role: &str,
        market: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Member>, bool)> {
        let result = {
            let mut state = self.state();
            state.viewer = viewer;
            state.body = text.into();
            state.role = role.into();
            state.market = market.into();
            state.limit = limit;
            state.offset = offset;
            (vec![sample_member()], state.more)
        };
        self.outcome(result)
    }
    async fn follow(&self, actor: Uuid, handle: &str) -> Outcome<FollowState> {
        {
            let mut state = self.state();
            state.actor = Some(actor);
            state.handle = handle.into();
        }
        self.outcome(FollowState {
            following: true,
            followers: 8,
        })
    }
    async fn unfollow(&self, actor: Uuid, handle: &str) -> Outcome<FollowState> {
        {
            let mut state = self.state();
            state.actor = Some(actor);
            state.handle = handle.into();
        }
        self.outcome(FollowState {
            following: false,
            followers: 6,
        })
    }
    async fn followers(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Member>, bool)> {
        let result = {
            let mut state = self.state();
            state.viewer = viewer;
            state.handle = handle.into();
            state.limit = limit;
            state.offset = offset;
            (vec![sample_member()], state.more)
        };
        self.outcome(result)
    }
    async fn following(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Member>, bool)> {
        self.followers(viewer, handle, limit, offset).await
    }
}

fn sample_member() -> Member {
    Member {
        handle: "dana_doors".into(),
        avatar_url: "avatar:3".into(),
        display_name: "Dana".into(),
        bio: "Duplexes in Mesa.".into(),
        followers: 12,
        following: 4,
        is_following: true,
        role: "agent".into(),
        market: "PHX".into(),
    }
}

fn fixed_now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 12, 9, 0, 0).unwrap()
}

fn id_from_slug(slug: &str) -> Option<Uuid> {
    let tail = slug.get(slug.len().checked_sub(36)?..)?;
    Uuid::parse_str(tail).ok()
}

fn app(stub: &Arc<Stub>) -> Router {
    let mut handler = HttpHandler::new(stub.clone(), id_from_slug);
    handler.now = Box::new(fixed_now);
    let handler = Arc::new(handler);
    public_routes(handler.clone())
        .merge(unmounted_public_routes(handler.clone()))
        .merge(routes(handler))
}

async fn send(
    stub: &Arc<Stub>,
    actor: Option<Uuid>,
    method: Method,
    target: &str,
    body: impl Into<Body>,
) -> Response {
    let mut request = Request::builder()
        .method(method)
        .uri(target)
        .body(body.into())
        .unwrap();
    if let Some(user_id) = actor {
        request.extensions_mut().insert(Identity {
            user_id,
            clerk_user_id: "user_123".into(),
        });
    }
    app(stub).oneshot(request).await.unwrap()
}

async fn text(response: Response) -> String {
    let bytes = to_bytes(response.into_body(), usize::MAX).await.unwrap();
    String::from_utf8(bytes.to_vec()).unwrap()
}

async fn body_json(response: Response) -> Value {
    serde_json::from_str(&text(response).await).unwrap()
}

fn visible_post() -> Post {
    Post {
        id: Uuid::new_v4(),
        author_id: Uuid::new_v4(),
        created_at: fixed_now(),
        updated_at: fixed_now(),
        ..Post::default()
    }
}

#[tokio::test]
async fn writes_require_authentication() {
    let id = Uuid::new_v4().to_string();
    let routes = [
        (Method::POST, "/api/v1/posts".to_string()),
        (Method::PATCH, format!("/api/v1/posts/{id}")),
        (Method::DELETE, format!("/api/v1/posts/{id}")),
        (Method::PUT, format!("/api/v1/posts/{id}/reaction")),
        (Method::PUT, format!("/api/v1/polls/{id}/vote")),
        (Method::DELETE, format!("/api/v1/polls/{id}/vote")),
        (Method::GET, "/api/v1/me/profile".to_string()),
        (Method::PUT, "/api/v1/me/profile".to_string()),
        (Method::PUT, "/api/v1/me/profile/banner".to_string()),
        (Method::POST, format!("/api/v1/articles/rents-{id}/replies")),
        (Method::POST, "/api/v1/episodes/abc/replies".to_string()),
    ];
    for (method, target) in routes {
        let response = send(&Arc::default(), None, method, &target, "{}").await;
        assert_eq!(response.status(), StatusCode::UNAUTHORIZED, "{target}");
        assert_eq!(
            text(response).await,
            "{\"error\":\"authentication required\"}\n"
        );
    }
}

#[tokio::test]
async fn errors_map_to_statuses() {
    let cases = [
        (
            Failure::Forbidden,
            403,
            "you can only change your own content",
        ),
        (Failure::NotFound, 404, "not found"),
        (Failure::InvalidPost, 400, "invalid post"),
        (Failure::PollClosed, 409, "this poll has ended"),
        (Failure::ProfileMissing, 409, "pick a handle before posting"),
        (Failure::Internal, 500, "something went wrong"),
    ];
    for (failure, status, message) in cases {
        let target = format!("/api/v1/posts/{}", Uuid::new_v4());
        let response = send(
            &Stub::failing(failure),
            Some(Uuid::new_v4()),
            Method::PATCH,
            &target,
            r#"{"body":"x"}"#,
        )
        .await;
        assert_eq!(response.status().as_u16(), status);
        assert_eq!(body_json(response).await, json!({ "error": message }));
    }
}

#[tokio::test]
async fn edit_runs_as_the_authenticated_account() {
    let actor = Uuid::new_v4();
    let post = Post {
        author_id: actor,
        ..visible_post()
    };
    let target = format!("/api/v1/posts/{}", post.id);
    let stub = Stub::with(Recorded {
        post,
        ..Recorded::default()
    });
    let response = send(
        &stub,
        Some(actor),
        Method::PATCH,
        &target,
        r#"{"body":"x","sentiment":"up"}"#,
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(stub.state().actor, Some(actor));
    assert_eq!(body_json(response).await["post"]["mine"], true);
}

#[tokio::test]
async fn create_post_decodes_the_composer() {
    let stub: Arc<Stub> = Arc::default();
    let body = r#"{
        "category": "single-family",
        "Body": "Would you buy this?",
        "city_label": null,
        "poll": {"options": ["Yes", "No", null], "duration_hours": 24},
        "embed": {"kind": "calculation", "calculation": {"price": "412500", "down": "25", "rate": "6.75", "rent": "2450", "tax": "", "ins": ""}},
        "thread": ["Numbers below."]
    }"#;
    let response = send(
        &stub,
        Some(Uuid::new_v4()),
        Method::POST,
        "/api/v1/posts",
        body,
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = stub.state().created.clone().unwrap();
    let poll = created.poll.unwrap();
    assert_eq!(poll.duration, TimeDelta::hours(24));
    assert_eq!(poll.options, ["Yes", "No", ""]);
    assert_eq!(created.body, "Would you buy this?");
    assert_eq!(created.embed.unwrap().calculation.unwrap().rent, "2450");
    assert_eq!(created.thread.len(), 1);
}

#[tokio::test]
async fn create_post_keeps_every_calculator_input() {
    let stub: Arc<Stub> = Arc::default();
    let body = r#"{
        "category": "fixers",
        "embed": {"kind": "calculation", "calculation": {"calculator": "flip", "price": "180000", "arv": "310000", "rent": null}}
    }"#;
    let response = send(
        &stub,
        Some(Uuid::new_v4()),
        Method::POST,
        "/api/v1/posts",
        body,
    )
    .await;
    assert_eq!(response.status(), StatusCode::CREATED);
    let created = stub.state().created.clone().unwrap();
    let encoded = serde_json::to_value(created.embed.unwrap()).unwrap();
    assert_eq!(encoded["calculation"]["calculator"], "flip");
    assert_eq!(encoded["calculation"]["arv"], "310000");
    assert_eq!(encoded["calculation"]["price"], "180000");
}

#[tokio::test]
async fn request_bodies_are_strict() {
    let invalid = "invalid JSON request";
    let many = "request body must contain one JSON object";
    let oversized = format!(r#"{{"body":"{}"}}"#, "a".repeat(70_000));
    let cases = [
        (
            r#"{"body":"x","author_id":"someone-else"}"#.to_string(),
            invalid,
        ),
        (
            r#"{"embed":{"kind":"property","extra":null}}"#.to_string(),
            invalid,
        ),
        (r#"{"embed":[]}"#.to_string(), invalid),
        (r#"{"poll":{"duration_hours":1.5}}"#.to_string(), invalid),
        (r#"{"body":1}"#.to_string(), invalid),
        ("[]".to_string(), invalid),
        (String::new(), invalid),
        (oversized, invalid),
        (r#"{"body":"x"} {}"#.to_string(), many),
        (r#"{"body":"x"}junk"#.to_string(), many),
    ];
    for (body, message) in cases {
        let response = send(
            &Arc::default(),
            Some(Uuid::new_v4()),
            Method::POST,
            "/api/v1/posts",
            body,
        )
        .await;
        assert_eq!(response.status(), StatusCode::BAD_REQUEST);
        assert_eq!(body_json(response).await, json!({ "error": message }));
    }
}

#[tokio::test]
async fn feed_is_public_and_never_marks_mine_for_visitors() {
    let stub = Stub::with(Recorded {
        post: visible_post(),
        ..Recorded::default()
    });
    let response = send(
        &stub,
        None,
        Method::GET,
        "/api/v1/posts?category=land&limit=99999999999999999999",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(stub.state().viewer, None);
    assert_eq!(stub.state().limit, i64::MAX);
    let body = body_json(response).await;
    let post = &body["posts"][0];
    assert_eq!(post["mine"], false);
    assert_eq!(post["edited"], false);
    assert_eq!(post["parent_id"], "");
    assert_eq!(post["embed"], Value::Null);
    assert_eq!(post["poll"], Value::Null);
    assert_eq!(post["created_at"], "2026-11-12T09:00:00Z");
}

#[tokio::test]
async fn delete_returns_no_content() {
    let stub: Arc<Stub> = Arc::default();
    let post_id = Uuid::new_v4();
    let response = send(
        &stub,
        Some(Uuid::new_v4()),
        Method::DELETE,
        &format!("/api/v1/posts/{post_id}"),
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(stub.state().deleted, Some(post_id));
}

#[tokio::test]
async fn bad_path_and_option_ids() {
    let response = send(
        &Arc::default(),
        Some(Uuid::new_v4()),
        Method::PUT,
        "/api/v1/posts/not-a-uuid/reaction",
        r#"{"kind":"like"}"#,
    )
    .await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);
    assert_eq!(
        body_json(response).await,
        json!({ "error": "id must be a UUID" })
    );
    let response = send(
        &Arc::default(),
        Some(Uuid::new_v4()),
        Method::PUT,
        &format!("/api/v1/polls/{}/vote", Uuid::new_v4()),
        r#"{"option_id":"x"}"#,
    )
    .await;
    assert_eq!(
        body_json(response).await,
        json!({ "error": "option_id must be a UUID" })
    );
}

#[test]
fn poll_view_marks_closed() {
    let poll = Poll {
        id: Uuid::new_v4(),
        ends_at: fixed_now() - TimeDelta::minutes(1),
        ..Poll::default()
    };
    let view = poll_view(poll, fixed_now());
    assert!(view.closed);
    assert_eq!(view.my_vote, "");
    assert_eq!(serde_json::to_value(view).unwrap()["options"], Value::Null);
}

#[tokio::test]
async fn public_profile_is_public() {
    let stub = Stub::with(Recorded {
        post: visible_post(),
        ..Recorded::default()
    });
    let target = "/api/v1/profiles/dana_doors";
    let response = send(&stub, None, Method::GET, target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    assert_eq!(body["profile"]["handle"], "dana_doors");
    assert_eq!(body["profile"]["posts"], 1);
    assert_eq!(body["profile"]["banner_url"], "");
    assert_eq!(body["profile"]["followers"], 7);
    assert_eq!(body["profile"]["following"], 3);
    assert_eq!(body["profile"]["is_following"], false);
    assert!(body["profile"].get("instagram").is_none());
    assert!(body["profile"].get("website").is_none());
    assert_eq!(body["posts"][0]["mine"], false);
    stub.state().failure = Some(Failure::NotFound);
    let response = send(&stub, None, Method::GET, target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn public_profile_tells_a_signed_in_viewer_whether_they_follow() {
    let viewer = Uuid::new_v4();
    let stub = Stub::with(Recorded {
        post: visible_post(),
        ..Recorded::default()
    });
    let target = "/api/v1/profiles/dana_doors";
    let response = send(&stub, Some(viewer), Method::GET, target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["profile"]["is_following"], true);
    assert_eq!(stub.state().viewer, Some(viewer));
}

#[tokio::test]
async fn people_search_returns_member_cards() {
    let viewer = Uuid::new_v4();
    let stub = Stub::with(Recorded {
        more: true,
        ..Recorded::default()
    });
    let response = send(
        &stub,
        Some(viewer),
        Method::GET,
        "/api/v1/people?q=dana+d&limit=5&offset=10",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
        body_json(response).await,
        json!({
            "has_more": true,
            "people": [{
                "handle": "dana_doors",
                "avatar_url": "avatar:3",
                "display_name": "Dana",
                "bio": "Duplexes in Mesa.",
                "followers": 12,
                "following": 4,
                "is_following": true,
                "role": "agent",
                "market": "PHX",
            }],
        })
    );
    {
        let state = stub.state();
        assert_eq!(state.viewer, Some(viewer));
        assert_eq!(state.body, "dana d");
        assert_eq!((state.limit, state.offset), (5, 10));
        assert_eq!((state.role.as_str(), state.market.as_str()), ("", ""));
    }

    let filtered = send(
        &stub,
        None,
        Method::GET,
        "/api/v1/people?role=agent&market=PHX",
        Body::empty(),
    )
    .await;
    assert_eq!(filtered.status(), StatusCode::OK);
    {
        let state = stub.state();
        assert_eq!(
            (state.role.as_str(), state.market.as_str()),
            ("agent", "PHX")
        );
    }

    let anonymous = send(&stub, None, Method::GET, "/api/v1/people", Body::empty()).await;
    assert_eq!(anonymous.status(), StatusCode::OK);
    assert_eq!(stub.state().viewer, None);
    assert_eq!(stub.state().body, "");

    let bad_offset = send(
        &stub,
        None,
        Method::GET,
        "/api/v1/people?offset=x",
        Body::empty(),
    )
    .await;
    assert_eq!(bad_offset.status(), StatusCode::BAD_REQUEST);
}

#[tokio::test]
async fn follower_and_following_lists_are_public() {
    let stub = Stub::with(Recorded {
        more: false,
        ..Recorded::default()
    });
    for list in ["followers", "following"] {
        let target = format!("/api/v1/profiles/dana_doors/{list}?limit=2&offset=4");
        let response = send(&stub, None, Method::GET, &target, Body::empty()).await;
        assert_eq!(response.status(), StatusCode::OK, "{list}");
        let body = body_json(response).await;
        assert_eq!(body["has_more"], false);
        assert_eq!(body["people"][0]["handle"], "dana_doors");
        let state = stub.state();
        assert_eq!(state.handle, "dana_doors");
        assert_eq!((state.limit, state.offset), (2, 4));
    }
    stub.state().failure = Some(Failure::NotFound);
    let missing = send(
        &stub,
        None,
        Method::GET,
        "/api/v1/profiles/nobody/followers",
        Body::empty(),
    )
    .await;
    assert_eq!(missing.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn following_a_member_runs_as_the_authenticated_account() {
    let actor = Uuid::new_v4();
    let stub: Arc<Stub> = Arc::default();
    let target = "/api/v1/profiles/dana_doors/follow";

    let followed = send(&stub, Some(actor), Method::PUT, target, Body::empty()).await;
    assert_eq!(followed.status(), StatusCode::OK);
    assert_eq!(
        body_json(followed).await,
        json!({ "following": true, "followers": 8 })
    );
    assert_eq!(stub.state().actor, Some(actor));
    assert_eq!(stub.state().handle, "dana_doors");

    let unfollowed = send(&stub, Some(actor), Method::DELETE, target, Body::empty()).await;
    assert_eq!(unfollowed.status(), StatusCode::OK);
    assert_eq!(
        body_json(unfollowed).await,
        json!({ "following": false, "followers": 6 })
    );

    for method in [Method::PUT, Method::DELETE] {
        let anonymous = send(&stub, None, method, target, Body::empty()).await;
        assert_eq!(anonymous.status(), StatusCode::UNAUTHORIZED);
    }
}

#[tokio::test]
async fn follow_errors_map_to_statuses() {
    let cases = [
        (Failure::SelfFollow, 400, "you can't follow yourself"),
        (Failure::NotFound, 404, "not found"),
        (Failure::ProfileMissing, 409, "pick a handle before posting"),
    ];
    for (failure, status, message) in cases {
        let response = send(
            &Stub::failing(failure),
            Some(Uuid::new_v4()),
            Method::PUT,
            "/api/v1/profiles/dana_doors/follow",
            Body::empty(),
        )
        .await;
        assert_eq!(response.status().as_u16(), status);
        assert_eq!(body_json(response).await, json!({ "error": message }));
    }
}

#[tokio::test]
async fn article_replies_read_the_slug() {
    let article = Uuid::new_v4();
    let stub = Stub::with(Recorded {
        post: Post {
            article_id: Some(article),
            ..visible_post()
        },
        more: true,
        ..Recorded::default()
    });
    let target = format!("/api/v1/articles/phoenix-rents-{article}/replies?sort=latest&offset=20");
    let response = send(&stub, None, Method::GET, &target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(stub.state().article_id, article);
    assert_eq!(stub.state().sort, "latest");
    assert_eq!(stub.state().offset, 20);
    let body = body_json(response).await;
    assert_eq!(body["has_more"], true);
    assert_eq!(body["replies"][0]["article_id"], article.to_string());

    let cases = [
        ("/api/v1/articles/phoenix-rents/replies".to_string(), 404),
        (format!("/api/v1/articles/{article}/replies?offset=x"), 400),
    ];
    for (target, status) in cases {
        let response = send(&stub, None, Method::GET, &target, Body::empty()).await;
        assert_eq!(response.status().as_u16(), status);
    }
}

#[tokio::test]
async fn replying_to_articles_and_episodes_uses_the_actor() {
    let (actor, article) = (Uuid::new_v4(), Uuid::new_v4());
    let stub = Stub::with(Recorded {
        post: Post {
            author_id: actor,
            ..visible_post()
        },
        ..Recorded::default()
    });
    for target in [
        format!("/api/v1/articles/{article}/replies"),
        "/api/v1/episodes/abc/replies".to_string(),
    ] {
        let response = send(
            &stub,
            Some(actor),
            Method::POST,
            &target,
            r#"{"body":"Great."}"#,
        )
        .await;
        assert_eq!(response.status(), StatusCode::CREATED);
        assert_eq!(body_json(response).await["post"]["mine"], true);
        assert_eq!(stub.state().actor, Some(actor));
        assert_eq!(stub.state().body, "Great.");
        stub.state().body.clear();
    }
    assert_eq!(stub.state().article_id, article);
    assert_eq!(stub.state().episode_id, "abc");

    stub.state().failure = Some(Failure::NotFound);
    for target in [
        format!("/api/v1/articles/{article}/replies"),
        "/api/v1/episodes/abc/replies".to_string(),
    ] {
        let response = send(&stub, Some(actor), Method::POST, &target, r#"{"body":"x"}"#).await;
        assert_eq!(response.status(), StatusCode::NOT_FOUND);
    }
}

#[tokio::test]
async fn episode_replies_read_escaped_ids() {
    let stub = Stub::with(Recorded {
        post: visible_post(),
        more: true,
        ..Recorded::default()
    });
    let response = send(
        &stub,
        None,
        Method::GET,
        "/api/v1/episodes/https:%2F%2Fexample.com%2Fa.mp3/replies?sort=latest&offset=20",
        Body::empty(),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(stub.state().episode_id, "https://example.com/a.mp3");
    assert_eq!(stub.state().offset, 20);
    assert_eq!(body_json(response).await["has_more"], true);
    let response = send(
        &stub,
        None,
        Method::GET,
        "/api/v1/episodes/abc/replies?offset=x",
        Body::empty(),
    )
    .await;
    assert_eq!(
        body_json(response).await,
        json!({ "error": "offset must be a number" })
    );
}

async fn view_with(stub: &Arc<Stub>, cookie: Option<&str>, proto: &str) -> Response {
    let target = format!("/api/v1/posts/{}/view", Uuid::new_v4());
    let mut request = Request::post(target).header("x-forwarded-proto", proto);
    if let Some(cookie) = cookie {
        request = request.header(header::COOKIE, cookie);
    }
    app(stub)
        .oneshot(request.body(Body::empty()).unwrap())
        .await
        .unwrap()
}

#[tokio::test]
async fn view_mints_the_viewer_cookie_once() {
    let stub: Arc<Stub> = Arc::default();
    let first = view_with(&stub, None, "https").await;
    assert_eq!(first.status(), StatusCode::OK);
    let cookie = first.headers()[header::SET_COOKIE]
        .to_str()
        .unwrap()
        .to_string();
    let token = stub.state().body.clone();
    assert_eq!(token.len(), 64);
    assert_eq!(
        cookie,
        format!("rt_viewer={token}; Path=/; Max-Age=2592000; HttpOnly; Secure; SameSite=Lax")
    );

    let sent = format!("other=1; rt_viewer={token}");
    let second = view_with(&stub, Some(&sent), "http").await;
    assert!(!second.headers().contains_key(header::SET_COOKIE));
    assert_eq!(stub.state().body, token);

    let third = view_with(&stub, Some("rt_viewer=not-a-token"), "http").await;
    let cookie = third.headers()[header::SET_COOKIE].to_str().unwrap();
    assert!(!cookie.contains("Secure"));

    stub.state().failure = Some(Failure::NotFound);
    let failed = view_with(&stub, None, "http").await;
    assert_eq!(failed.status(), StatusCode::NOT_FOUND);
    assert!(failed.headers().contains_key(header::SET_COOKIE));
}

#[tokio::test]
async fn banners_are_served_with_immutable_caching() {
    let target = "/api/v1/profiles/jason/banner";
    let response = send(&Arc::default(), None, Method::GET, target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(response.headers()[header::CONTENT_TYPE], "image/png");
    assert_eq!(
        response.headers()[header::CACHE_CONTROL],
        "public, max-age=31536000, immutable"
    );
    assert_eq!(
        response.headers()[header::X_CONTENT_TYPE_OPTIONS],
        "nosniff"
    );
    assert_eq!(text(response).await, "png-bytes");

    let missing = Stub::failing(Failure::NotFound);
    let response = send(&missing, None, Method::GET, target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::NOT_FOUND);
}

#[tokio::test]
async fn put_banner_returns_the_versioned_url_and_bounds_the_body() {
    let stub: Arc<Stub> = Arc::default();
    let target = "/api/v1/me/profile/banner";
    let actor = Some(Uuid::new_v4());
    let response = send(&stub, actor, Method::PUT, target, "raw-image").await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(stub.state().body, "raw-image");
    assert_eq!(
        body_json(response).await["profile"]["banner_url"],
        "/api/v1/profiles/jason/banner?v=42"
    );

    let huge = vec![0; MAX_BANNER_BYTES + 2];
    let response = send(&stub, actor, Method::PUT, target, huge).await;
    assert_eq!(response.status(), StatusCode::BAD_REQUEST);

    let invalid = Stub::failing(Failure::InvalidBanner);
    let response = send(&invalid, actor, Method::PUT, target, "x").await;
    assert_eq!(
        body_json(response).await,
        json!({ "error": "banner must be a JPG, PNG or WebP image under 1 MB" })
    );
}

#[tokio::test]
async fn the_followed_feed_needs_an_account_and_marks_its_posts() {
    let actor = Uuid::new_v4();
    let stub = Stub::with(Recorded {
        post: visible_post(),
        ..Recorded::default()
    });
    let target = "/api/v1/posts?following=true";
    let response = send(&stub, None, Method::GET, target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::UNAUTHORIZED);
    let response = send(&stub, Some(actor), Method::GET, target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(body_json(response).await["posts"][0]["following"], true);
    assert_eq!(stub.state().viewer, Some(actor));
}

#[tokio::test]
async fn notifications_preview_the_post_and_can_be_marked_read() {
    let actor = Uuid::new_v4();
    let stub = Stub::with(Recorded::default());
    let target = "/api/v1/me/notifications";
    let response = send(&stub, Some(actor), Method::GET, target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::OK);
    let body = body_json(response).await;
    let notification = &body["notifications"][0];
    assert_eq!(notification["actor_handle"], "ben");
    assert_eq!(notification["read"], false);
    assert_eq!(notification["href"], format!("/forums/{}", Uuid::nil()));
    let text = notification["text"].as_str().unwrap();
    assert!(text.starts_with("posted: Closed today x"), "{text}");
    assert!(text.chars().count() < 140, "{text}");
    let target = "/api/v1/me/notifications/read";
    let response = send(&stub, Some(actor), Method::POST, target, Body::empty()).await;
    assert_eq!(response.status(), StatusCode::NO_CONTENT);
    assert_eq!(stub.state().viewer, Some(actor));
}
