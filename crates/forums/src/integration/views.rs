use chrono::{DateTime, TimeDelta, Utc};
use rt_core::web::serialize_time;
use serde::{Serialize, Serializer};
use uuid::Uuid;

use crate::domain::{
    Embed, FollowState, Member, Notification, Poll, Post, Profile, PublicProfile, SitemapThread,
};

#[derive(Serialize)]
pub(crate) struct ProfileView {
    handle: String,
    avatar_url: String,
    display_name: String,
    bio: String,
    location: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    instagram: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    linkedin: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    x: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    youtube: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    website: String,
    banner_url: String,
}

fn banner_url(handle: &str, version: i64) -> String {
    if version == 0 {
        return String::new();
    }
    format!("/api/v1/profiles/{handle}/banner?v={version}")
}

impl From<Profile> for ProfileView {
    fn from(profile: Profile) -> Self {
        Self {
            banner_url: banner_url(&profile.handle, profile.banner_version),
            handle: profile.handle,
            avatar_url: profile.avatar_url,
            display_name: profile.display_name,
            bio: profile.bio,
            location: profile.location,
            instagram: profile.instagram,
            linkedin: profile.linkedin,
            x: profile.x,
            youtube: profile.youtube,
            website: profile.website,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct PublicProfileView {
    handle: String,
    avatar_url: String,
    display_name: String,
    bio: String,
    location: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    instagram: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    linkedin: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    x: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    youtube: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    website: String,
    #[serde(serialize_with = "serialize_time")]
    joined_at: DateTime<Utc>,
    posts: i64,
    banner_url: String,
    followers: i64,
    following: i64,
    is_following: bool,
}

impl From<PublicProfile> for PublicProfileView {
    fn from(profile: PublicProfile) -> Self {
        Self {
            banner_url: banner_url(&profile.handle, profile.banner_version),
            handle: profile.handle,
            avatar_url: profile.avatar_url,
            display_name: profile.display_name,
            bio: profile.bio,
            location: profile.location,
            instagram: profile.instagram,
            linkedin: profile.linkedin,
            x: profile.x,
            youtube: profile.youtube,
            website: profile.website,
            joined_at: profile.joined_at,
            posts: profile.posts,
            followers: profile.followers,
            following: profile.following,
            is_following: profile.is_following,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct MemberView {
    handle: String,
    avatar_url: String,
    display_name: String,
    bio: String,
    followers: i64,
    following: i64,
    is_following: bool,
    role: String,
    market: String,
}

impl From<Member> for MemberView {
    fn from(member: Member) -> Self {
        Self {
            handle: member.handle,
            avatar_url: member.avatar_url,
            display_name: member.display_name,
            bio: member.bio,
            followers: member.followers,
            following: member.following,
            is_following: member.is_following,
            role: member.role,
            market: member.market,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct PeopleBody {
    pub(crate) has_more: bool,
    pub(crate) people: Vec<MemberView>,
}

impl PeopleBody {
    pub(crate) fn new((members, has_more): (Vec<Member>, bool)) -> Self {
        Self {
            has_more,
            people: members.into_iter().map(MemberView::from).collect(),
        }
    }
}

#[derive(Serialize)]
pub(crate) struct FollowBody {
    following: bool,
    followers: i64,
}

impl From<FollowState> for FollowBody {
    fn from(state: FollowState) -> Self {
        Self {
            following: state.following,
            followers: state.followers,
        }
    }
}

#[derive(Serialize)]
struct ReactionsView {
    like: i64,
    bull: i64,
    bear: i64,
}

#[derive(Serialize)]
struct PollOptionView {
    id: String,
    label: String,
    votes: i64,
}

#[derive(Serialize)]
pub(crate) struct PollView {
    id: String,
    #[serde(serialize_with = "serialize_time")]
    ends_at: DateTime<Utc>,
    pub(crate) closed: bool,
    #[serde(serialize_with = "empty_as_null")]
    options: Vec<PollOptionView>,
    pub(crate) my_vote: String,
}

fn empty_as_null<S: Serializer>(
    options: &[PollOptionView],
    serializer: S,
) -> Result<S::Ok, S::Error> {
    (!options.is_empty())
        .then_some(options)
        .serialize(serializer)
}

#[derive(Serialize)]
pub(crate) struct PostView {
    id: String,
    parent_id: String,
    article_id: String,
    episode_id: String,
    handle: String,
    avatar_url: String,
    category: String,
    city_label: String,
    sentiment: String,
    body: String,
    embed: Option<Embed>,
    #[serde(serialize_with = "serialize_time")]
    created_at: DateTime<Utc>,
    edited: bool,
    reactions: ReactionsView,
    replies: i64,
    reposts: i64,
    shares: i64,
    views: i64,
    my_reaction: String,
    reposted: bool,
    following: bool,
    mine: bool,
    poll: Option<PollView>,
}

fn id_text(id: Option<Uuid>) -> String {
    id.filter(|id| !id.is_nil())
        .map(|id| id.to_string())
        .unwrap_or_default()
}

pub(crate) fn post_view(post: Post, viewer: Option<Uuid>, now: DateTime<Utc>) -> PostView {
    PostView {
        id: post.id.to_string(),
        parent_id: id_text(post.parent_id),
        article_id: id_text(post.article_id),
        episode_id: post.episode_id,
        handle: post.handle,
        avatar_url: post.avatar_url,
        category: post.category,
        city_label: post.city_label,
        sentiment: post.sentiment,
        body: post.body,
        embed: post.embed,
        created_at: post.created_at,
        edited: post.updated_at - post.created_at > TimeDelta::seconds(1),
        reactions: ReactionsView {
            like: post.reactions.like,
            bull: post.reactions.bull,
            bear: post.reactions.bear,
        },
        replies: post.replies,
        reposts: post.reposts,
        shares: post.shares,
        views: post.views,
        my_reaction: post.my_reaction,
        reposted: post.reposted,
        following: post.following,
        mine: viewer == Some(post.author_id),
        poll: post.poll.map(|poll| poll_view(poll, now)),
    }
}

pub(crate) fn poll_view(poll: Poll, now: DateTime<Utc>) -> PollView {
    PollView {
        id: poll.id.to_string(),
        ends_at: poll.ends_at,
        closed: now >= poll.ends_at,
        options: poll
            .options
            .into_iter()
            .map(|option| PollOptionView {
                id: option.id.to_string(),
                label: option.label,
                votes: option.votes,
            })
            .collect(),
        my_vote: id_text(poll.my_vote),
    }
}

const NOTIFICATION_PREVIEW_CHARS: usize = 120;
const FOLLOWED_POST: &str = "followed_post";

#[derive(Serialize)]
pub(crate) struct NotificationView {
    id: String,
    kind: &'static str,
    actor_handle: String,
    actor_avatar_url: String,
    text: String,
    href: String,
    read: bool,
    #[serde(serialize_with = "serialize_time")]
    created_at: DateTime<Utc>,
}

fn preview(body: &str) -> String {
    let line = body.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= NOTIFICATION_PREVIEW_CHARS {
        return line;
    }
    let cut: String = line.chars().take(NOTIFICATION_PREVIEW_CHARS).collect();
    format!("{}…", cut.trim_end())
}

pub(crate) fn notification_view(notification: Notification) -> NotificationView {
    NotificationView {
        id: notification.post_id.to_string(),
        kind: FOLLOWED_POST,
        actor_handle: notification.actor_handle,
        actor_avatar_url: notification.actor_avatar_url,
        text: format!("posted: {}", preview(&notification.body)),
        href: format!("/forums/{}", notification.post_id),
        read: notification.read,
        created_at: notification.created_at,
    }
}

#[derive(Serialize)]
pub(crate) struct NotificationsBody {
    pub(crate) notifications: Vec<NotificationView>,
}

#[derive(Serialize)]
pub(crate) struct PostBody {
    pub(crate) post: PostView,
}

#[derive(Serialize)]
pub(crate) struct PostsBody {
    pub(crate) posts: Vec<PostView>,
}

#[derive(Serialize)]
pub(crate) struct SitemapThreadView {
    id: String,
    #[serde(serialize_with = "serialize_time")]
    updated_at: DateTime<Utc>,
}

impl From<SitemapThread> for SitemapThreadView {
    fn from(thread: SitemapThread) -> Self {
        Self {
            id: thread.id.to_string(),
            updated_at: thread.updated_at,
        }
    }
}

#[derive(Serialize)]
pub(crate) struct SitemapBody {
    pub(crate) posts: Vec<SitemapThreadView>,
}

#[derive(Serialize)]
pub(crate) struct RepliesBody {
    pub(crate) replies: Vec<PostView>,
}

#[derive(Serialize)]
pub(crate) struct PagedRepliesBody {
    pub(crate) has_more: bool,
    pub(crate) replies: Vec<PostView>,
}

#[derive(Serialize)]
pub(crate) struct ProfileBody {
    pub(crate) profile: ProfileView,
}

#[derive(Serialize)]
pub(crate) struct PublicProfileBody {
    pub(crate) posts: Vec<PostView>,
    pub(crate) profile: PublicProfileView,
}
