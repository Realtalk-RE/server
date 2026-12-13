#[path = "../../core/tests/support/mod.rs"]
mod support;

use chrono::Utc;
use rt_squad::*;
use uuid::Uuid;

fn lender(id: Uuid, name: &str) -> Pro {
    Pro {
        id,
        role: "lender".into(),
        name: name.into(),
        market: "PHX".into(),
    }
}

#[tokio::test]
async fn every_squad_query_runs() {
    let Some(database) = support::database().await else {
        return;
    };
    let store = PostgresSquadStore::new(database.pool.clone());
    let owner = support::member(&database.pool).await;
    let dana = support::member(&database.pool).await;
    let stranger = support::member(&database.pool).await;
    let no_profile = support::account(&database.pool).await;
    let now = Utc::now();

    assert!(matches!(
        store
            .save_pro(no_profile, &lender(no_profile, "Nobody Here"), now)
            .await,
        Err(Error::ProfileMissing)
    ));
    store
        .save_pro(dana, &lender(dana, "Dana 50% Ruiz"), now)
        .await
        .unwrap();
    store
        .save_pro(dana, &lender(dana, "Dana Ruiz"), now)
        .await
        .unwrap();
    assert_eq!(store.pro(dana).await.unwrap().unwrap().name, "Dana Ruiz");

    let search = Search {
        role: "lender".into(),
        words: "dana".into(),
        limit: 10,
    };
    let found = store.search(owner, &search).await.unwrap();
    assert!(
        found
            .iter()
            .any(|row| row.person.id == dana && row.invite.is_none())
    );
    assert!(
        store
            .search(dana, &search)
            .await
            .unwrap()
            .iter()
            .all(|row| row.person.id != dana)
    );
    let wildcard = Search {
        words: "%".into(),
        ..search.clone()
    };
    assert!(store.search(owner, &wildcard).await.unwrap().is_empty());

    let invite = Uuid::new_v4();
    store.invite(owner, invite, dana, now).await.unwrap();
    assert!(matches!(
        store.invite(owner, Uuid::new_v4(), dana, now).await,
        Err(Error::Duplicate)
    ));
    assert!(matches!(
        store.invite(owner, Uuid::new_v4(), stranger, now).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.invite(dana, Uuid::new_v4(), dana, now).await,
        Err(Error::Invalid(_))
    ));

    let found = store.search(owner, &search).await.unwrap();
    let row = found.iter().find(|row| row.person.id == dana).unwrap();
    assert_eq!(row.invite, Some((invite, Status::Pending)));

    let sent = store.squad(owner, 50).await.unwrap();
    assert_eq!((sent.sent.len(), sent.members.len()), (1, 0));
    assert_eq!(sent.sent[0].person.name, "Dana Ruiz");
    let inbox = store.squad(dana, 50).await.unwrap();
    assert_eq!(inbox.received.len(), 1);
    assert!(inbox.received[0].person.name.starts_with('@'));
    assert!(store.squad(stranger, 50).await.unwrap().received.is_empty());

    assert!(matches!(
        store.respond(owner, invite, Status::Accepted, now).await,
        Err(Error::NotFound)
    ));
    assert!(matches!(
        store.respond(stranger, invite, Status::Accepted, now).await,
        Err(Error::NotFound)
    ));
    store
        .respond(dana, invite, Status::Accepted, now)
        .await
        .unwrap();
    assert!(matches!(
        store.respond(dana, invite, Status::Declined, now).await,
        Err(Error::NotFound)
    ));

    let squad = store.squad(owner, 50).await.unwrap();
    assert_eq!((squad.sent.len(), squad.members.len()), (0, 1));
    assert!(squad.members[0].responded_at.is_some());
    assert_eq!(store.squad(dana, 50).await.unwrap().joined.len(), 1);

    assert!(matches!(
        store.remove_invite(stranger, invite).await,
        Err(Error::NotFound)
    ));
    store.remove_invite(dana, invite).await.unwrap();
    assert!(store.squad(owner, 50).await.unwrap().members.is_empty());

    let again = Uuid::new_v4();
    store.invite(owner, again, dana, now).await.unwrap();
    store
        .respond(dana, again, Status::Declined, now)
        .await
        .unwrap();
    assert!(store.squad(dana, 50).await.unwrap().received.is_empty());
    assert_eq!(
        store.squad(owner, 50).await.unwrap().sent[0].status,
        Status::Declined
    );

    store.remove_pro(dana).await.unwrap();
    assert!(store.pro(dana).await.unwrap().is_none());
    assert!(store.squad(owner, 50).await.unwrap().sent.is_empty());
}
