#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::{TimeDelta, Utc};
use rt_articles::*;
use uuid::Uuid;

#[tokio::test]
async fn every_article_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresArticleStore::new(database.pool.clone());
    let id = Uuid::new_v4();
    let since = Utc::now() - TimeDelta::minutes(5);
    let body = vec![Section {
        layout: LAYOUT_STACK.into(),
        parts: vec![Block::text("Words.")],
    }];
    let article = Article {
        id,
        source_url: format!("https://example.test/{id}"),
        source_outlet: "Test Wire".into(),
        topic: "Market".into(),
        headline: "Phoenix rents rise".into(),
        dek: "A fourth month.".into(),
        body: body.clone(),
        status: Status::PendingReview,
        published_at: Utc::now(),
        ..Article::default()
    };

    assert!(!store.exists(&article.source_url).await.unwrap());
    store.insert(&article).await.unwrap();
    store.insert(&article).await.unwrap();
    assert!(store.exists(&article.source_url).await.unwrap());

    let pending = store
        .list_by_status(Status::PendingReview, 100)
        .await
        .unwrap();
    assert!(pending.iter().any(|found| found.id == id));
    let found = store.get(id).await.unwrap().expect("article");
    assert_eq!(found.body, body);
    assert!(store.get_published(id).await.unwrap().is_none());

    let edit = ArticleEdit {
        topic: "Rates".into(),
        headline: "Rates hold".into(),
        dek: "Again.".into(),
        body,
    };
    let author = EditAuthor {
        clerk_user_id: "user_test".into(),
        via: EditChannel::Claude,
    };
    assert!(
        store
            .update_content(Uuid::new_v4(), &edit, &author)
            .await
            .unwrap()
            .is_none()
    );
    let updated = store
        .update_content(id, &edit, &author)
        .await
        .unwrap()
        .expect("updated article");
    assert_eq!(updated.headline, "Rates hold");

    let revisions = store.list_revisions(id, 10).await.unwrap();
    assert_eq!(revisions.len(), 1);
    assert_eq!(revisions[0].content.headline, "Phoenix rents rise");
    let revision = store
        .get_revision(id, revisions[0].id)
        .await
        .unwrap()
        .expect("revision");
    assert_eq!(revision.edited_via, EditChannel::Claude);

    assert!(store.set_status(id, Status::Published).await.unwrap());
    assert!(store.get_published(id).await.unwrap().is_some());
    let listed = store.list_for_sitemap(10_000).await.unwrap();
    let story = listed.iter().find(|story| story.id == id).expect("story");
    assert_eq!(story.headline, "Rates hold");
    assert!(story.updated_at >= revision.saved_at);
    let published = store.list_published(100).await.unwrap();
    assert!(published.iter().any(|found| found.id == id));

    let unemailed = store.unemailed(since, 100).await.unwrap();
    assert!(unemailed.iter().any(|found| found.id == id));
    store.mark_emailed(&[id]).await.unwrap();
    let unemailed = store.unemailed(since, 100).await.unwrap();
    assert!(!unemailed.iter().any(|found| found.id == id));
}
