use std::collections::{HashSet, VecDeque};
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use rt_core::accounts::{Person, PersonDirectory};
use uuid::Uuid;

use super::{ForumService, ForumStore, ForumUseCases};
use crate::domain::*;

type Outcome<T> = Result<T, ForumError>;

#[derive(Default)]
struct Recorded {
    view_key: String,
    created: Option<Vec<PostRecord>>,
    poll: Option<PollRecord>,
    post: Post,
    missing_post: bool,
    forbidden_update: bool,
    updated: PostEdit,
    reaction: String,
    vote_option: Uuid,
    vote_at: DateTime<Utc>,
    profile: Profile,
    feed_query: FeedQuery,
    reply_limit: i64,
    article_query: ArticlePostsQuery,
    episode_query: EpisodePostsQuery,
    rows: Vec<Post>,
    taken: HashSet<String>,
    tried: Vec<String>,
    banner: Banner,
    members: Vec<Member>,
    people_query: PeopleQuery,
    follow_query: FollowListQuery,
    follow_handle: String,
    follow_id: Uuid,
    follow_viewer: Option<Uuid>,
}

#[derive(Default)]
struct StoreStub(Mutex<Recorded>);

impl StoreStub {
    fn with(recorded: Recorded) -> Arc<Self> {
        Arc::new(Self(Mutex::new(recorded)))
    }

    fn state(&self) -> std::sync::MutexGuard<'_, Recorded> {
        self.0.lock().unwrap()
    }

    fn update_result(&self) -> Outcome<()> {
        if self.state().forbidden_update {
            Err(ForumError::Forbidden)
        } else {
            Ok(())
        }
    }
}

#[async_trait]
impl ForumStore for StoreStub {
    async fn get_profile(&self, _: Uuid) -> Outcome<Profile> {
        let profile = self.state().profile.clone();
        if profile.handle.is_empty() {
            return Err(ForumError::NotFound);
        }
        Ok(profile)
    }
    async fn get_public_profile(
        &self,
        viewer: Option<Uuid>,
        handle: &str,
    ) -> Outcome<PublicProfile> {
        if handle != self.state().profile.handle {
            return Err(ForumError::NotFound);
        }
        self.state().follow_viewer = viewer;
        Ok(PublicProfile {
            handle: handle.into(),
            posts: 3,
            ..PublicProfile::default()
        })
    }
    async fn set_banner(&self, _: Uuid, banner: Banner) -> Outcome<()> {
        self.state().banner = banner;
        Ok(())
    }
    async fn delete_banner(&self, _: Uuid) -> Outcome<()> {
        Ok(())
    }
    async fn get_banner(&self, handle: &str) -> Outcome<Banner> {
        let state = self.state();
        if handle != state.profile.handle || state.banner.content_type.is_empty() {
            return Err(ForumError::NotFound);
        }
        Ok(state.banner.clone())
    }
    async fn upsert_profile(&self, profile: &Profile) -> Outcome<()> {
        self.state().profile = profile.clone();
        Ok(())
    }
    async fn create_profile(&self, profile: &Profile) -> Outcome<()> {
        let mut state = self.state();
        state.tried.push(profile.handle.clone());
        if state.taken.contains(&profile.handle) {
            return Err(ForumError::HandleTaken(Detail::default()));
        }
        if state.profile.handle.is_empty() {
            state.profile = profile.clone();
        }
        Ok(())
    }
    async fn create_posts(
        &self,
        _: Uuid,
        posts: &[PostRecord],
        poll: Option<&PollRecord>,
    ) -> Outcome<()> {
        let mut state = self.state();
        state.created = Some(posts.to_vec());
        state.poll = poll.cloned();
        Ok(())
    }
    async fn get_post(&self, _: Option<Uuid>, post_id: Uuid) -> Outcome<Post> {
        let state = self.state();
        if state.missing_post {
            return Err(ForumError::NotFound);
        }
        let mut post = state.post.clone();
        if post.id.is_nil() {
            post.id = post_id;
        }
        Ok(post)
    }
    async fn list_feed(&self, _: Option<Uuid>, query: FeedQuery) -> Outcome<Vec<Post>> {
        self.state().feed_query = query;
        Ok(Vec::new())
    }
    async fn list_replies(&self, _: Option<Uuid>, _: Uuid, limit: i64) -> Outcome<Vec<Post>> {
        self.state().reply_limit = limit;
        Ok(Vec::new())
    }
    async fn list_answered_threads(&self, _: i64) -> Outcome<Vec<SitemapThread>> {
        Ok(Vec::new())
    }
    async fn list_article_posts(
        &self,
        _: Option<Uuid>,
        query: ArticlePostsQuery,
    ) -> Outcome<Vec<Post>> {
        let mut state = self.state();
        state.article_query = query;
        Ok(state.rows.clone())
    }
    async fn list_episode_posts(
        &self,
        _: Option<Uuid>,
        query: EpisodePostsQuery,
    ) -> Outcome<Vec<Post>> {
        let mut state = self.state();
        state.episode_query = query;
        Ok(state.rows.clone())
    }
    async fn update_post(&self, _: Uuid, _: Uuid, edit: PostEdit, _: DateTime<Utc>) -> Outcome<()> {
        self.state().updated = edit;
        self.update_result()
    }
    async fn delete_post(&self, _: Uuid, _: Uuid) -> Outcome<()> {
        self.update_result()
    }
    async fn set_reaction(&self, _: Uuid, _: Uuid, _: Uuid, kind: &str) -> Outcome<()> {
        self.state().reaction = kind.into();
        Ok(())
    }
    async fn delete_reaction(&self, _: Uuid, _: Uuid) -> Outcome<()> {
        Ok(())
    }
    async fn add_repost(&self, _: Uuid, _: Uuid, _: Uuid) -> Outcome<()> {
        Ok(())
    }
    async fn delete_repost(&self, _: Uuid, _: Uuid) -> Outcome<()> {
        Ok(())
    }
    async fn add_share(&self, _: Uuid, _: Uuid, _: Uuid) -> Outcome<()> {
        Ok(())
    }
    async fn add_view(&self, _: Option<Uuid>, _: Uuid, viewer_key: &str) -> Outcome<()> {
        self.state().view_key = viewer_key.into();
        Ok(())
    }
    async fn set_vote(
        &self,
        _: Uuid,
        _: Uuid,
        _: Uuid,
        option_id: Uuid,
        at: DateTime<Utc>,
    ) -> Outcome<()> {
        let mut state = self.state();
        state.vote_option = option_id;
        state.vote_at = at;
        Ok(())
    }
    async fn delete_vote(&self, _: Uuid, _: Uuid, _: DateTime<Utc>) -> Outcome<()> {
        Ok(())
    }
    async fn list_people(&self, _: Option<Uuid>, query: PeopleQuery) -> Outcome<Vec<Member>> {
        let mut state = self.state();
        state.people_query = query;
        Ok(state.members.clone())
    }
    async fn add_follow(&self, _: Uuid, follow_id: Uuid, handle: &str) -> Outcome<FollowState> {
        let mut state = self.state();
        state.follow_id = follow_id;
        state.follow_handle = handle.into();
        Ok(FollowState {
            following: true,
            followers: 1,
        })
    }
    async fn list_notifications(&self, _: Uuid, limit: i64) -> Outcome<Vec<Notification>> {
        self.state().reply_limit = limit;
        Ok(Vec::new())
    }
    async fn mark_notifications_read(&self, _: Uuid, _: DateTime<Utc>) -> Outcome<()> {
        Ok(())
    }
    async fn delete_follow(&self, _: Uuid, handle: &str) -> Outcome<FollowState> {
        self.state().follow_handle = handle.into();
        Ok(FollowState::default())
    }
    async fn list_followers(
        &self,
        viewer: Option<Uuid>,
        query: FollowListQuery,
    ) -> Outcome<Vec<Member>> {
        let mut state = self.state();
        state.follow_query = query;
        state.follow_viewer = viewer;
        Ok(state.members.clone())
    }
    async fn list_following(
        &self,
        viewer: Option<Uuid>,
        query: FollowListQuery,
    ) -> Outcome<Vec<Member>> {
        let mut state = self.state();
        state.follow_query = query;
        state.follow_viewer = viewer;
        Ok(state.members.clone())
    }
}

struct PeopleStub(Option<Person>);

#[async_trait]
impl PersonDirectory for PeopleStub {
    async fn person(&self, _: &str) -> anyhow::Result<Person> {
        self.0.clone().ok_or_else(|| anyhow::anyhow!("clerk down"))
    }
}

fn people(email: &str, image_url: &str) -> Arc<PeopleStub> {
    Arc::new(PeopleStub(Some(Person {
        verified_emails: vec![email.into()],
        image_url: image_url.into(),
    })))
}

fn fixed_now() -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 11, 12, 9, 0, 0).unwrap()
}

fn service(store: &Arc<StoreStub>) -> ForumService {
    let mut service = ForumService::new(store.clone());
    service.now = Box::new(fixed_now);
    let counter = AtomicU8::new(0);
    service.new_id = Box::new(move || {
        let next = counter.fetch_add(1, Ordering::SeqCst) + 1;
        Uuid::new_v5(&Uuid::NAMESPACE_OID, &[next])
    });
    service
}

#[tokio::test]
async fn create_post_chains_thread_and_poll() {
    let store = StoreStub::with(Recorded::default());
    let actor = Uuid::new_v4();
    let input = NewPost {
        category: CATEGORY_MULTIFAMILY.into(),
        city_label: "IND".into(),
        body: "Second door.".into(),
        poll: Some(NewPoll {
            options: vec!["Yes".into(), "No".into()],
            ..NewPoll::default()
        }),
        thread: vec![
            "Both sides leased.".into(),
            String::new(),
            "Boring on purpose.".into(),
        ],
        ..NewPost::default()
    };
    service(&store).create_post(actor, input).await.unwrap();

    let state = store.state();
    let created = state.created.as_ref().unwrap();
    assert_eq!(created.len(), 3);
    assert_eq!(created[0].parent_id, None);
    assert_eq!(created[0].author_id, actor);
    for pair in created.windows(2) {
        assert_eq!(pair[1].parent_id, Some(pair[0].id));
        assert_eq!(pair[1].category, CATEGORY_MULTIFAMILY);
        assert_eq!(pair[1].city_label, "IND");
        assert!(pair[1].created_at > pair[0].created_at);
    }
    let poll = state.poll.as_ref().unwrap();
    assert_eq!(poll.post_id, created[0].id);
    assert_eq!(poll.options.len(), 2);
    assert_eq!(poll.options[1].position, 1);
    assert_eq!(poll.ends_at, fixed_now() + TimeDelta::hours(24));
}

#[tokio::test]
async fn reply_inherits_where_its_parent_lives() {
    let article = Uuid::new_v4();
    let parents = [
        Post {
            id: Uuid::new_v4(),
            category: CATEGORY_FIXERS.into(),
            city_label: "PHX".into(),
            ..Post::default()
        },
        Post {
            id: Uuid::new_v4(),
            article_id: Some(article),
            ..Post::default()
        },
        Post {
            id: Uuid::new_v4(),
            episode_id: "dQw4w9WgXcQ".into(),
            ..Post::default()
        },
    ];
    for parent in parents {
        let store = StoreStub::with(Recorded {
            post: parent.clone(),
            ..Recorded::default()
        });
        service(&store)
            .reply(Uuid::new_v4(), parent.id, " Keep that gap. ")
            .await
            .unwrap();
        let reply = store.state().created.clone().unwrap().remove(0);
        assert_eq!(reply.parent_id, Some(parent.id));
        assert_eq!(reply.article_id, parent.article_id);
        assert_eq!(reply.episode_id, episode_of(&parent));
        assert_eq!(reply.category, parent.category);
        assert_eq!(reply.city_label, parent.city_label);
        assert_eq!(reply.body, "Keep that gap.");
    }
}

#[tokio::test]
async fn reply_to_missing_post_is_not_found() {
    let store = StoreStub::with(Recorded {
        missing_post: true,
        ..Recorded::default()
    });
    let result = service(&store)
        .reply(Uuid::new_v4(), Uuid::new_v4(), "hello")
        .await;
    assert!(matches!(result, Err(ForumError::NotFound)));
}

#[tokio::test]
async fn edit_post_passes_ownership_errors_through_and_rejects_empty_bodies() {
    let store = StoreStub::with(Recorded {
        forbidden_update: true,
        ..Recorded::default()
    });
    let forum = service(&store);
    let result = forum
        .edit_post(Uuid::new_v4(), Uuid::new_v4(), "new words", SENTIMENT_UP)
        .await;
    assert!(matches!(result, Err(ForumError::Forbidden)));
    assert_eq!(store.state().updated.body, "new words");
    assert_eq!(store.state().updated.sentiment, SENTIMENT_UP);
    let empty = forum
        .edit_post(Uuid::new_v4(), Uuid::new_v4(), "  ", SENTIMENT_NONE)
        .await;
    assert!(matches!(empty, Err(ForumError::InvalidPost(_))));
}

#[tokio::test]
async fn react_and_vote_validate_their_input() {
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store);
    let (actor, target) = (Uuid::new_v4(), Uuid::new_v4());
    let unknown = forum.react(actor, target, "wow").await.unwrap_err();
    assert_eq!(
        unknown.to_string(),
        "invalid post: unknown reaction \"wow\""
    );
    forum.react(actor, target, REACTION_BULL).await.unwrap();
    assert_eq!(store.state().reaction, REACTION_BULL);

    let missing = forum.vote(actor, target, Uuid::nil()).await;
    assert!(matches!(missing, Err(ForumError::InvalidPoll(_))));
    let option = Uuid::new_v4();
    forum.vote(actor, target, option).await.unwrap();
    assert_eq!(store.state().vote_option, option);
    assert_eq!(store.state().vote_at, fixed_now());
}

#[tokio::test]
async fn save_profile_normalises_the_handle() {
    let cases = [
        ("@Dana_Flips", "", Some("dana_flips")),
        ("a", "", None),
        ("has space", "", None),
        ("dana", "http://insecure.test/a.png", None),
        ("dana", "https://img.clerk.com/a.png", Some("dana")),
    ];
    for (handle, avatar, want) in cases {
        let store = StoreStub::with(Recorded::default());
        let input = ProfileInput {
            handle: handle.into(),
            avatar_url: avatar.into(),
            ..ProfileInput::default()
        };
        let result = service(&store).save_profile(Uuid::new_v4(), input).await;
        match want {
            Some(want) => assert_eq!(result.unwrap().handle, want),
            None => assert!(matches!(result, Err(ForumError::InvalidProfile(_)))),
        }
    }
}

#[tokio::test]
async fn save_profile_keeps_omitted_details_and_clears_empty_ones() {
    let store = StoreStub::with(Recorded {
        profile: Profile {
            handle: "dana".into(),
            display_name: "Dana Morales".into(),
            bio: "Six doors.".into(),
            location: "Mesa, AZ".into(),
            ..Profile::default()
        },
        ..Recorded::default()
    });
    let forum = service(&store);
    let input = ProfileInput {
        handle: "dana".into(),
        bio: Some("  Seven   doors now. ".into()),
        ..ProfileInput::default()
    };
    let profile = forum.save_profile(Uuid::new_v4(), input).await.unwrap();
    assert_eq!(profile.bio, "Seven doors now.");
    assert_eq!(profile.display_name, "Dana Morales");
    assert_eq!(profile.location, "Mesa, AZ");

    let input = ProfileInput {
        handle: "dana".into(),
        location: Some(String::new()),
        ..ProfileInput::default()
    };
    let profile = forum.save_profile(Uuid::new_v4(), input).await.unwrap();
    assert_eq!(profile.location, "");
}

#[tokio::test]
async fn bio_limit_counts_characters() {
    for (length, ok) in [(MAX_BIO_RUNES, true), (MAX_BIO_RUNES + 1, false)] {
        let store = StoreStub::with(Recorded::default());
        let input = ProfileInput {
            handle: "dana".into(),
            bio: Some("é".repeat(length)),
            ..ProfileInput::default()
        };
        let result = service(&store).save_profile(Uuid::new_v4(), input).await;
        assert_eq!(result.is_ok(), ok);
    }
}

async fn save_with_link(network: &str, link: &str) -> Outcome<Profile> {
    let store = StoreStub::with(Recorded::default());
    let mut input = ProfileInput {
        handle: "dana".into(),
        ..ProfileInput::default()
    };
    let value = Some(link.to_string());
    match network {
        "instagram" => input.instagram = value,
        "linkedin" => input.linkedin = value,
        "x" => input.x = value,
        "youtube" => input.youtube = value,
        _ => input.website = value,
    }
    service(&store).save_profile(Uuid::new_v4(), input).await
}

#[tokio::test]
async fn social_links_accept_https_links_on_their_own_network() {
    let accepted = [
        ("instagram", "https://instagram.com/dana"),
        ("instagram", "https://www.instagram.com/dana/"),
        ("linkedin", "https://www.linkedin.com/in/dana-morales"),
        ("x", "https://x.com/dana"),
        ("x", "https://twitter.com/dana"),
        ("youtube", "https://youtube.com/@dana"),
        ("youtube", "https://youtu.be/abc123"),
        ("youtube", "https://m.youtube.com/@dana"),
        ("website", "https://danamorales.example/about"),
    ];
    for (network, link) in accepted {
        let profile = save_with_link(network, link).await.unwrap();
        let saved = match network {
            "instagram" => profile.instagram,
            "linkedin" => profile.linkedin,
            "x" => profile.x,
            "youtube" => profile.youtube,
            _ => profile.website,
        };
        assert_eq!(saved, link, "{network} {link}");
    }
}

#[tokio::test]
async fn social_links_reject_other_hosts_and_schemes() {
    let rejected = [
        ("instagram", "http://instagram.com/dana"),
        ("instagram", "https://twitter.com/dana"),
        ("instagram", "https://notinstagram.com/dana"),
        ("instagram", "https://instagram.com.evil.example/dana"),
        ("instagram", "https://instagram.com@evil.example/dana"),
        ("instagram", "https://instagram.com:8443/dana"),
        ("instagram", "instagram.com/dana"),
        ("instagram", "@dana"),
        ("linkedin", "https://youtube.com/@dana"),
        ("x", "https://x.com/da na"),
        ("youtube", "javascript:alert(1)"),
        ("website", "http://danamorales.example"),
        ("website", "https://"),
        ("website", "https://localhost"),
        ("website", "ftp://danamorales.example"),
    ];
    for (network, link) in rejected {
        let result = save_with_link(network, link).await;
        assert!(
            matches!(result, Err(ForumError::InvalidProfile(_))),
            "{network} {link}"
        );
    }
}

#[tokio::test]
async fn social_link_limit_counts_characters() {
    let padding = "é".repeat(MAX_SOCIAL_LINK_RUNES);
    let long = format!("https://danamorales.example/{padding}");
    let result = save_with_link("website", &long).await;
    assert!(matches!(result, Err(ForumError::InvalidProfile(_))));
    let exact = format!(
        "https://danamorales.example/{}",
        "a".repeat(MAX_SOCIAL_LINK_RUNES - "https://danamorales.example/".len())
    );
    assert!(save_with_link("website", &exact).await.is_ok());
}

#[tokio::test]
async fn social_links_are_kept_when_omitted_and_cleared_when_empty() {
    let store = StoreStub::with(Recorded {
        profile: Profile {
            handle: "dana".into(),
            instagram: "https://instagram.com/dana".into(),
            website: "https://danamorales.example".into(),
            ..Profile::default()
        },
        ..Recorded::default()
    });
    let forum = service(&store);
    let input = ProfileInput {
        handle: "dana".into(),
        x: Some("  https://x.com/dana  ".into()),
        website: Some("   ".into()),
        ..ProfileInput::default()
    };
    let profile = forum.save_profile(Uuid::new_v4(), input).await.unwrap();
    assert_eq!(profile.instagram, "https://instagram.com/dana");
    assert_eq!(profile.x, "https://x.com/dana");
    assert_eq!(profile.website, "");
}

#[tokio::test]
async fn feed_query_and_limits() {
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store);
    forum.feed(None, "all", 0).await.unwrap();
    assert_eq!(store.state().feed_query.category, "");
    assert_eq!(store.state().feed_query.limit, DEFAULT_LIST_LIMIT);
    forum.feed(None, "land", 5000).await.unwrap();
    assert_eq!(store.state().feed_query.category, CATEGORY_LAND);
    assert_eq!(store.state().feed_query.limit, MAX_LIST_LIMIT);
    assert!(!store.state().feed_query.followed_only);
    forum
        .followed_feed(Uuid::new_v4(), "land", 5000)
        .await
        .unwrap();
    assert!(store.state().feed_query.followed_only);
    assert_eq!(store.state().feed_query.limit, MAX_LIST_LIMIT);
    forum.notifications(Uuid::new_v4(), 5000).await.unwrap();
    assert_eq!(store.state().reply_limit, MAX_LIST_LIMIT);
    let unknown = forum.feed(None, "castles", 10).await;
    assert!(matches!(unknown, Err(ForumError::InvalidQuery(_))));
    forum.replies(None, Uuid::new_v4(), -1).await.unwrap();
    assert_eq!(store.state().reply_limit, DEFAULT_LIST_LIMIT);
}

#[tokio::test]
async fn public_profile_normalises_the_handle_and_reads_the_tab() {
    let store = StoreStub::with(Recorded {
        profile: Profile {
            handle: "dana_doors".into(),
            ..Profile::default()
        },
        ..Recorded::default()
    });
    let forum = service(&store);
    let (profile, _) = forum
        .public_profile(None, " @Dana_Doors ", "", 0)
        .await
        .unwrap();
    assert_eq!(profile.handle, "dana_doors");
    assert_eq!(store.state().feed_query.author, "dana_doors");
    assert_eq!(store.state().feed_query.limit, DEFAULT_LIST_LIMIT);
    for bad in ["", "x", "no spaces", "nobody_here"] {
        let result = forum.public_profile(None, bad, "", 0).await;
        assert!(matches!(result, Err(ForumError::NotFound)), "{bad}");
    }
    for (raw, want) in [
        ("", ProfileTab::Posts),
        ("posts", ProfileTab::Posts),
        ("replies", ProfileTab::Replies),
        ("articles", ProfileTab::Articles),
    ] {
        forum
            .public_profile(None, "dana_doors", raw, 0)
            .await
            .unwrap();
        assert_eq!(store.state().feed_query.tab, want);
    }
    let unknown = forum.public_profile(None, "dana_doors", "doors", 0).await;
    assert!(matches!(unknown, Err(ForumError::InvalidQuery(_))));
}

#[tokio::test]
async fn article_and_episode_replies_report_more() {
    let rows: Vec<Post> = (0..3)
        .map(|_| Post {
            id: Uuid::new_v4(),
            ..Post::default()
        })
        .collect();
    let article = Uuid::new_v4();
    for (count, want_length, want_more) in [(3, 2, true), (2, 2, false), (1, 1, false)] {
        let store = StoreStub::with(Recorded {
            rows: rows[..count].to_vec(),
            ..Recorded::default()
        });
        let forum = service(&store);
        let (posts, more) = forum
            .article_replies(None, article, "latest", 2, 4)
            .await
            .unwrap();
        assert_eq!((posts.len(), more), (want_length, want_more));
        assert_eq!(
            store.state().article_query,
            ArticlePostsQuery {
                article_id: article,
                sort: ArticleSort::Latest,
                limit: 3,
                offset: 4,
            }
        );
        let (posts, more) = forum
            .episode_replies(None, "abc123", "latest", 2, 4)
            .await
            .unwrap();
        assert_eq!((posts.len(), more), (want_length, want_more));
        assert_eq!(
            store.state().episode_query,
            EpisodePostsQuery {
                episode_id: "abc123".into(),
                sort: ArticleSort::Latest,
                limit: 3,
                offset: 4,
            }
        );
    }
}

#[tokio::test]
async fn episode_requests_reject_bad_queries_and_ids() {
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store);
    for (sort, offset) in [("hot", 0), ("top", -1), ("top", MAX_ARTICLE_OFFSET + 1)] {
        let result = forum.episode_replies(None, "abc", sort, 5, offset).await;
        assert!(matches!(result, Err(ForumError::InvalidQuery(_))));
    }
    let long = "a".repeat(MAX_EPISODE_ID_LENGTH + 1);
    for id in ["", "   ", long.as_str(), "abc\ndef", "abc def"] {
        let read = forum.episode_replies(None, id, "top", 5, 0).await;
        assert!(matches!(read, Err(ForumError::NotFound)));
        let write = forum.reply_to_episode(Uuid::new_v4(), id, "hello").await;
        assert!(matches!(write, Err(ForumError::NotFound)));
    }
}

#[tokio::test]
async fn takes_and_episode_comments_belong_to_no_forum() {
    let actor = Uuid::new_v4();
    let article = Uuid::new_v4();
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store);
    for empty in [
        forum.reply_to_article(actor, article, "   ").await,
        forum.reply_to_episode(actor, "abc", "   ").await,
    ] {
        assert!(matches!(empty, Err(ForumError::InvalidPost(_))));
    }
    assert!(store.state().created.is_none());

    forum
        .reply_to_article(actor, article, "  Mesa leases match this.  ")
        .await
        .unwrap();
    let take = store.state().created.clone().unwrap().remove(0);
    assert_eq!(take.article_id, Some(article));
    assert_eq!(take.parent_id, None);
    assert_eq!(take.category, "");
    assert_eq!(take.city_label, "");
    assert_eq!(take.body, "Mesa leases match this.");
    assert_eq!(take.author_id, actor);

    forum
        .reply_to_episode(actor, "dQw4w9WgXcQ", "  Great episode.  ")
        .await
        .unwrap();
    let comment = store.state().created.clone().unwrap().remove(0);
    assert_eq!(comment.episode_id.as_deref(), Some("dQw4w9WgXcQ"));
    assert_eq!(comment.parent_id, None);
    assert_eq!(comment.article_id, None);
    assert_eq!(comment.category, "");
    assert_eq!(comment.body, "Great episode.");
}

#[tokio::test]
async fn first_profile_uses_the_email_handle_and_photo() {
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store).with_people(people(
        "jason.coawette@gmail.com",
        "https://img.clerk.com/abc",
    ));
    let profile = forum
        .profile(Uuid::new_v4(), Some("user_123"))
        .await
        .unwrap();
    assert_eq!(profile.handle, "jason_coawette");
    assert_eq!(profile.avatar_url, "https://img.clerk.com/abc");
}

#[tokio::test]
async fn first_profile_adds_a_suffix_when_the_handle_is_taken() {
    let store = StoreStub::with(Recorded {
        taken: ["jason".into(), "jason_1111".into()].into(),
        ..Recorded::default()
    });
    let mut forum = service(&store).with_people(people("jason@x.com", ""));
    let suffixes = Mutex::new(VecDeque::from(["1111", "2222"]));
    forum.digits = Box::new(move |_| suffixes.lock().unwrap().pop_front().unwrap().into());
    let profile = forum
        .profile(Uuid::new_v4(), Some("user_123"))
        .await
        .unwrap();
    assert_eq!(profile.handle, "jason_2222");
}

#[tokio::test]
async fn first_profile_survives_a_clerk_outage() {
    let store = StoreStub::with(Recorded::default());
    let mut forum = service(&store).with_people(Arc::new(PeopleStub(None)));
    forum.digits = Box::new(|_| "4821".into());
    let profile = forum
        .profile(Uuid::new_v4(), Some("user_123"))
        .await
        .unwrap();
    assert_eq!(profile.handle, "member_4821");
}

#[tokio::test]
async fn first_profile_gives_up_when_every_handle_is_taken() {
    let store = StoreStub::with(Recorded {
        taken: ["jason".into(), "jason_0000".into()].into(),
        ..Recorded::default()
    });
    let mut forum = service(&store).with_people(people("jason@x.com", ""));
    forum.digits = Box::new(|_| "0000".into());
    let error = forum.profile(Uuid::new_v4(), Some("u")).await.unwrap_err();
    assert_eq!(
        error.to_string(),
        "that handle is taken: no free handle after 8 tries"
    );
    assert_eq!(store.state().tried.len(), HANDLE_ATTEMPTS);
}

#[tokio::test]
async fn existing_profiles_are_kept() {
    let store = StoreStub::with(Recorded {
        profile: Profile {
            handle: "dana_doors".into(),
            ..Profile::default()
        },
        ..Recorded::default()
    });
    let profile = service(&store).profile(Uuid::new_v4(), None).await.unwrap();
    assert_eq!(profile.handle, "dana_doors");
    assert!(store.state().tried.is_empty());
}

#[tokio::test]
async fn new_profiles_without_a_real_photo_get_a_default_avatar() {
    let placeholder =
        "https://img.clerk.com/eyJ0eXBlIjoiZGVmYXVsdCIsImlpZCI6Imluc18xIiwicmlkIjoidXNlcl8xIn0";
    let cases = [
        (None, "avatar:1247"),
        (Some(people("dana@example.com", placeholder)), "avatar:1247"),
    ];
    for (directory, want) in cases {
        let store = StoreStub::with(Recorded::default());
        let mut forum = service(&store);
        if let Some(directory) = directory {
            forum = forum.with_people(directory);
        }
        forum.pick_avatar = Box::new(|count| count - 1);
        let profile = forum.profile(Uuid::new_v4(), Some("u")).await.unwrap();
        assert_eq!(profile.avatar_url, want);
    }
}

#[tokio::test]
async fn record_view_stores_a_hashed_token() {
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store);
    forum
        .record_view(None, Uuid::new_v4(), "abc")
        .await
        .unwrap();
    assert_eq!(
        store.state().view_key,
        "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
    );
    let empty = forum.record_view(None, Uuid::new_v4(), "").await;
    assert!(matches!(empty, Err(ForumError::InvalidPost(_))));
}

#[tokio::test]
async fn banners_are_sniffed_and_bounded() {
    let png: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";
    let jpeg: &[u8] = b"\xff\xd8\xff\xe0\x00\x10JFIF";
    let webp: &[u8] = b"RIFF\x00\x00\x00\x00WEBPVP8 ";
    for (content_type, image) in [
        ("image/png", png),
        ("image/jpeg", jpeg),
        ("image/webp", webp),
    ] {
        let store = StoreStub::with(Recorded::default());
        service(&store)
            .set_banner(Uuid::new_v4(), image.to_vec())
            .await
            .unwrap();
        assert_eq!(store.state().banner.content_type, content_type);
    }
    let mut oversized = png.to_vec();
    oversized.resize(png.len() + MAX_BANNER_BYTES, 0);
    for image in [b"<script>alert(1)</script>".to_vec(), oversized] {
        let store = StoreStub::with(Recorded::default());
        let result = service(&store).set_banner(Uuid::new_v4(), image).await;
        assert!(matches!(result, Err(ForumError::InvalidBanner)));
        assert_eq!(store.state().banner.content_type, "");
    }
}

#[tokio::test]
async fn banner_lookup_normalises_the_handle() {
    let store = StoreStub::with(Recorded {
        profile: Profile {
            handle: "jason".into(),
            ..Profile::default()
        },
        banner: Banner {
            content_type: "image/png".into(),
            ..Banner::default()
        },
        ..Recorded::default()
    });
    let forum = service(&store);
    assert_eq!(
        forum.banner(" @Jason ").await.unwrap().content_type,
        "image/png"
    );
    assert!(matches!(
        forum.banner("../etc").await,
        Err(ForumError::NotFound)
    ));
}

fn members(count: usize) -> Vec<Member> {
    (0..count)
        .map(|index| Member {
            handle: format!("member_{index}"),
            ..Member::default()
        })
        .collect()
}

#[tokio::test]
async fn people_search_trims_the_text_caps_the_limit_and_reports_more() {
    let store = StoreStub::with(Recorded {
        members: members(21),
        ..Recorded::default()
    });
    let (page, more) = service(&store)
        .people(None, "  Jane   Doe ", "", "", 0, 0)
        .await
        .unwrap();
    assert_eq!(page.len(), 20);
    assert!(more);
    let query = store.state().people_query.clone();
    assert_eq!(query.text, "Jane Doe");
    assert_eq!(query.limit, 21);

    let store = StoreStub::with(Recorded::default());
    service(&store)
        .people(None, "", "", "", 9999, 5)
        .await
        .unwrap();
    let query = store.state().people_query.clone();
    assert_eq!(query.limit, MAX_PEOPLE_LIMIT + 1);
    assert_eq!(query.offset, 5);
    assert_eq!((query.role.as_str(), query.market.as_str()), ("", ""));
}

#[tokio::test]
async fn people_filters_are_normalized_and_passed_to_the_store() {
    let store = StoreStub::with(Recorded::default());
    service(&store)
        .people(None, "", " Agent ", " phx ", 10, 0)
        .await
        .unwrap();
    let query = store.state().people_query.clone();
    assert_eq!(
        (query.role.as_str(), query.market.as_str()),
        ("agent", "PHX")
    );

    service(&store)
        .people(None, "", "", "las", 10, 0)
        .await
        .unwrap();
    let query = store.state().people_query.clone();
    assert_eq!((query.role.as_str(), query.market.as_str()), ("", "LAS"));
}

#[tokio::test]
async fn people_filters_reject_unknown_values() {
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store);
    for (role, market) in [
        ("investor", ""),
        ("", "NYC"),
        ("agent", "XXX"),
        ("agen", "PHX"),
    ] {
        assert!(
            matches!(
                forum.people(None, "", role, market, 10, 0).await,
                Err(ForumError::InvalidQuery(_))
            ),
            "{role} {market}"
        );
    }
}

#[tokio::test]
async fn people_search_rejects_long_text_and_bad_offsets() {
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store);
    let long = "a".repeat(MAX_PEOPLE_SEARCH_RUNES + 1);
    assert!(matches!(
        forum.people(None, &long, "", "", 10, 0).await,
        Err(ForumError::InvalidQuery(_))
    ));
    assert!(matches!(
        forum.people(None, "", "", "", 10, -1).await,
        Err(ForumError::InvalidQuery(_))
    ));
    assert!(matches!(
        forum
            .people(None, "", "", "", 10, MAX_ARTICLE_OFFSET + 1)
            .await,
        Err(ForumError::InvalidQuery(_))
    ));
}

#[tokio::test]
async fn follow_cleans_the_handle_and_mints_an_id() {
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store);
    let state = forum.follow(Uuid::new_v4(), " @Jason_RE ").await.unwrap();
    assert_eq!(
        state,
        FollowState {
            following: true,
            followers: 1
        }
    );
    assert_eq!(store.state().follow_handle, "jason_re");
    assert!(!store.state().follow_id.is_nil());

    forum.unfollow(Uuid::new_v4(), "@Other").await.unwrap();
    assert_eq!(store.state().follow_handle, "other");
}

#[tokio::test]
async fn follow_with_a_malformed_handle_is_not_found() {
    let store = StoreStub::with(Recorded::default());
    let forum = service(&store);
    for handle in ["", "a", "bad handle", "x/../y"] {
        assert!(matches!(
            forum.follow(Uuid::new_v4(), handle).await,
            Err(ForumError::NotFound)
        ));
        assert!(matches!(
            forum.unfollow(Uuid::new_v4(), handle).await,
            Err(ForumError::NotFound)
        ));
        assert!(matches!(
            forum.followers(None, handle, 10, 0).await,
            Err(ForumError::NotFound)
        ));
    }
    assert!(store.state().follow_handle.is_empty());
}

#[tokio::test]
async fn follower_lists_page_by_one_extra_row() {
    let viewer = Uuid::new_v4();
    let store = StoreStub::with(Recorded {
        members: members(3),
        ..Recorded::default()
    });
    let forum = service(&store);
    let (page, more) = forum.followers(Some(viewer), "@Jason", 2, 4).await.unwrap();
    assert_eq!(page.len(), 2);
    assert!(more);
    {
        let state = store.state();
        assert_eq!(state.follow_query.handle, "jason");
        assert_eq!(state.follow_query.limit, 3);
        assert_eq!(state.follow_query.offset, 4);
        assert_eq!(state.follow_viewer, Some(viewer));
    }

    let (page, more) = forum.following(None, "jason", 5, 0).await.unwrap();
    assert_eq!(page.len(), 3);
    assert!(!more);
}
