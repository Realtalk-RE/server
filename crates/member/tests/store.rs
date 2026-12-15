#[path = "../../core/tests/support/mod.rs"]
mod support;

use rt_member::*;

#[tokio::test]
async fn every_member_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresMemberStore::new(database.pool.clone());
    let actor = support::account(&database.pool).await;
    assert_eq!(store.read(actor).await.unwrap(), Answers::default());

    let answers = Answers {
        role: "investor".into(),
        strategies: vec!["brrrr".into(), "flip".into()],
        market_ids: vec!["austin-tx".into()],
    };
    store.write(actor, &answers).await.unwrap();
    assert_eq!(store.read(actor).await.unwrap(), answers);

    let changed = Answers {
        role: "agent".into(),
        ..Answers::default()
    };
    store.write(actor, &changed).await.unwrap();
    assert_eq!(store.read(actor).await.unwrap(), changed);

    let stranger = support::account(&database.pool).await;
    assert_eq!(store.read(stranger).await.unwrap(), Answers::default());
}
