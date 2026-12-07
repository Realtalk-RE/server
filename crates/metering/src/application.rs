use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, NaiveDate, Utc};
use rt_core::accounts::Viewer;
use uuid::Uuid;

use crate::domain::{Kind, MAX_ITEM_BYTES, MeterError, MeterResult, period};

#[async_trait]
pub trait Store: Send + Sync {
    async fn record(
        &self,
        account_id: Uuid,
        kind: Kind,
        item: &str,
        period: NaiveDate,
        limit: i64,
        id: Uuid,
    ) -> anyhow::Result<(bool, i64)>;
}

#[async_trait]
pub trait MembershipChecker: Send + Sync {
    async fn is_member(&self, viewer: &Viewer, account_id: Uuid) -> anyhow::Result<bool>;
}

#[async_trait]
pub trait EditorCheck: Send + Sync {
    async fn allowed(&self, viewer: &Viewer) -> bool;
}

struct EditorsOrMembers {
    editors: Arc<dyn EditorCheck>,
    members: Arc<dyn MembershipChecker>,
}

#[async_trait]
impl MembershipChecker for EditorsOrMembers {
    async fn is_member(&self, viewer: &Viewer, account_id: Uuid) -> anyhow::Result<bool> {
        if self.editors.allowed(viewer).await {
            return Ok(true);
        }
        self.members.is_member(viewer, account_id).await
    }
}

pub fn editors_or_members(
    editors: Arc<dyn EditorCheck>,
    members: Arc<dyn MembershipChecker>,
) -> Arc<dyn MembershipChecker> {
    Arc::new(EditorsOrMembers { editors, members })
}

pub struct MeterService {
    store: Arc<dyn Store>,
    members: Arc<dyn MembershipChecker>,
    now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    new_id: Box<dyn Fn() -> Uuid + Send + Sync>,
}

impl MeterService {
    pub fn new(store: Arc<dyn Store>, members: Arc<dyn MembershipChecker>) -> Self {
        Self {
            store,
            members,
            now: Box::new(Utc::now),
            new_id: Box::new(Uuid::new_v4),
        }
    }

    pub async fn use_meter(
        &self,
        viewer: &Viewer,
        account_id: Uuid,
        kind: &str,
        item: &str,
    ) -> Result<MeterResult, MeterError> {
        let kind = Kind::parse(kind)
            .filter(|_| !item.is_empty() && item.len() <= MAX_ITEM_BYTES)
            .ok_or(MeterError::InvalidUse)?;
        let limit = kind.monthly_limit();

        let member = self
            .members
            .is_member(viewer, account_id)
            .await
            .map_err(|error| anyhow::anyhow!("check membership: {error}"))?;
        if member {
            return Ok(MeterResult {
                allowed: true,
                member: true,
                used: 0,
                limit,
            });
        }

        let (allowed, used) = self
            .store
            .record(
                account_id,
                kind,
                item,
                period((self.now)()),
                limit,
                (self.new_id)(),
            )
            .await?;
        Ok(MeterResult {
            allowed,
            member: false,
            used,
            limit,
        })
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::collections::{HashMap, HashSet};
    use std::sync::Mutex;

    use chrono::TimeZone;

    use super::*;

    type Uses = HashMap<(Uuid, Kind, NaiveDate), HashSet<String>>;

    #[derive(Default)]
    pub(crate) struct MemoryStore {
        uses: Mutex<Uses>,
    }

    #[async_trait]
    impl Store for MemoryStore {
        async fn record(
            &self,
            account_id: Uuid,
            kind: Kind,
            item: &str,
            period: NaiveDate,
            limit: i64,
            _: Uuid,
        ) -> anyhow::Result<(bool, i64)> {
            let mut uses = self.uses.lock().unwrap();
            let items = uses.entry((account_id, kind, period)).or_default();
            if items.contains(item) {
                return Ok((true, items.len() as i64));
            }
            if items.len() as i64 >= limit {
                return Ok((false, items.len() as i64));
            }
            items.insert(item.to_string());
            Ok((true, items.len() as i64))
        }
    }

    pub(crate) struct Membership(pub(crate) bool);

    #[async_trait]
    impl MembershipChecker for Membership {
        async fn is_member(&self, _: &Viewer, _: Uuid) -> anyhow::Result<bool> {
            Ok(self.0)
        }
    }

    struct Editor(bool);

    #[async_trait]
    impl EditorCheck for Editor {
        async fn allowed(&self, _: &Viewer) -> bool {
            self.0
        }
    }

    fn service_at(
        store: Arc<MemoryStore>,
        members: Arc<dyn MembershipChecker>,
        year: i32,
        month: u32,
        day: u32,
    ) -> MeterService {
        let mut service = MeterService::new(store, members);
        service.now = Box::new(move || Utc.with_ymd_and_hms(year, month, day, 12, 0, 0).unwrap());
        service
    }

    fn free(store: Arc<MemoryStore>) -> MeterService {
        service_at(store, Arc::new(Membership(false)), 2026, 11, 12)
    }

    async fn use_new(service: &MeterService, account: Uuid, kind: &str) -> MeterResult {
        service
            .use_meter(
                &Viewer::default(),
                account,
                kind,
                &Uuid::new_v4().to_string(),
            )
            .await
            .unwrap()
    }

    #[tokio::test]
    async fn sixth_article_is_gated() {
        let service = free(Arc::default());
        let account = Uuid::new_v4();
        for used in 1..=5 {
            let result = use_new(&service, account, "article").await;
            assert!(result.allowed);
            assert_eq!(result.used, used);
        }
        let result = use_new(&service, account, "article").await;
        assert!(!result.allowed);
        assert_eq!(result.limit, 5);
    }

    #[tokio::test]
    async fn rereading_does_not_count_twice() {
        let service = free(Arc::default());
        let account = Uuid::new_v4();
        for _ in 0..3 {
            let result = service
                .use_meter(&Viewer::default(), account, "article", "same")
                .await
                .unwrap();
            assert!(result.allowed);
            assert_eq!(result.used, 1);
        }
    }

    #[tokio::test]
    async fn fifth_calculator_run_is_gated() {
        let service = free(Arc::default());
        let account = Uuid::new_v4();
        for _ in 0..4 {
            assert!(use_new(&service, account, "calculator").await.allowed);
        }
        assert!(!use_new(&service, account, "calculator").await.allowed);
        assert!(use_new(&service, account, "article").await.allowed);
    }

    #[tokio::test]
    async fn members_and_editors_are_never_counted() {
        let editors = editors_or_members(Arc::new(Editor(true)), Arc::new(Membership(false)));
        for members in [Arc::new(Membership(true)), editors] {
            let store = Arc::new(MemoryStore::default());
            let service = service_at(store.clone(), members, 2026, 11, 12);
            let account = Uuid::new_v4();
            for _ in 0..8 {
                let result = use_new(&service, account, "article").await;
                assert!(result.allowed && result.member);
            }
            assert!(store.uses.lock().unwrap().is_empty());
        }
    }

    #[tokio::test]
    async fn non_editors_without_membership_stay_gated() {
        let members = editors_or_members(Arc::new(Editor(false)), Arc::new(Membership(false)));
        let service = service_at(Arc::default(), members, 2026, 11, 12);
        let account = Uuid::new_v4();
        for _ in 0..5 {
            use_new(&service, account, "article").await;
        }
        let last = use_new(&service, account, "article").await;
        assert!(!last.allowed && !last.member);
    }

    #[tokio::test]
    async fn counts_reset_each_month() {
        let store = Arc::new(MemoryStore::default());
        let november = service_at(store.clone(), Arc::new(Membership(false)), 2026, 11, 30);
        let account = Uuid::new_v4();
        for _ in 0..5 {
            use_new(&november, account, "article").await;
        }
        let december = service_at(store, Arc::new(Membership(false)), 2026, 12, 1);
        let result = use_new(&december, account, "article").await;
        assert!(result.allowed);
        assert_eq!(result.used, 1);
    }

    #[tokio::test]
    async fn invalid_uses_are_rejected() {
        let service = free(Arc::default());
        let long = "x".repeat(256);
        for (kind, item) in [("video", "x"), ("article", ""), ("article", long.as_str())] {
            let error = service
                .use_meter(&Viewer::default(), Uuid::new_v4(), kind, item)
                .await
                .unwrap_err();
            assert!(matches!(error, MeterError::InvalidUse), "{kind}");
        }
    }
}
