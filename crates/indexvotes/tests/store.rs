#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::Utc;
use rt_indexvotes::*;

#[tokio::test]
async fn every_index_vote_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresIndexVoteStore::new(database.pool.clone());
    let actor = support::account(&database.pool).await;
    for answer in [Answer::Buy, Answer::Rent] {
        store
            .vote(actor, Scope::Phoenix, answer, Utc::now())
            .await
            .unwrap();
    }

    let mine = store.tallies(Some(actor)).await.unwrap();
    assert_eq!(mine[&Scope::Phoenix].mine, Some(Answer::Rent));
    assert!(mine[&Scope::Phoenix].rent >= 1);
    let anonymous = store.tallies(None).await.unwrap();
    assert_eq!(anonymous[&Scope::Phoenix].mine, None);

    store.unvote(actor, Scope::Phoenix).await.unwrap();
    let after = store.tallies(Some(actor)).await.unwrap();
    assert_eq!(
        after.get(&Scope::Phoenix).and_then(|tally| tally.mine),
        None
    );
}
