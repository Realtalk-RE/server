#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::{DateTime, TimeDelta, TimeZone, Utc};
use rt_creators::{Entry, Follow, Platform, Post, PostReader, PostStore, PostgresPostStore};

fn at(hour: i64) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(2026, 12, 20, 0, 0, 0).unwrap() + TimeDelta::hours(hour)
}

fn post(handle: &str, id: &str, hour: i64) -> Post {
    Post {
        platform: Platform::Youtube,
        handle: handle.to_string(),
        creator_id: "coach".to_string(),
        entry: Entry {
            id: id.to_string(),
            title: format!("Title {id}"),
            text: "Text".to_string(),
            url: "https://example.com/v".to_string(),
            image_url: "https://example.com/i.jpg".to_string(),
            published_at: at(hour),
        },
    }
}

fn follow(handle: &str, since: i64) -> Follow {
    Follow {
        platform: Platform::Youtube,
        handle: handle.to_string(),
        since: at(since),
    }
}

fn ids(posts: &[Post]) -> Vec<&str> {
    posts.iter().map(|post| post.entry.id.as_str()).collect()
}

#[tokio::test]
async fn keeps_exactly_what_was_last_fetched() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresPostStore::new(database.pool.clone());
    let [one, two] = ["one", "two"].map(support::unique);
    let first = [
        post(&one, "a", 1),
        post(&one, "b", 3),
        post(&one, "c", 5),
        post(&one, "c", 5),
    ];
    store
        .replace(Platform::Youtube, &one, &first, at(6))
        .await
        .unwrap();
    store
        .replace(Platform::Youtube, &two, &[post(&two, "d", 4)], at(6))
        .await
        .unwrap();

    let both = [follow(&one, 0), follow(&two, 0)];
    let found = store.newest(&both, 10).await.unwrap();
    assert_eq!(ids(&found), ["c", "d", "b", "a"]);
    assert_eq!(found[0], first[2]);
    assert_eq!(ids(&store.newest(&both, 1).await.unwrap()), ["c", "d"]);
    assert_eq!(
        ids(&store.newest(&[follow(&one, 3)], 10).await.unwrap()),
        ["c"]
    );

    store
        .replace(Platform::Youtube, &one, &first[..2], at(7))
        .await
        .unwrap();
    assert_eq!(
        ids(&store.newest(&both, 10).await.unwrap()),
        ["d", "b", "a"]
    );

    assert_eq!(store.prune(&[follow(&one, 2)]).await.unwrap(), 2);
    assert_eq!(ids(&store.newest(&both, 10).await.unwrap()), ["b"]);
    store
        .replace(Platform::Youtube, &one, &[], at(8))
        .await
        .unwrap();
    assert!(store.newest(&both, 10).await.unwrap().is_empty());
}
