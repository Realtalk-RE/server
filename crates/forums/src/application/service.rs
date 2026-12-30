use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::accounts::{Person, PersonDirectory};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use super::{ForumStore, ForumUseCases};
use crate::domain::*;

type Outcome<T> = Result<T, ForumError>;

pub struct ForumService {
    store: Arc<dyn ForumStore>,
    people: Option<Arc<dyn PersonDirectory>>,
    pub(super) now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    pub(super) new_id: Box<dyn Fn() -> Uuid + Send + Sync>,
    pub(super) digits: Box<dyn Fn(usize) -> String + Send + Sync>,
    pub(super) pick_avatar: Box<dyn Fn(i64) -> i64 + Send + Sync>,
}

fn random_digits(count: usize) -> String {
    (0..count)
        .map(|_| char::from(rand::random_range(b'0'..=b'9')))
        .collect()
}

fn page_of<T>(mut items: Vec<T>, limit: i64) -> (Vec<T>, bool) {
    let limit = usize::try_from(limit).unwrap_or_default();
    let more = items.len() > limit;
    items.truncate(limit);
    (items, more)
}

fn valid_follow_handle(handle: &str) -> Result<String, ForumError> {
    let handle = clean_handle(handle);
    if valid_handle(&handle) {
        Ok(handle)
    } else {
        Err(ForumError::NotFound)
    }
}

impl ForumService {
    pub fn new(store: Arc<dyn ForumStore>) -> Self {
        Self {
            store,
            people: None,
            now: Box::new(Utc::now),
            new_id: Box::new(Uuid::new_v4),
            digits: Box::new(random_digits),
            pick_avatar: Box::new(|count| rand::random_range(0..count)),
        }
    }

    pub fn with_people(mut self, people: Arc<dyn PersonDirectory>) -> Self {
        self.people = Some(people);
        self
    }

    async fn lookup_person(&self, clerk_user_id: Option<&str>) -> Person {
        let (Some(people), Some(clerk_user_id)) = (&self.people, clerk_user_id) else {
            return Person::default();
        };
        match people.person(clerk_user_id).await {
            Ok(person) => person,
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "forums: look up person for handle");
                Person::default()
            }
        }
    }

    fn starting_avatar(&self, image_url: String) -> String {
        if !image_url.is_empty() && valid_image_url(&image_url) && !is_placeholder_photo(&image_url)
        {
            return image_url;
        }
        default_avatar_token((self.pick_avatar)(DEFAULT_AVATAR_COUNT))
    }

    async fn publish(&self, actor: Uuid, record: PostRecord) -> Outcome<Post> {
        let id = record.id;
        self.store.create_posts(actor, &[record], None).await?;
        self.store.get_post(Some(actor), id).await
    }

    fn new_record(&self, actor: Uuid, body: String) -> PostRecord {
        PostRecord {
            id: (self.new_id)(),
            author_id: actor,
            body,
            created_at: (self.now)(),
            ..PostRecord::default()
        }
    }
}

#[async_trait]
impl ForumUseCases for ForumService {
    async fn profile(&self, actor: Uuid, clerk_user_id: Option<&str>) -> Outcome<Profile> {
        match self.store.get_profile(actor).await {
            Err(ForumError::NotFound) => {}
            found => return found,
        }
        let person = self.lookup_person(clerk_user_id).await;
        let base = handle_from_email(person.verified_emails.first().map_or("", String::as_str));
        let avatar_url = self.starting_avatar(person.image_url);
        for attempt in 0..HANDLE_ATTEMPTS {
            let handle = if attempt > 0 || base == FALLBACK_HANDLE {
                with_suffix(&base, &(self.digits)(4))
            } else {
                base.clone()
            };
            let profile = Profile {
                account_id: actor,
                handle,
                avatar_url: avatar_url.clone(),
                ..Profile::default()
            };
            match self.store.create_profile(&profile).await {
                Err(ForumError::HandleTaken(_)) => continue,
                Err(error) => return Err(error),
                Ok(()) => return self.store.get_profile(actor).await,
            }
        }
        Err(ForumError::HandleTaken(Detail(Some(format!(
            "no free handle after {HANDLE_ATTEMPTS} tries"
        )))))
    }

    async fn public_profile(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
        tab: &str,
        limit: i64,
    ) -> Outcome<(PublicProfile, Vec<Post>)> {
        let handle = clean_handle(handle);
        if !valid_handle(&handle) {
            return Err(ForumError::NotFound);
        }
        let tab = parse_profile_tab(tab)?;
        let profile = self.store.get_public_profile(viewer, &handle).await?;
        let query = FeedQuery {
            author: handle,
            tab,
            limit: clamp_limit(limit),
            ..FeedQuery::default()
        };
        let posts = self.store.list_feed(viewer, query).await?;
        Ok((profile, posts))
    }

    async fn save_profile(&self, actor: Uuid, input: ProfileInput) -> Outcome<Profile> {
        let mut profile = validate_profile_input(actor, &input.handle, &input.avatar_url)?;
        let current = match self.store.get_profile(actor).await {
            Ok(current) => current,
            Err(ForumError::NotFound) => Profile::default(),
            Err(error) => return Err(error),
        };
        profile.display_name = kept_or_cleaned(
            input.display_name.as_deref(),
            current.display_name,
            MAX_DISPLAY_NAME_RUNES,
            "name",
        )?;
        profile.bio = kept_or_cleaned(input.bio.as_deref(), current.bio, MAX_BIO_RUNES, "bio")?;
        profile.location = kept_or_cleaned(
            input.location.as_deref(),
            current.location,
            MAX_LOCATION_RUNES,
            "location",
        )?;
        profile.instagram =
            kept_or_social_link(input.instagram.as_deref(), current.instagram, "instagram")?;
        profile.linkedin =
            kept_or_social_link(input.linkedin.as_deref(), current.linkedin, "linkedin")?;
        profile.x = kept_or_social_link(input.x.as_deref(), current.x, "x")?;
        profile.youtube =
            kept_or_social_link(input.youtube.as_deref(), current.youtube, "youtube")?;
        profile.website =
            kept_or_social_link(input.website.as_deref(), current.website, "website")?;
        self.store.upsert_profile(&profile).await?;
        Ok(profile)
    }

    async fn set_banner(&self, actor: Uuid, image: Vec<u8>) -> Outcome<()> {
        let content_type = banner_content_type(&image)
            .filter(|_| image.len() <= MAX_BANNER_BYTES)
            .ok_or(ForumError::InvalidBanner)?;
        let banner = Banner {
            content_type: content_type.to_string(),
            image,
            ..Banner::default()
        };
        self.store.set_banner(actor, banner).await
    }

    async fn remove_banner(&self, actor: Uuid) -> Outcome<()> {
        self.store.delete_banner(actor).await
    }

    async fn banner(&self, handle: &str) -> Outcome<Banner> {
        let handle = clean_handle(handle);
        if !valid_handle(&handle) {
            return Err(ForumError::NotFound);
        }
        self.store.get_banner(&handle).await
    }

    async fn feed(&self, viewer: Option<Uuid>, category: &str, limit: i64) -> Outcome<Vec<Post>> {
        let query = validate_feed_query(category, limit)?;
        self.store.list_feed(viewer, query).await
    }

    async fn post(&self, viewer: Option<Uuid>, post_id: Uuid) -> Outcome<Post> {
        self.store.get_post(viewer, post_id).await
    }

    async fn replies(
        &self,
        viewer: Option<Uuid>,
        parent_id: Uuid,
        limit: i64,
    ) -> Outcome<Vec<Post>> {
        self.store
            .list_replies(viewer, parent_id, clamp_limit(limit))
            .await
    }

    async fn sitemap_threads(&self) -> Outcome<Vec<SitemapThread>> {
        self.store.list_answered_threads(SITEMAP_LIMIT).await
    }

    async fn article_replies(
        &self,
        viewer: Option<Uuid>,
        article_id: Uuid,
        sort: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Post>, bool)> {
        let query = validate_article_posts_query(article_id, sort, limit, offset)?;
        let limit = query.limit;
        let page = ArticlePostsQuery {
            limit: limit + 1,
            ..query
        };
        let posts = self.store.list_article_posts(viewer, page).await?;
        Ok(page_of(posts, limit))
    }

    async fn reply_to_article(&self, actor: Uuid, article_id: Uuid, body: &str) -> Outcome<Post> {
        let body = validate_body(body)?;
        if article_id.is_nil() {
            return Err(ForumError::NotFound);
        }
        let record = PostRecord {
            article_id: Some(article_id),
            ..self.new_record(actor, body)
        };
        self.publish(actor, record).await
    }

    async fn episode_replies(
        &self,
        viewer: Option<Uuid>,
        episode_id: &str,
        sort: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Post>, bool)> {
        if !valid_episode_id(episode_id) {
            return Err(ForumError::NotFound);
        }
        let query = validate_article_posts_query(Uuid::nil(), sort, limit, offset)?;
        let page = EpisodePostsQuery {
            episode_id: episode_id.to_string(),
            sort: query.sort,
            limit: query.limit + 1,
            offset: query.offset,
        };
        let posts = self.store.list_episode_posts(viewer, page).await?;
        Ok(page_of(posts, query.limit))
    }

    async fn reply_to_episode(&self, actor: Uuid, episode_id: &str, body: &str) -> Outcome<Post> {
        if !valid_episode_id(episode_id) {
            return Err(ForumError::NotFound);
        }
        let body = validate_body(body)?;
        let record = PostRecord {
            episode_id: Some(episode_id.to_string()),
            ..self.new_record(actor, body)
        };
        self.publish(actor, record).await
    }

    async fn create_post(&self, actor: Uuid, input: NewPost) -> Outcome<Post> {
        let post = validate_new_post(&input)?;
        let (records, poll) = build_post_records(actor, &post, (self.now)(), &*self.new_id);
        self.store
            .create_posts(actor, &records, poll.as_ref())
            .await?;
        let first = records.first().ok_or(ForumError::NotFound)?;
        self.store.get_post(Some(actor), first.id).await
    }

    async fn reply(&self, actor: Uuid, parent_id: Uuid, body: &str) -> Outcome<Post> {
        let body = validate_body(body)?;
        let parent = self.store.get_post(Some(actor), parent_id).await?;
        let record = PostRecord {
            parent_id: Some(parent.id),
            article_id: article_of(&parent),
            episode_id: episode_of(&parent),
            category: parent.category,
            city_label: parent.city_label,
            ..self.new_record(actor, body)
        };
        self.publish(actor, record).await
    }

    async fn edit_post(
        &self,
        actor: Uuid,
        post_id: Uuid,
        body: &str,
        sentiment: &str,
    ) -> Outcome<Post> {
        let edit = validate_post_edit(body, sentiment)?;
        self.store
            .update_post(actor, post_id, edit, (self.now)())
            .await?;
        self.store.get_post(Some(actor), post_id).await
    }

    async fn delete_post(&self, actor: Uuid, post_id: Uuid) -> Outcome<()> {
        self.store.delete_post(actor, post_id).await
    }

    async fn react(&self, actor: Uuid, post_id: Uuid, kind: &str) -> Outcome<()> {
        if !valid_reaction_kind(kind) {
            return Err(ForumError::invalid_post(format!(
                "unknown reaction {}",
                quote(kind)
            )));
        }
        self.store
            .set_reaction(actor, (self.new_id)(), post_id, kind)
            .await
    }

    async fn unreact(&self, actor: Uuid, post_id: Uuid) -> Outcome<()> {
        self.store.delete_reaction(actor, post_id).await
    }

    async fn repost(&self, actor: Uuid, post_id: Uuid) -> Outcome<()> {
        self.store.add_repost(actor, (self.new_id)(), post_id).await
    }

    async fn unrepost(&self, actor: Uuid, post_id: Uuid) -> Outcome<()> {
        self.store.delete_repost(actor, post_id).await
    }

    async fn share(&self, actor: Uuid, post_id: Uuid) -> Outcome<()> {
        self.store.add_share(actor, (self.new_id)(), post_id).await
    }

    async fn record_view(&self, viewer: Option<Uuid>, post_id: Uuid, token: &str) -> Outcome<()> {
        if token.is_empty() {
            return Err(ForumError::InvalidPost(Detail::default()));
        }
        let digest = hex::encode(Sha256::digest(token.as_bytes()));
        self.store.add_view(viewer, post_id, &digest).await
    }

    async fn vote(&self, actor: Uuid, poll_id: Uuid, option_id: Uuid) -> Outcome<()> {
        if option_id.is_nil() {
            return Err(ForumError::invalid_poll("option is required"));
        }
        self.store
            .set_vote(actor, (self.new_id)(), poll_id, option_id, (self.now)())
            .await
    }

    async fn unvote(&self, actor: Uuid, poll_id: Uuid) -> Outcome<()> {
        self.store.delete_vote(actor, poll_id, (self.now)()).await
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
        let query = validate_people_query(text, role, market, limit, offset)?;
        let limit = query.limit;
        let page = PeopleQuery {
            limit: limit + 1,
            ..query
        };
        let members = self.store.list_people(viewer, page).await?;
        Ok(page_of(members, limit))
    }

    async fn followed_feed(&self, actor: Uuid, category: &str, limit: i64) -> Outcome<Vec<Post>> {
        let query = FeedQuery {
            followed_only: true,
            ..validate_feed_query(category, limit)?
        };
        self.store.list_feed(Some(actor), query).await
    }

    async fn notifications(&self, actor: Uuid, limit: i64) -> Outcome<Vec<Notification>> {
        self.store
            .list_notifications(actor, clamp_limit(limit))
            .await
    }

    async fn mark_notifications_read(&self, actor: Uuid) -> Outcome<()> {
        self.store
            .mark_notifications_read(actor, (self.now)())
            .await
    }

    async fn follow(&self, actor: Uuid, handle: &str) -> Outcome<FollowState> {
        let handle = valid_follow_handle(handle)?;
        self.store.add_follow(actor, (self.new_id)(), &handle).await
    }

    async fn unfollow(&self, actor: Uuid, handle: &str) -> Outcome<FollowState> {
        let handle = valid_follow_handle(handle)?;
        self.store.delete_follow(actor, &handle).await
    }

    async fn followers(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Member>, bool)> {
        let query = validate_follow_list_query(handle, limit, offset)?;
        let limit = query.limit;
        let page = FollowListQuery {
            limit: limit + 1,
            ..query
        };
        let members = self.store.list_followers(viewer, page).await?;
        Ok(page_of(members, limit))
    }

    async fn following(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
        limit: i64,
        offset: i64,
    ) -> Outcome<(Vec<Member>, bool)> {
        let query = validate_follow_list_query(handle, limit, offset)?;
        let limit = query.limit;
        let page = FollowListQuery {
            limit: limit + 1,
            ..query
        };
        let members = self.store.list_following(viewer, page).await?;
        Ok(page_of(members, limit))
    }
}
