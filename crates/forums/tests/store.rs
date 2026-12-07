#[path = "../../core/tests/support/mod.rs"]
mod support;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::TimeDelta;
use rt_core::accounts::{Person, PersonDirectory};
use rt_core::db;
use rt_forums::*;
use sqlx::{PgPool, Postgres, Transaction};
use uuid::Uuid;

const PNG: &[u8] = b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR";

fn service(pool: &PgPool) -> ForumService {
    ForumService::new(Arc::new(PostgresForumStore::new(pool.clone())))
}

async fn newcomer(pool: &PgPool) -> Uuid {
    support::account(pool).await
}

async fn member(pool: &PgPool, service: &ForumService, prefix: &str) -> Uuid {
    let id = newcomer(pool).await;
    let input = ProfileInput {
        handle: support::unique(prefix),
        ..ProfileInput::default()
    };
    service.save_profile(id, input).await.unwrap();
    id
}

async fn handle_of(service: &ForumService, account: Uuid) -> String {
    service.profile(account, None).await.unwrap().handle
}

async fn user_tx(pool: &PgPool, user: Uuid) -> Transaction<'static, Postgres> {
    db::user_tx(pool, user).await.unwrap()
}

fn calculation() -> Embed {
    Embed {
        kind: EMBED_CALCULATION.into(),
        calculation: Some(CalculationEmbed {
            price: "412500".into(),
            down: "25".into(),
            rate: "6.75".into(),
            rent: "2450".into(),
            ..CalculationEmbed::default()
        }),
        ..Embed::default()
    }
}

fn yes_or_no() -> NewPoll {
    NewPoll {
        options: vec!["Yes".into(), "No".into()],
        ..NewPoll::default()
    }
}

#[tokio::test]
async fn forum_store_end_to_end() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = PostgresForumStore::new(pool.clone());
    let service = service(pool);

    let author = member(pool, &service, "author").await;
    let other = member(pool, &service, "other").await;
    let no_profile = newcomer(pool).await;

    let taken = ProfileInput {
        handle: handle_of(&service, author).await,
        ..ProfileInput::default()
    };
    assert!(matches!(
        service.save_profile(other, taken).await,
        Err(ForumError::HandleTaken(_))
    ));

    let hello = NewPost {
        category: CATEGORY_LAND.into(),
        body: "hi".into(),
        ..NewPost::default()
    };
    assert!(matches!(
        service.create_post(no_profile, hello).await,
        Err(ForumError::ProfileMissing)
    ));

    let both = NewPost {
        category: CATEGORY_SINGLE_FAMILY.into(),
        body: "Both at once.".into(),
        embed: Some(calculation()),
        poll: Some(yes_or_no()),
        ..NewPost::default()
    };
    assert!(matches!(
        service.create_post(author, both).await,
        Err(ForumError::InvalidPost(_))
    ));
    let attached = NewPost {
        category: CATEGORY_LAND.into(),
        body: "Real numbers.".into(),
        embed: Some(calculation()),
        ..NewPost::default()
    };
    let attached = service.create_post(author, attached).await.unwrap();
    assert_eq!(attached.embed, Some(calculation()));

    let input = NewPost {
        category: CATEGORY_SINGLE_FAMILY.into(),
        city_label: "PHX".into(),
        sentiment: SENTIMENT_UP.into(),
        body: "Under contract in Mesa.".into(),
        poll: Some(yes_or_no()),
        thread: vec!["Seller cut $12.5k.".into(), "Real numbers below.".into()],
        ..NewPost::default()
    };
    let post = service.create_post(author, input).await.unwrap();
    let poll = post.poll.clone().expect("poll");
    assert_eq!(poll.options.len(), 2);
    assert_eq!(post.replies, 1);

    assert!(matches!(
        service
            .edit_post(other, post.id, "hijacked", SENTIMENT_DOWN)
            .await,
        Err(ForumError::Forbidden)
    ));
    assert!(matches!(
        service.delete_post(other, post.id).await,
        Err(ForumError::Forbidden)
    ));
    let mut tx = user_tx(pool, other).await;
    let updated = sqlx::query("UPDATE app.posts SET body = 'hijacked' WHERE id = $1")
        .bind(post.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(updated.rows_affected(), 0);
    let deleted = sqlx::query("DELETE FROM app.posts WHERE id = $1")
        .bind(post.id)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(deleted.rows_affected(), 0);
    tx.commit().await.unwrap();

    let edited = service
        .edit_post(
            author,
            post.id,
            "Under contract in Mesa. Updated.",
            SENTIMENT_NONE,
        )
        .await
        .unwrap();
    assert_eq!(edited.body, "Under contract in Mesa. Updated.");
    assert_eq!(edited.sentiment, SENTIMENT_NONE);

    service.react(other, post.id, REACTION_LIKE).await.unwrap();
    service.react(other, post.id, REACTION_BULL).await.unwrap();
    service.react(author, post.id, REACTION_LIKE).await.unwrap();
    let seen = service.post(Some(other), post.id).await.unwrap();
    assert_eq!(
        seen.reactions,
        ReactionCounts {
            like: 1,
            bull: 1,
            bear: 0
        }
    );
    assert_eq!(seen.my_reaction, REACTION_BULL);
    assert!(matches!(
        service.react(other, Uuid::new_v4(), REACTION_LIKE).await,
        Err(ForumError::NotFound)
    ));
    let mut tx = user_tx(pool, other).await;
    let stolen = sqlx::query("DELETE FROM app.reactions WHERE post_id = $1 AND account_id = $2")
        .bind(post.id)
        .bind(author)
        .execute(&mut *tx)
        .await
        .unwrap();
    assert_eq!(stolen.rows_affected(), 0);
    tx.commit().await.unwrap();
    service.unreact(other, post.id).await.unwrap();

    for _ in 0..2 {
        service.repost(other, post.id).await.unwrap();
        service.share(other, post.id).await.unwrap();
    }
    let seen = service.post(Some(other), post.id).await.unwrap();
    assert_eq!((seen.reposts, seen.reposted, seen.shares), (1, true, 1));
    assert_eq!((seen.my_reaction.as_str(), seen.reactions.like), ("", 1));

    let [first, second] = [poll.options[0].id, poll.options[1].id];
    service.vote(other, poll.id, first).await.unwrap();
    service.vote(other, poll.id, second).await.unwrap();
    assert!(matches!(
        service.vote(other, poll.id, Uuid::new_v4()).await,
        Err(ForumError::InvalidPoll(_))
    ));
    let voted = service
        .post(Some(other), post.id)
        .await
        .unwrap()
        .poll
        .expect("poll");
    assert_eq!(voted.my_vote, Some(second));
    assert_eq!((voted.options[0].votes, voted.options[1].votes), (0, 1));
    let late = poll.ends_at + TimeDelta::seconds(1);
    assert!(matches!(
        store
            .set_vote(other, Uuid::new_v4(), poll.id, first, late)
            .await,
        Err(ForumError::PollClosed)
    ));

    let reply = service
        .reply(other, post.id, "Respect for posting the numbers.")
        .await
        .unwrap();
    let replies = service.replies(None, post.id, 10).await.unwrap();
    assert_eq!(replies.len(), 2);
    assert_eq!(replies[0].body, "Seller cut $12.5k.");
    assert_eq!(replies[1].id, reply.id);
    service.delete_post(other, reply.id).await.unwrap();
    let feed = service
        .feed(None, CATEGORY_SINGLE_FAMILY, 100)
        .await
        .unwrap();
    assert!(feed.iter().all(|item| item.parent_id.is_none()));
    let listed = feed
        .iter()
        .find(|item| item.id == post.id)
        .expect("new post in the feed");
    assert!(!listed.reposted && listed.my_reaction.is_empty());

    service.delete_post(author, post.id).await.unwrap();
    assert!(matches!(
        service.post(Some(author), post.id).await,
        Err(ForumError::NotFound)
    ));
    let leftovers: i64 = sqlx::query_scalar(
        "SELECT
            (SELECT count(*) FROM app.posts WHERE parent_id = $1) +
            (SELECT count(*) FROM app.reactions WHERE post_id = $1) +
            (SELECT count(*) FROM app.polls WHERE post_id = $1)",
    )
    .bind(post.id)
    .fetch_one(pool)
    .await
    .unwrap();
    assert_eq!(leftovers, 0);
}

#[tokio::test]
async fn removals_views_and_profile_tabs_run() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let service = service(pool);
    let author = member(pool, &service, "smoke").await;
    let input = NewPost {
        category: CATEGORY_FIXERS.into(),
        body: "Smoke.".into(),
        poll: Some(yes_or_no()),
        ..NewPost::default()
    };
    let post = service.create_post(author, input).await.unwrap();
    let poll = post.poll.clone().expect("poll");

    service.repost(author, post.id).await.unwrap();
    service.unrepost(author, post.id).await.unwrap();
    service
        .vote(author, poll.id, poll.options[0].id)
        .await
        .unwrap();
    service.unvote(author, poll.id).await.unwrap();
    service
        .record_view(None, post.id, "anonymous-token")
        .await
        .unwrap();
    service
        .record_view(Some(author), post.id, "member-token")
        .await
        .unwrap();

    let seen = service.post(Some(author), post.id).await.unwrap();
    assert_eq!((seen.reposts, seen.views), (0, 2));
    assert_eq!(seen.poll.and_then(|poll| poll.my_vote), None);

    let handle = handle_of(&service, author).await;
    for tab in ["", "posts", "replies", "articles"] {
        service
            .public_profile(Some(author), &handle, tab, 10)
            .await
            .unwrap();
    }
}

async fn insert_article(pool: &PgPool, status: &str) -> Uuid {
    let id = Uuid::new_v4();
    sqlx::query(
        "INSERT INTO app.articles (id, source_url, source_outlet, topic, headline, dek, status, published_at)
         VALUES ($1, $2, 'Test Wire', 'Market', 'Phoenix rents rise', 'A fourth month.', $3, now())",
    )
    .bind(id)
    .bind(format!("https://example.test/{id}"))
    .bind(status)
    .execute(pool)
    .await
    .unwrap();
    id
}

#[tokio::test]
async fn article_replies_end_to_end() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let service = service(pool);
    let author = member(pool, &service, "taker").await;
    let fan = member(pool, &service, "fan").await;
    let published = insert_article(pool, "published").await;
    let pending = insert_article(pool, "pending_review").await;

    for article in [pending, Uuid::new_v4()] {
        assert!(matches!(
            service.reply_to_article(author, article, "Nowhere.").await,
            Err(ForumError::NotFound)
        ));
    }

    let older = service
        .reply_to_article(author, published, "Mesa leases match this.")
        .await
        .unwrap();
    let newer = service
        .reply_to_article(fan, published, "Watch the permits.")
        .await
        .unwrap();
    assert_eq!(older.article_id, Some(published));
    assert_eq!(older.category, "");

    service.react(fan, older.id, REACTION_LIKE).await.unwrap();
    let reply = service
        .reply(fan, older.id, "Same in Tempe.")
        .await
        .unwrap();
    assert_eq!(reply.article_id, Some(published));

    let (top, more) = service
        .article_replies(None, published, "top", 10, 0)
        .await
        .unwrap();
    assert!(!more);
    assert_eq!(top.len(), 2);
    assert_eq!(
        (top[0].id, top[0].replies, top[0].reactions.like),
        (older.id, 1, 1)
    );
    let (latest, more) = service
        .article_replies(None, published, "latest", 1, 0)
        .await
        .unwrap();
    assert!(more);
    assert_eq!((latest.len(), latest[0].id), (1, newer.id));
    let (latest, more) = service
        .article_replies(None, published, "latest", 1, 1)
        .await
        .unwrap();
    assert!(!more);
    assert_eq!((latest.len(), latest[0].id), (1, older.id));

    let feed = service.feed(None, "", MAX_LIST_LIMIT).await.unwrap();
    assert!(feed.iter().all(|post| post.article_id.is_none()));
    let handle = handle_of(&service, author).await;
    let (profile, _) = service.public_profile(None, &handle, "", 10).await.unwrap();
    assert_eq!(profile.posts, 0);

    let mut tx = user_tx(pool, author).await;
    let both = sqlx::query(
        "INSERT INTO app.posts (id, author_id, article_id, category, body) VALUES ($1, $2, $3, 'land', 'both')",
    )
    .bind(Uuid::new_v4())
    .bind(author)
    .bind(published)
    .execute(&mut *tx)
    .await;
    assert!(both.is_err());
}

#[tokio::test]
async fn episode_replies_end_to_end() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let service = service(pool);
    let author = member(pool, &service, "listener").await;
    let fan = member(pool, &service, "fan").await;
    let episode = format!("ep-{}", Uuid::new_v4());

    let older = service
        .reply_to_episode(author, &episode, "Great episode.")
        .await
        .unwrap();
    let newer = service
        .reply_to_episode(fan, &episode, "The rent segment was useful.")
        .await
        .unwrap();
    assert_eq!(older.episode_id, episode);
    assert_eq!(older.category, "");
    assert_eq!(older.article_id, None);

    service.react(fan, older.id, REACTION_LIKE).await.unwrap();
    let reply = service.reply(fan, older.id, "Agreed.").await.unwrap();
    assert_eq!(reply.episode_id, episode);

    let (top, more) = service
        .episode_replies(None, &episode, "top", 10, 0)
        .await
        .unwrap();
    assert!(!more);
    assert_eq!(top.len(), 2);
    assert_eq!(
        (top[0].id, top[0].replies, top[0].reactions.like),
        (older.id, 1, 1)
    );
    let (latest, more) = service
        .episode_replies(None, &episode, "latest", 1, 0)
        .await
        .unwrap();
    assert!(more);
    assert_eq!((latest.len(), latest[0].id), (1, newer.id));

    let elsewhere = format!("ep-{}", Uuid::new_v4());
    let (other, _) = service
        .episode_replies(None, &elsewhere, "top", 10, 0)
        .await
        .unwrap();
    assert!(other.is_empty());

    let feed = service.feed(None, "", MAX_LIST_LIMIT).await.unwrap();
    assert!(feed.iter().all(|post| post.episode_id.is_empty()));
    let handle = handle_of(&service, author).await;
    let (profile, _) = service.public_profile(None, &handle, "", 10).await.unwrap();
    assert_eq!(profile.posts, 0);

    let mut tx = user_tx(pool, author).await;
    let both = sqlx::query(
        "INSERT INTO app.posts (id, author_id, episode_id, category, body) VALUES ($1, $2, $3, 'land', 'both homes')",
    )
    .bind(Uuid::new_v4())
    .bind(author)
    .bind(&episode)
    .execute(&mut *tx)
    .await;
    assert!(both.is_err());
}

struct FixedPeople {
    email: String,
}

#[async_trait]
impl PersonDirectory for FixedPeople {
    async fn person(&self, _: &str) -> anyhow::Result<Person> {
        Ok(Person {
            verified_emails: vec![self.email.clone()],
            ..Person::default()
        })
    }
}

#[tokio::test]
async fn first_profile_call_assigns_a_unique_handle() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let store = PostgresForumStore::new(pool.clone());
    let local = support::unique("eng708");
    let service = service(pool).with_people(Arc::new(FixedPeople {
        email: format!("{local}@example.com"),
    }));
    let first = newcomer(pool).await;
    let second = newcomer(pool).await;
    let clerk = Some("user_test");

    let first_profile = service.profile(first, clerk).await.unwrap();
    assert_eq!(first_profile.handle, local);
    let second_profile = service.profile(second, clerk).await.unwrap();
    assert_ne!(second_profile.handle, local);
    assert!(valid_handle(&second_profile.handle));
    let again = service.profile(first, clerk).await.unwrap();
    assert_eq!(again.handle, first_profile.handle);

    let renamed = format!("{local}_x");
    let input = ProfileInput {
        handle: renamed.clone(),
        ..ProfileInput::default()
    };
    service.save_profile(first, input).await.unwrap();
    let never_applied = Profile {
        account_id: first,
        handle: support::unique("nope"),
        ..Profile::default()
    };
    store.create_profile(&never_applied).await.unwrap();
    assert_eq!(service.profile(first, clerk).await.unwrap().handle, renamed);
}

#[tokio::test]
async fn profile_banner_end_to_end() {
    let Some(database) = support::database().await else {
        return;
    };
    let pool = &database.pool;
    let service = service(pool);
    let owner = member(pool, &service, "banner").await;
    let stranger = member(pool, &service, "stranger").await;
    let no_profile = newcomer(pool).await;
    let profile = service.profile(owner, None).await.unwrap();
    assert_eq!(profile.banner_version, 0);

    assert!(matches!(
        service.set_banner(no_profile, PNG.to_vec()).await,
        Err(ForumError::ProfileMissing)
    ));
    service.set_banner(owner, PNG.to_vec()).await.unwrap();
    service.set_banner(owner, PNG.to_vec()).await.unwrap();
    let banner = service.banner(&profile.handle).await.unwrap();
    assert_eq!(banner.content_type, "image/png");
    assert_eq!(banner.image, PNG);
    assert_ne!(
        service.profile(owner, None).await.unwrap().banner_version,
        0
    );

    service.remove_banner(stranger).await.unwrap();
    service.banner(&profile.handle).await.unwrap();
    service.remove_banner(owner).await.unwrap();
    assert!(matches!(
        service.banner(&profile.handle).await,
        Err(ForumError::NotFound)
    ));
}
