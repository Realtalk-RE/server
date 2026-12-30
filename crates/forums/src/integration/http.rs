use std::num::IntErrorKind;
use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, RawQuery, State};
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post, put};
use chrono::{DateTime, Utc};
use rt_core::accounts::Viewer;
use rt_core::web;
use uuid::Uuid;

use super::request::{
    CreatePostRequest, EditPostRequest, ProfileRequest, ReactionRequest, ReplyRequest, Request,
    VoteRequest, decode,
};
use super::views::{
    FollowBody, NotificationsBody, PagedRepliesBody, PeopleBody, PostBody, PostView, PostsBody,
    ProfileBody, PublicProfileBody, RepliesBody, SitemapBody, SitemapThreadView, notification_view,
    post_view,
};
use crate::application::ForumUseCases;
use crate::domain::{ForumError, MAX_BANNER_BYTES, Post};

const VIEWER_COOKIE_NAME: &str = "rt_viewer";
const VIEWER_TOKEN_BYTES: usize = 32;
const VIEWER_COOKIE_MAX_AGE: u32 = 30 * 24 * 60 * 60;

pub type ArticleIdFromSlug = fn(&str) -> Option<Uuid>;

pub struct HttpHandler {
    forum: Arc<dyn ForumUseCases>,
    article_id_from_slug: ArticleIdFromSlug,
    pub(super) now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
}

impl HttpHandler {
    pub fn new(forum: Arc<dyn ForumUseCases>, article_id_from_slug: ArticleIdFromSlug) -> Self {
        Self {
            forum,
            article_id_from_slug,
            now: Box::new(Utc::now),
        }
    }

    fn views(&self, posts: Vec<Post>, viewer: Option<Uuid>) -> Vec<PostView> {
        let now = (self.now)();
        posts
            .into_iter()
            .map(|post| post_view(post, viewer, now))
            .collect()
    }

    fn post_response(&self, status: StatusCode, post: Post, viewer: Option<Uuid>) -> Response {
        let post = post_view(post, viewer, (self.now)());
        web::json(status, &PostBody { post })
    }

    async fn respond_post(
        &self,
        viewer: Option<Uuid>,
        post_id: Uuid,
        interaction: Result<(), ForumError>,
    ) -> Response {
        if let Err(error) = interaction {
            return forum_error("post interaction", error);
        }
        match self.forum.post(viewer, post_id).await {
            Ok(post) => self.post_response(StatusCode::OK, post, viewer),
            Err(error) => forum_error("get post", error),
        }
    }

    fn article_id(&self, slug: &str) -> Result<Uuid, Response> {
        (self.article_id_from_slug)(slug)
            .ok_or_else(|| web::error(StatusCode::NOT_FOUND, "not found"))
    }
}

type Handler = State<Arc<HttpHandler>>;
type PathValue = Result<Path<String>, PathRejection>;
type Reply = Result<Response, Response>;

pub fn public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/posts", get(feed))
        .route("/api/v1/posts/{id}", get(get_post))
        .route("/api/v1/posts/{id}/view", post(view))
        .route("/api/v1/posts/{id}/replies", get(replies))
        .route("/api/v1/profiles/{handle}", get(get_public_profile))
        .route("/api/v1/profiles/{handle}/followers", get(followers))
        .route("/api/v1/profiles/{handle}/following", get(following))
        .route("/api/v1/people", get(people))
        .route("/api/v1/sitemap/posts", get(sitemap))
        .route("/api/v1/articles/{slug}/replies", get(article_replies))
        .with_state(handler)
}

pub fn unmounted_public_routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/profiles/{handle}/banner", get(get_banner))
        .route("/api/v1/episodes/{id}/replies", get(episode_replies))
        .with_state(handler)
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/me/profile", get(get_profile).put(put_profile))
        .route(
            "/api/v1/me/profile/banner",
            put(put_banner).delete(delete_banner),
        )
        .route(
            "/api/v1/profiles/{handle}/follow",
            put(follow).delete(unfollow),
        )
        .route("/api/v1/me/notifications", get(notifications))
        .route(
            "/api/v1/me/notifications/read",
            post(mark_notifications_read),
        )
        .route("/api/v1/posts", post(create_post))
        .route("/api/v1/posts/{id}", patch(edit_post).delete(delete_post))
        .route("/api/v1/posts/{id}/replies", post(reply))
        .route("/api/v1/articles/{slug}/replies", post(reply_to_article))
        .route("/api/v1/episodes/{id}/replies", post(reply_to_episode))
        .route("/api/v1/posts/{id}/reaction", put(react).delete(unreact))
        .route("/api/v1/posts/{id}/repost", put(repost).delete(unrepost))
        .route("/api/v1/posts/{id}/share", post(share))
        .route("/api/v1/polls/{id}/vote", put(vote).delete(unvote))
        .with_state(handler)
}

fn forum_error(action: &str, error: ForumError) -> Response {
    let status = match &error {
        ForumError::InvalidProfile(_)
        | ForumError::SelfFollow
        | ForumError::InvalidBanner
        | ForumError::InvalidPost(_)
        | ForumError::InvalidPoll(_)
        | ForumError::InvalidEmbed(_)
        | ForumError::InvalidQuery(_) => StatusCode::BAD_REQUEST,
        ForumError::Forbidden => StatusCode::FORBIDDEN,
        ForumError::NotFound => StatusCode::NOT_FOUND,
        ForumError::HandleTaken(_) | ForumError::ProfileMissing | ForumError::PollClosed => {
            StatusCode::CONFLICT
        }
        ForumError::Internal(_) => {
            tracing::error!(action = %action, error = %error, "Forum request failed");
            return web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong");
        }
    };
    web::error(status, &error.to_string())
}

fn failed(action: &'static str) -> impl Fn(ForumError) -> Response {
    move |error| forum_error(action, error)
}

fn require_actor(viewer: &Viewer) -> Result<Uuid, Response> {
    viewer
        .user_id()
        .ok_or_else(|| web::error(StatusCode::UNAUTHORIZED, "authentication required"))
}

fn path_value(path: PathValue) -> String {
    path.map(|Path(value)| value).unwrap_or_default()
}

fn path_id(path: PathValue) -> Result<Uuid, Response> {
    Uuid::parse_str(&path_value(path))
        .map_err(|_| web::error(StatusCode::BAD_REQUEST, "id must be a UUID"))
}

fn actor_and_path_id(viewer: &Viewer, path: PathValue) -> Result<(Uuid, Uuid), Response> {
    Ok((require_actor(viewer)?, path_id(path)?))
}

async fn read_request<T: Request>(body: Body) -> Result<T, Response> {
    decode(body)
        .await
        .map_err(|message| web::error(StatusCode::BAD_REQUEST, message))
}

struct Query(String);

impl Query {
    fn new(raw: RawQuery) -> Self {
        Self(raw.0.unwrap_or_default())
    }

    fn get(&self, name: &str) -> String {
        self.0
            .split('&')
            .filter(|pair| !pair.contains(';'))
            .find_map(|pair| {
                let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
                let value = query_unescape(value)?;
                (query_unescape(key)? == name).then_some(value)
            })
            .unwrap_or_default()
    }

    fn limit(&self) -> i64 {
        atoi(&self.get("limit")).unwrap_or_else(|saturated| saturated)
    }

    fn offset(&self) -> Result<i64, Response> {
        let raw = self.get("offset");
        if raw.is_empty() {
            return Ok(0);
        }
        atoi(&raw).map_err(|_| web::error(StatusCode::BAD_REQUEST, "offset must be a number"))
    }
}

fn query_unescape(value: &str) -> Option<String> {
    let bytes = value.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        match bytes[index] {
            b'%' => {
                let high = char::from(*bytes.get(index + 1)?).to_digit(16)?;
                let low = char::from(*bytes.get(index + 2)?).to_digit(16)?;
                decoded.push(u8::try_from(high * 16 + low).ok()?);
                index += 2;
            }
            b'+' => decoded.push(b' '),
            other => decoded.push(other),
        }
        index += 1;
    }
    Some(String::from_utf8_lossy(&decoded).into_owned())
}

fn atoi(raw: &str) -> Result<i64, i64> {
    raw.parse::<i64>().map_err(|error| match error.kind() {
        IntErrorKind::PosOverflow => i64::MAX,
        IntErrorKind::NegOverflow => i64::MIN,
        _ => 0,
    })
}

async fn feed(State(handler): Handler, viewer: Viewer, query: RawQuery) -> Reply {
    let viewer = viewer.user_id();
    let query = Query::new(query);
    let category = query.get("category");
    let posts = if query.get("following") == "true" {
        let actor = viewer
            .ok_or_else(|| web::error(StatusCode::UNAUTHORIZED, "authentication required"))?;
        handler
            .forum
            .followed_feed(actor, &category, query.limit())
            .await
    } else {
        handler.forum.feed(viewer, &category, query.limit()).await
    }
    .map_err(failed("list feed"))?;
    let posts = handler.views(posts, viewer);
    Ok(web::json(StatusCode::OK, &PostsBody { posts }))
}

async fn notifications(State(handler): Handler, viewer: Viewer, query: RawQuery) -> Reply {
    let actor = require_actor(&viewer)?;
    let notifications = handler
        .forum
        .notifications(actor, Query::new(query).limit())
        .await
        .map_err(failed("list notifications"))?
        .into_iter()
        .map(notification_view)
        .collect();
    Ok(web::json(
        StatusCode::OK,
        &NotificationsBody { notifications },
    ))
}

async fn mark_notifications_read(State(handler): Handler, viewer: Viewer) -> Reply {
    let actor = require_actor(&viewer)?;
    handler
        .forum
        .mark_notifications_read(actor)
        .await
        .map_err(failed("mark notifications read"))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn get_post(State(handler): Handler, viewer: Viewer, path: PathValue) -> Reply {
    let viewer = viewer.user_id();
    let post_id = path_id(path)?;
    let post = handler
        .forum
        .post(viewer, post_id)
        .await
        .map_err(failed("get post"))?;
    Ok(handler.post_response(StatusCode::OK, post, viewer))
}

async fn replies(
    State(handler): Handler,
    viewer: Viewer,
    path: PathValue,
    query: RawQuery,
) -> Reply {
    let viewer = viewer.user_id();
    let post_id = path_id(path)?;
    let posts = handler
        .forum
        .replies(viewer, post_id, Query::new(query).limit())
        .await
        .map_err(failed("list replies"))?;
    let replies = handler.views(posts, viewer);
    Ok(web::json(StatusCode::OK, &RepliesBody { replies }))
}

async fn sitemap(State(handler): Handler) -> Reply {
    let posts = handler
        .forum
        .sitemap_threads()
        .await
        .map_err(failed("list threads for the sitemap"))?
        .into_iter()
        .map(SitemapThreadView::from)
        .collect();
    Ok(web::json(StatusCode::OK, &SitemapBody { posts }))
}

async fn article_replies(
    State(handler): Handler,
    viewer: Viewer,
    path: PathValue,
    query: RawQuery,
) -> Reply {
    let viewer = viewer.user_id();
    let article_id = handler.article_id(&path_value(path))?;
    let query = Query::new(query);
    let offset = query.offset()?;
    let (posts, has_more) = handler
        .forum
        .article_replies(
            viewer,
            article_id,
            &query.get("sort"),
            query.limit(),
            offset,
        )
        .await
        .map_err(failed("list article replies"))?;
    let replies = handler.views(posts, viewer);
    Ok(web::json(
        StatusCode::OK,
        &PagedRepliesBody { has_more, replies },
    ))
}

async fn episode_replies(
    State(handler): Handler,
    viewer: Viewer,
    path: PathValue,
    query: RawQuery,
) -> Reply {
    let viewer = viewer.user_id();
    let query = Query::new(query);
    let offset = query.offset()?;
    let (posts, has_more) = handler
        .forum
        .episode_replies(
            viewer,
            &path_value(path),
            &query.get("sort"),
            query.limit(),
            offset,
        )
        .await
        .map_err(failed("list episode replies"))?;
    let replies = handler.views(posts, viewer);
    Ok(web::json(
        StatusCode::OK,
        &PagedRepliesBody { has_more, replies },
    ))
}

async fn get_public_profile(
    State(handler): Handler,
    viewer: Viewer,
    path: PathValue,
    query: RawQuery,
) -> Reply {
    let viewer = viewer.user_id();
    let query = Query::new(query);
    let (profile, posts) = handler
        .forum
        .public_profile(viewer, &path_value(path), &query.get("tab"), query.limit())
        .await
        .map_err(failed("get public profile"))?;
    let body = PublicProfileBody {
        posts: handler.views(posts, viewer),
        profile: profile.into(),
    };
    Ok(web::json(StatusCode::OK, &body))
}

async fn people(State(handler): Handler, viewer: Viewer, query: RawQuery) -> Reply {
    let query = Query::new(query);
    let offset = query.offset()?;
    let page = handler
        .forum
        .people(
            viewer.user_id(),
            &query.get("q"),
            &query.get("role"),
            &query.get("market"),
            query.limit(),
            offset,
        )
        .await
        .map_err(failed("search people"))?;
    Ok(web::json(StatusCode::OK, &PeopleBody::new(page)))
}

async fn followers(
    State(handler): Handler,
    viewer: Viewer,
    path: PathValue,
    query: RawQuery,
) -> Reply {
    let query = Query::new(query);
    let offset = query.offset()?;
    let page = handler
        .forum
        .followers(viewer.user_id(), &path_value(path), query.limit(), offset)
        .await
        .map_err(failed("list followers"))?;
    Ok(web::json(StatusCode::OK, &PeopleBody::new(page)))
}

async fn following(
    State(handler): Handler,
    viewer: Viewer,
    path: PathValue,
    query: RawQuery,
) -> Reply {
    let query = Query::new(query);
    let offset = query.offset()?;
    let page = handler
        .forum
        .following(viewer.user_id(), &path_value(path), query.limit(), offset)
        .await
        .map_err(failed("list following"))?;
    Ok(web::json(StatusCode::OK, &PeopleBody::new(page)))
}

async fn follow(State(handler): Handler, viewer: Viewer, path: PathValue) -> Reply {
    let actor = require_actor(&viewer)?;
    let state = handler
        .forum
        .follow(actor, &path_value(path))
        .await
        .map_err(failed("follow"))?;
    Ok(web::json(StatusCode::OK, &FollowBody::from(state)))
}

async fn unfollow(State(handler): Handler, viewer: Viewer, path: PathValue) -> Reply {
    let actor = require_actor(&viewer)?;
    let state = handler
        .forum
        .unfollow(actor, &path_value(path))
        .await
        .map_err(failed("unfollow"))?;
    Ok(web::json(StatusCode::OK, &FollowBody::from(state)))
}

async fn profile_response(
    handler: &HttpHandler,
    actor: Uuid,
    clerk_user_id: Option<&str>,
) -> Reply {
    let profile = handler
        .forum
        .profile(actor, clerk_user_id)
        .await
        .map_err(failed("get profile"))?;
    let body = ProfileBody {
        profile: profile.into(),
    };
    Ok(web::json(StatusCode::OK, &body))
}

async fn get_profile(State(handler): Handler, viewer: Viewer) -> Reply {
    let actor = require_actor(&viewer)?;
    profile_response(&handler, actor, viewer.clerk_user_id()).await
}

async fn put_profile(State(handler): Handler, viewer: Viewer, body: Body) -> Reply {
    let actor = require_actor(&viewer)?;
    let request: ProfileRequest = read_request(body).await?;
    let profile = handler
        .forum
        .save_profile(actor, request.into())
        .await
        .map_err(failed("save profile"))?;
    let body = ProfileBody {
        profile: profile.into(),
    };
    Ok(web::json(StatusCode::OK, &body))
}

async fn put_banner(State(handler): Handler, viewer: Viewer, body: Body) -> Reply {
    let actor = require_actor(&viewer)?;
    let image = web::read_body(body, MAX_BANNER_BYTES + 1)
        .await
        .map_err(|_| forum_error("read banner", ForumError::InvalidBanner))?;
    handler
        .forum
        .set_banner(actor, image.to_vec())
        .await
        .map_err(failed("save banner"))?;
    profile_response(&handler, actor, viewer.clerk_user_id()).await
}

async fn delete_banner(State(handler): Handler, viewer: Viewer) -> Reply {
    let actor = require_actor(&viewer)?;
    handler
        .forum
        .remove_banner(actor)
        .await
        .map_err(failed("remove banner"))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn get_banner(State(handler): Handler, path: PathValue) -> Reply {
    let banner = handler
        .forum
        .banner(&path_value(path))
        .await
        .map_err(failed("get banner"))?;
    Ok((
        [
            (header::CONTENT_TYPE, banner.content_type.as_str()),
            (header::CACHE_CONTROL, "public, max-age=31536000, immutable"),
            (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
        ],
        banner.image,
    )
        .into_response())
}

async fn create_post(State(handler): Handler, viewer: Viewer, body: Body) -> Reply {
    let actor = require_actor(&viewer)?;
    let request: CreatePostRequest = read_request(body).await?;
    let post = handler
        .forum
        .create_post(actor, request.into())
        .await
        .map_err(failed("create post"))?;
    Ok(handler.post_response(StatusCode::CREATED, post, Some(actor)))
}

async fn edit_post(State(handler): Handler, viewer: Viewer, path: PathValue, body: Body) -> Reply {
    let (actor, post_id) = actor_and_path_id(&viewer, path)?;
    let request: EditPostRequest = read_request(body).await?;
    let post = handler
        .forum
        .edit_post(actor, post_id, &request.body, &request.sentiment)
        .await
        .map_err(failed("edit post"))?;
    Ok(handler.post_response(StatusCode::OK, post, Some(actor)))
}

async fn delete_post(State(handler): Handler, viewer: Viewer, path: PathValue) -> Reply {
    let (actor, post_id) = actor_and_path_id(&viewer, path)?;
    handler
        .forum
        .delete_post(actor, post_id)
        .await
        .map_err(failed("delete post"))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn reply(State(handler): Handler, viewer: Viewer, path: PathValue, body: Body) -> Reply {
    let (actor, post_id) = actor_and_path_id(&viewer, path)?;
    let request: ReplyRequest = read_request(body).await?;
    let post = handler
        .forum
        .reply(actor, post_id, &request.body)
        .await
        .map_err(failed("reply"))?;
    Ok(handler.post_response(StatusCode::CREATED, post, Some(actor)))
}

async fn reply_to_article(
    State(handler): Handler,
    viewer: Viewer,
    path: PathValue,
    body: Body,
) -> Reply {
    let actor = require_actor(&viewer)?;
    let article_id = handler.article_id(&path_value(path))?;
    let request: ReplyRequest = read_request(body).await?;
    let post = handler
        .forum
        .reply_to_article(actor, article_id, &request.body)
        .await
        .map_err(failed("reply to article"))?;
    Ok(handler.post_response(StatusCode::CREATED, post, Some(actor)))
}

async fn reply_to_episode(
    State(handler): Handler,
    viewer: Viewer,
    path: PathValue,
    body: Body,
) -> Reply {
    let actor = require_actor(&viewer)?;
    let request: ReplyRequest = read_request(body).await?;
    let post = handler
        .forum
        .reply_to_episode(actor, &path_value(path), &request.body)
        .await
        .map_err(failed("reply to episode"))?;
    Ok(handler.post_response(StatusCode::CREATED, post, Some(actor)))
}

async fn react(State(handler): Handler, viewer: Viewer, path: PathValue, body: Body) -> Reply {
    let (actor, post_id) = actor_and_path_id(&viewer, path)?;
    let request: ReactionRequest = read_request(body).await?;
    let result = handler.forum.react(actor, post_id, &request.kind).await;
    Ok(handler.respond_post(Some(actor), post_id, result).await)
}

async fn unreact(State(handler): Handler, viewer: Viewer, path: PathValue) -> Reply {
    let (actor, post_id) = actor_and_path_id(&viewer, path)?;
    let result = handler.forum.unreact(actor, post_id).await;
    Ok(handler.respond_post(Some(actor), post_id, result).await)
}

async fn repost(State(handler): Handler, viewer: Viewer, path: PathValue) -> Reply {
    let (actor, post_id) = actor_and_path_id(&viewer, path)?;
    let result = handler.forum.repost(actor, post_id).await;
    Ok(handler.respond_post(Some(actor), post_id, result).await)
}

async fn unrepost(State(handler): Handler, viewer: Viewer, path: PathValue) -> Reply {
    let (actor, post_id) = actor_and_path_id(&viewer, path)?;
    let result = handler.forum.unrepost(actor, post_id).await;
    Ok(handler.respond_post(Some(actor), post_id, result).await)
}

async fn share(State(handler): Handler, viewer: Viewer, path: PathValue) -> Reply {
    let (actor, post_id) = actor_and_path_id(&viewer, path)?;
    let result = handler.forum.share(actor, post_id).await;
    Ok(handler.respond_post(Some(actor), post_id, result).await)
}

async fn view(
    State(handler): Handler,
    viewer: Viewer,
    path: PathValue,
    headers: HeaderMap,
) -> Reply {
    let post_id = path_id(path)?;
    let (token, minted) = viewer_token(&headers);
    let viewer = viewer.user_id();
    let result = handler.forum.record_view(viewer, post_id, &token).await;
    let mut response = handler.respond_post(viewer, post_id, result).await;
    if let Some(cookie) = minted {
        response.headers_mut().append(header::SET_COOKIE, cookie);
    }
    Ok(response)
}

fn viewer_token(headers: &HeaderMap) -> (String, Option<HeaderValue>) {
    if let Some(token) = viewer_cookie(headers).filter(|token| valid_viewer_token(token)) {
        return (token, None);
    }
    let token = hex::encode(rand::random::<[u8; VIEWER_TOKEN_BYTES]>());
    let forwarded_https = headers
        .get("x-forwarded-proto")
        .is_some_and(|proto| proto == "https");
    let secure = if forwarded_https { "; Secure" } else { "" };
    let cookie = format!(
        "{VIEWER_COOKIE_NAME}={token}; Path=/; Max-Age={VIEWER_COOKIE_MAX_AGE}; HttpOnly{secure}; SameSite=Lax"
    );
    (token, HeaderValue::from_str(&cookie).ok())
}

fn viewer_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .flat_map(|line| line.as_bytes().split(|byte| *byte == b';'))
        .find_map(|part| {
            let part = part.trim_ascii();
            let split = part.iter().position(|byte| *byte == b'=');
            let (name, value) = match split {
                Some(at) => (&part[..at], &part[at + 1..]),
                None => (part, &part[part.len()..]),
            };
            if name.trim_ascii() != VIEWER_COOKIE_NAME.as_bytes() {
                return None;
            }
            let value = value
                .strip_prefix(b"\"")
                .and_then(|inner| inner.strip_suffix(b"\""))
                .unwrap_or(value);
            let valid = value
                .iter()
                .all(|byte| (0x20..0x7f).contains(byte) && !matches!(byte, b'"' | b';' | b'\\'));
            valid.then(|| String::from_utf8_lossy(value).into_owned())
        })
}

fn valid_viewer_token(token: &str) -> bool {
    token.len() == VIEWER_TOKEN_BYTES * 2
        && token
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

async fn vote(State(handler): Handler, viewer: Viewer, path: PathValue, body: Body) -> Reply {
    let (actor, poll_id) = actor_and_path_id(&viewer, path)?;
    let request: VoteRequest = read_request(body).await?;
    let option_id = Uuid::parse_str(&request.option_id)
        .map_err(|_| web::error(StatusCode::BAD_REQUEST, "option_id must be a UUID"))?;
    handler
        .forum
        .vote(actor, poll_id, option_id)
        .await
        .map_err(failed("vote"))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

async fn unvote(State(handler): Handler, viewer: Viewer, path: PathValue) -> Reply {
    let (actor, poll_id) = actor_and_path_id(&viewer, path)?;
    handler
        .forum
        .unvote(actor, poll_id)
        .await
        .map_err(failed("unvote"))?;
    Ok(StatusCode::NO_CONTENT.into_response())
}

#[cfg(test)]
mod tests;
