#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::{TimeDelta, Utc};
use rt_dealpolls::*;
use uuid::Uuid;

#[tokio::test]
async fn every_deal_poll_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresStore::new(database.pool.clone());
    let author = support::member(&database.pool).await;
    let stranger = support::account(&database.pool).await;
    let now = Utc::now();
    let record = PollRecord {
        id: Uuid::new_v4(),
        author_id: author,
        market: "PHX".into(),
        prompt: "Buy or pass?".into(),
        property: Property {
            price: 400_000,
            original_price: 415_000,
            specs: "3 bd".into(),
            ..Property::default()
        },
        created: now,
        closes: now + TimeDelta::days(3),
    };
    let id = record.id;
    store.create(&record).await.unwrap();

    for (viewer, market) in [(None, ""), (Some(author), "PHX")] {
        let listed = store.list(viewer, market, MAX_LIMIT).await.unwrap();
        assert!(listed.iter().any(|poll| poll.id == id));
    }
    store.vote(author, id, Answer::Buy, now).await.unwrap();
    store.vote(author, id, Answer::Counter, now).await.unwrap();
    store
        .set_reason(author, id, "Offer less.", now)
        .await
        .unwrap();
    let poll = store.get(Some(author), id).await.unwrap();
    assert_eq!((poll.counts.buy, poll.counts.counter), (0, 1));
    assert_eq!(poll.mine, Some(Answer::Counter));
    assert_eq!(poll.my_reason, "Offer less.");
    assert_eq!(poll.reasons.len(), 1);
    assert!(matches!(
        store.vote(author, id, Answer::Buy, record.closes).await,
        Err(Error::Closed)
    ));

    store.unvote(author, id, now).await.unwrap();
    assert!(matches!(
        store.set_reason(author, id, "Late.", now).await,
        Err(Error::NoVote)
    ));
    assert!(matches!(
        store.delete(stranger, id).await,
        Err(Error::NotFound)
    ));
    store.delete(author, id).await.unwrap();
    assert!(matches!(store.get(None, id).await, Err(Error::NotFound)));
}
