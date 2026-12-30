use async_trait::async_trait;
use chrono::{DateTime, Utc};
use uuid::Uuid;

use crate::domain::{
    ArticlePostsQuery, Banner, EpisodePostsQuery, FeedQuery, FollowListQuery, FollowState,
    ForumError, Member, NewPost, Notification, PeopleQuery, PollRecord, Post, PostEdit, PostRecord,
    Profile, ProfileInput, PublicProfile, SitemapThread,
};

type Outcome<T> = Result<T, ForumError>;

#[async_trait]
pub trait ForumStore: Send + Sync {
    async fn get_profile(&self, account_id: Uuid) -> Outcome<Profile>;
    async fn get_public_profile(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
    ) -> Outcome<PublicProfile>;
    async fn set_banner(&self, actor: Uuid, banner: Banner) -> Outcome<()>;
    async fn delete_banner(&self, actor: Uuid) -> Outcome<()>;
    async fn get_banner(&self, handle: &str) -> Outcome<Banner>;
    async fn upsert_profile(&self, profile: &Profile) -> Outcome<()>;
    async fn create_profile(&self, profile: &Profile) -> Outcome<()>;
    async fn create_posts(
        &self,
        actor: Uuid,
        posts: &[PostRecord],
        poll: Option<&PollRecord>,
    ) -> Outcome<()>;
    async fn get_post(&self, viewer: Option<Uuid>, post_id: Uuid) -> Outcome<Post>;
    async fn list_feed(&self, viewer: Option<Uuid>, query: FeedQuery) -> Outcome<Vec<Post>>;
    async fn list_replies(
        &self,
        viewer: Option<Uuid>,
        parent_id: Uuid,
        limit: i64,
    ) -> Outcome<Vec<Post>>;
    async fn list_answered_threads(&self, limit: i64) -> Outcome<Vec<SitemapThread>>;
    async fn list_article_posts(
        &self,
        viewer: Option<Uuid>,
        query: ArticlePostsQuery,
    ) -> Outcome<Vec<Post>>;
    async fn list_episode_posts(
        &self,
        viewer: Option<Uuid>,
        query: EpisodePostsQuery,
    ) -> Outcome<Vec<Post>>;
    async fn update_post(
        &self,
        actor: Uuid,
        post_id: Uuid,
        edit: PostEdit,
        at: DateTime<Utc>,
    ) -> Outcome<()>;
    async fn delete_post(&self, actor: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn set_reaction(
        &self,
        actor: Uuid,
        reaction_id: Uuid,
        post_id: Uuid,
        kind: &str,
    ) -> Outcome<()>;
    async fn delete_reaction(&self, actor: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn add_repost(&self, actor: Uuid, repost_id: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn delete_repost(&self, actor: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn add_share(&self, actor: Uuid, share_id: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn add_view(&self, viewer: Option<Uuid>, post_id: Uuid, viewer_key: &str) -> Outcome<()>;
    async fn set_vote(
        &self,
        actor: Uuid,
        vote_id: Uuid,
        poll_id: Uuid,
        option_id: Uuid,
        at: DateTime<Utc>,
    ) -> Outcome<()>;
    async fn delete_vote(&self, actor: Uuid, poll_id: Uuid, at: DateTime<Utc>) -> Outcome<()>;
    async fn list_people(&self, viewer: Option<Uuid>, query: PeopleQuery) -> Outcome<Vec<Member>>;
    async fn list_notifications(&self, actor: Uuid, limit: i64) -> Outcome<Vec<Notification>>;
    async fn mark_notifications_read(&self, actor: Uuid, at: DateTime<Utc>) -> Outcome<()>;
    async fn add_follow(&self, actor: Uuid, follow_id: Uuid, handle: &str) -> Outcome<FollowState>;
    async fn delete_follow(&self, actor: Uuid, handle: &str) -> Outcome<FollowState>;
    async fn list_followers(
        &self,
        viewer: Option<Uuid>,
        query: FollowListQuery,
    ) -> Outcome<Vec<Member>>;
    async fn list_following(
        &self,
        viewer: Option<Uuid>,
        query: FollowListQuery,
    ) -> Outcome<Vec<Member>>;
}

#[async_trait]
pub trait ForumUseCases: Send + Sync {
    async fn profile(&self, actor: Uuid, clerk_user_id: Option<&str>) -> Outcome<Profile>;
    async fn public_profile(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
        tab: &str,
        limit: i64,
    ) -> Outcome<(PublicProfile, Vec<Post>)>;
    async fn save_profile(&self, actor: Uuid, input: ProfileInput) -> Outcome<Profile>;
    async fn set_banner(&self, actor: Uuid, image: Vec<u8>) -> Outcome<()>;
    async fn remove_banner(&self, actor: Uuid) -> Outcome<()>;
    async fn banner(&self, handle: &str) -> Outcome<Banner>;
    async fn feed(&self, viewer: Option<Uuid>, category: &str, limit: i64) -> Outcome<Vec<Post>>;
    async fn followed_feed(&self, actor: Uuid, category: &str, limit: i64) -> Outcome<Vec<Post>>;
    async fn notifications(&self, actor: Uuid, limit: i64) -> Outcome<Vec<Notification>>;
    async fn mark_notifications_read(&self, actor: Uuid) -> Outcome<()>;
    async fn post(&self, viewer: Option<Uuid>, post_id: Uuid) -> Outcome<Post>;
    async fn replies(
        &self,
        viewer: Option<Uuid>,
        parent_id: Uuid,
        limit: i64,
    ) -> Outcome<Vec<Post>>;
    async fn sitemap_threads(&self) -> Outcome<Vec<SitemapThread>>;
    async fn article_replies(
        &self,
        viewer: Option<Uuid>,
        article_id: Uuid,
        sort: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Post>, bool)>;
    async fn reply_to_article(&self, actor: Uuid, article_id: Uuid, body: &str) -> Outcome<Post>;
    async fn episode_replies(
        &self,
        viewer: Option<Uuid>,
        episode_id: &str,
        sort: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Post>, bool)>;
    async fn reply_to_episode(&self, actor: Uuid, episode_id: &str, body: &str) -> Outcome<Post>;
    async fn create_post(&self, actor: Uuid, input: NewPost) -> Outcome<Post>;
    async fn reply(&self, actor: Uuid, parent_id: Uuid, body: &str) -> Outcome<Post>;
    async fn edit_post(
        &self,
        actor: Uuid,
        post_id: Uuid,
        body: &str,
        sentiment: &str,
    ) -> Outcome<Post>;
    async fn delete_post(&self, actor: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn react(&self, actor: Uuid, post_id: Uuid, kind: &str) -> Outcome<()>;
    async fn unreact(&self, actor: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn repost(&self, actor: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn unrepost(&self, actor: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn share(&self, actor: Uuid, post_id: Uuid) -> Outcome<()>;
    async fn record_view(&self, viewer: Option<Uuid>, post_id: Uuid, token: &str) -> Outcome<()>;
    async fn vote(&self, actor: Uuid, poll_id: Uuid, option_id: Uuid) -> Outcome<()>;
    async fn unvote(&self, actor: Uuid, poll_id: Uuid) -> Outcome<()>;
    async fn people(
        &self,
        viewer: Option<Uuid>,
        text: &str,
        role: &str,
        market: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Member>, bool)>;
    async fn follow(&self, actor: Uuid, handle: &str) -> Outcome<FollowState>;
    async fn unfollow(&self, actor: Uuid, handle: &str) -> Outcome<FollowState>;
    async fn followers(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Member>, bool)>;
    async fn following(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Member>, bool)>;
}
