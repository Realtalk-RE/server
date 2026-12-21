pub(crate) mod house;

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Utc};
use rt_core::accounts::Viewer;
use uuid::Uuid;

use crate::domain::{
    Ad, AdError, AdStatus, Dashboard, EventKind, MAX_ACCOUNT_ADS, MAX_PENDING_ADS, NewAd,
    PRICE_CENTS_PER_VIEW, Topic, validate_ad_input, validate_top_up_amount,
};

#[async_trait]
pub trait Store: Send + Sync {
    async fn create_ad(&self, ad: &Ad) -> Result<(), AdError>;
    async fn ads_for_account(&self, account_id: Uuid, limit: i64) -> Result<Vec<Ad>, AdError>;
    async fn balance_cents(&self, account_id: Uuid) -> Result<i64, AdError>;
    async fn change_own_status(
        &self,
        account_id: Uuid,
        ad_id: Uuid,
        from: &[AdStatus],
        to: AdStatus,
    ) -> Result<bool, AdError>;
    async fn pending_ads(&self, actor: Uuid, limit: i64) -> Result<Vec<Ad>, AdError>;
    async fn review(&self, actor: Uuid, ad_id: Uuid, to: AdStatus) -> Result<bool, AdError>;
    async fn serve_ad(
        &self,
        topic: Topic,
        price_cents_per_view: i64,
    ) -> Result<Option<Ad>, AdError>;
    async fn record_event(
        &self,
        event_id: Uuid,
        ad_id: Uuid,
        kind: EventKind,
    ) -> Result<(), AdError>;
    async fn active_ad_url(&self, ad_id: Uuid) -> Result<String, AdError>;
    async fn credit_top_up(
        &self,
        top_up_id: Uuid,
        account_id: Uuid,
        stripe_session_id: &str,
        amount_cents: i64,
    ) -> Result<(), AdError>;
}

#[async_trait]
pub trait TopUpCheckout: Send + Sync {
    async fn start_ad_top_up(
        &self,
        account_id: Uuid,
        amount_cents: i64,
        return_base_url: &str,
        idempotency_key: &str,
    ) -> anyhow::Result<String>;
}

#[async_trait]
pub trait ReviewerCheck: Send + Sync {
    async fn allowed(&self, viewer: &Viewer) -> bool;
}

#[async_trait]
pub trait UseCases: Send + Sync {
    async fn create_ad(&self, account_id: Uuid, input: NewAd) -> Result<Ad, AdError>;
    async fn dashboard(&self, account_id: Uuid) -> Result<Dashboard, AdError>;
    async fn change_status(&self, account_id: Uuid, ad_id: Uuid, to: &str) -> Result<(), AdError>;
    async fn start_top_up(
        &self,
        account_id: Uuid,
        amount_cents: i64,
        return_base_url: &str,
    ) -> Result<String, AdError>;
    async fn pending(&self, actor: Uuid) -> Result<Vec<Ad>, AdError>;
    async fn review(&self, actor: Uuid, ad_id: Uuid, decision: &str) -> Result<(), AdError>;
    async fn serve(&self, topic: Topic) -> Result<Option<Ad>, AdError>;
    async fn click(&self, ad_id: Uuid) -> Result<String, AdError>;
}

pub struct AdService {
    store: Arc<dyn Store>,
    checkout: Arc<dyn TopUpCheckout>,
    now: Box<dyn Fn() -> DateTime<Utc> + Send + Sync>,
    new_id: Box<dyn Fn() -> Uuid + Send + Sync>,
}

impl AdService {
    pub fn new(store: Arc<dyn Store>, checkout: Arc<dyn TopUpCheckout>) -> Self {
        Self {
            store,
            checkout,
            now: Box::new(Utc::now),
            new_id: Box::new(Uuid::new_v4),
        }
    }

    pub async fn credit_top_up(
        &self,
        account_id: Uuid,
        stripe_session_id: &str,
        amount_cents: i64,
    ) -> Result<(), AdError> {
        if amount_cents <= 0 || stripe_session_id.is_empty() {
            return Err(AdError::InvalidTopUp(
                "amount and session are required".into(),
            ));
        }
        self.store
            .credit_top_up((self.new_id)(), account_id, stripe_session_id, amount_cents)
            .await
    }
}

#[async_trait]
impl UseCases for AdService {
    async fn create_ad(&self, account_id: Uuid, input: NewAd) -> Result<Ad, AdError> {
        let cleaned = validate_ad_input(&input)?;
        let ad = Ad {
            id: (self.new_id)(),
            account_id,
            headline: cleaned.headline,
            body: cleaned.body,
            cta: cleaned.cta,
            url: cleaned.url,
            topic: cleaned.topic,
            status: AdStatus::Pending,
            created_at: (self.now)(),
            views: 0,
            clicks: 0,
        };
        self.store
            .create_ad(&ad)
            .await
            .map_err(|error| error.context("create ad"))?;
        Ok(ad)
    }

    async fn dashboard(&self, account_id: Uuid) -> Result<Dashboard, AdError> {
        let ads = self
            .store
            .ads_for_account(account_id, MAX_ACCOUNT_ADS)
            .await
            .map_err(|error| error.context("list ads"))?;
        let balance_cents = self
            .store
            .balance_cents(account_id)
            .await
            .map_err(|error| error.context("read ad balance"))?;
        Ok(Dashboard { ads, balance_cents })
    }

    async fn change_status(&self, account_id: Uuid, ad_id: Uuid, to: &str) -> Result<(), AdError> {
        let (from, to) = match AdStatus::parse(to) {
            Some(AdStatus::Paused) => (AdStatus::Active, AdStatus::Paused),
            Some(AdStatus::Active) => (AdStatus::Paused, AdStatus::Active),
            _ => {
                return Err(AdError::InvalidStatus(
                    "ads can only be paused or resumed".into(),
                ));
            }
        };
        let changed = self
            .store
            .change_own_status(account_id, ad_id, &[from], to)
            .await
            .map_err(|error| error.context("change ad status"))?;
        changed.then_some(()).ok_or(AdError::NotFound)
    }

    async fn start_top_up(
        &self,
        account_id: Uuid,
        amount_cents: i64,
        return_base_url: &str,
    ) -> Result<String, AdError> {
        validate_top_up_amount(amount_cents)?;
        Ok(self
            .checkout
            .start_ad_top_up(
                account_id,
                amount_cents,
                return_base_url,
                &(self.new_id)().to_string(),
            )
            .await?)
    }

    async fn pending(&self, actor: Uuid) -> Result<Vec<Ad>, AdError> {
        self.store.pending_ads(actor, MAX_PENDING_ADS).await
    }

    async fn review(&self, actor: Uuid, ad_id: Uuid, decision: &str) -> Result<(), AdError> {
        let target = match decision {
            "approve" => AdStatus::Active,
            "reject" => AdStatus::Rejected,
            _ => {
                return Err(AdError::InvalidStatus(
                    "decision must be approve or reject".into(),
                ));
            }
        };
        let changed = self
            .store
            .review(actor, ad_id, target)
            .await
            .map_err(|error| error.context("review ad"))?;
        changed.then_some(()).ok_or(AdError::NotFound)
    }

    async fn serve(&self, topic: Topic) -> Result<Option<Ad>, AdError> {
        let Some(ad) = self.store.serve_ad(topic, PRICE_CENTS_PER_VIEW).await? else {
            return Ok(None);
        };
        self.store
            .record_event((self.new_id)(), ad.id, EventKind::Impression)
            .await
            .map_err(|error| error.context("record impression"))?;
        Ok(Some(ad))
    }

    async fn click(&self, ad_id: Uuid) -> Result<String, AdError> {
        let target = self.store.active_ad_url(ad_id).await?;
        self.store
            .record_event((self.new_id)(), ad_id, EventKind::Click)
            .await
            .map_err(|error| error.context("record click"))?;
        Ok(target)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct StubStore {
        created: Mutex<Vec<Ad>>,
        served: Option<Ad>,
        events: Mutex<Vec<(Uuid, EventKind)>>,
        active_url: Option<String>,
        change_result: bool,
        change_from: Mutex<Vec<AdStatus>>,
        review_to: Mutex<Option<AdStatus>>,
        review_result: bool,
        credited: Mutex<Vec<i64>>,
        event_fails: bool,
    }

    #[async_trait]
    impl Store for StubStore {
        async fn create_ad(&self, ad: &Ad) -> Result<(), AdError> {
            self.created.lock().unwrap().push(ad.clone());
            Ok(())
        }

        async fn ads_for_account(&self, _: Uuid, _: i64) -> Result<Vec<Ad>, AdError> {
            Ok(self.created.lock().unwrap().clone())
        }

        async fn balance_cents(&self, _: Uuid) -> Result<i64, AdError> {
            Ok(4200)
        }

        async fn change_own_status(
            &self,
            _: Uuid,
            _: Uuid,
            from: &[AdStatus],
            _: AdStatus,
        ) -> Result<bool, AdError> {
            *self.change_from.lock().unwrap() = from.to_vec();
            Ok(self.change_result)
        }

        async fn pending_ads(&self, _: Uuid, _: i64) -> Result<Vec<Ad>, AdError> {
            Ok(vec![])
        }

        async fn review(&self, _: Uuid, _: Uuid, to: AdStatus) -> Result<bool, AdError> {
            *self.review_to.lock().unwrap() = Some(to);
            Ok(self.review_result)
        }

        async fn serve_ad(&self, _: Topic, _: i64) -> Result<Option<Ad>, AdError> {
            Ok(self.served.clone())
        }

        async fn record_event(&self, _: Uuid, ad_id: Uuid, kind: EventKind) -> Result<(), AdError> {
            if self.event_fails {
                return Err(anyhow::anyhow!("database down").into());
            }
            self.events.lock().unwrap().push((ad_id, kind));
            Ok(())
        }

        async fn active_ad_url(&self, _: Uuid) -> Result<String, AdError> {
            self.active_url.clone().ok_or(AdError::NotFound)
        }

        async fn credit_top_up(
            &self,
            _: Uuid,
            _: Uuid,
            _: &str,
            amount_cents: i64,
        ) -> Result<(), AdError> {
            self.credited.lock().unwrap().push(amount_cents);
            Ok(())
        }
    }

    #[derive(Default)]
    struct StubCheckout {
        calls: Mutex<Vec<(i64, String)>>,
    }

    #[async_trait]
    impl TopUpCheckout for StubCheckout {
        async fn start_ad_top_up(
            &self,
            _: Uuid,
            amount_cents: i64,
            _: &str,
            idempotency_key: &str,
        ) -> anyhow::Result<String> {
            self.calls
                .lock()
                .unwrap()
                .push((amount_cents, idempotency_key.to_string()));
            Ok("https://checkout.stripe.test/session".into())
        }
    }

    fn service(store: StubStore) -> (AdService, Arc<StubStore>, Arc<StubCheckout>) {
        let store = Arc::new(store);
        let checkout = Arc::new(StubCheckout::default());
        (
            AdService::new(store.clone(), checkout.clone()),
            store,
            checkout,
        )
    }

    fn ad() -> Ad {
        Ad {
            id: Uuid::new_v4(),
            account_id: Uuid::new_v4(),
            headline: "h".into(),
            body: "b".into(),
            cta: "c".into(),
            url: "https://example.com".into(),
            topic: Topic::News,
            status: AdStatus::Active,
            created_at: Utc::now(),
            views: 0,
            clicks: 0,
        }
    }

    #[tokio::test]
    async fn new_ads_start_pending() {
        let (service, store, _) = service(StubStore::default());
        let account = Uuid::new_v4();
        let input = NewAd {
            headline: "  padded  ".into(),
            body: "b".into(),
            cta: "c".into(),
            url: "https://example.com".into(),
            topic: "news".into(),
        };
        let created = service.create_ad(account, input).await.unwrap();
        assert_eq!(created.status, AdStatus::Pending);
        assert_eq!(created.account_id, account);
        assert_eq!(created.headline, "padded");
        assert_eq!(store.created.lock().unwrap().len(), 1);
    }

    #[tokio::test]
    async fn only_offered_top_up_amounts_reach_checkout() {
        for (amount, offered) in [
            (2500, true),
            (25000, true),
            (0, false),
            (-2500, false),
            (3000, false),
            (1_000_000, false),
        ] {
            let (service, _, checkout) = service(StubStore::default());
            let result = service
                .start_top_up(Uuid::new_v4(), amount, "https://realtalk.test")
                .await;
            assert_eq!(result.is_ok(), offered, "{amount}");
            let calls = checkout.calls.lock().unwrap();
            assert_eq!(calls.len(), usize::from(offered));
            assert!(calls.iter().all(|call| !call.1.is_empty()));
        }
    }

    #[tokio::test]
    async fn advertisers_can_only_pause_or_resume() {
        for (to, changed, from) in [
            ("paused", true, vec![AdStatus::Active]),
            ("active", true, vec![AdStatus::Paused]),
            ("paused", false, vec![AdStatus::Active]),
            ("pending", false, vec![]),
            ("rejected", false, vec![]),
        ] {
            let (service, store, _) = service(StubStore {
                change_result: changed,
                ..Default::default()
            });
            let result = service
                .change_status(Uuid::new_v4(), Uuid::new_v4(), to)
                .await;
            match result {
                Ok(()) => assert!(changed),
                Err(AdError::NotFound) => assert!(!changed && !from.is_empty()),
                Err(AdError::InvalidStatus(_)) => assert!(from.is_empty()),
                Err(other) => panic!("{other}"),
            }
            assert_eq!(*store.change_from.lock().unwrap(), from);
        }
    }

    #[tokio::test]
    async fn review_maps_decisions() {
        for (decision, target) in [
            ("approve", Some(AdStatus::Active)),
            ("reject", Some(AdStatus::Rejected)),
            ("maybe", None),
        ] {
            let (service, store, _) = service(StubStore {
                review_result: true,
                ..Default::default()
            });
            let result = service
                .review(Uuid::new_v4(), Uuid::new_v4(), decision)
                .await;
            assert_eq!(result.is_ok(), target.is_some());
            assert_eq!(*store.review_to.lock().unwrap(), target);
        }
        let (service, _, _) = service(StubStore::default());
        let missing = service
            .review(Uuid::new_v4(), Uuid::new_v4(), "approve")
            .await;
        assert!(matches!(missing, Err(AdError::NotFound)));
    }

    #[tokio::test]
    async fn serving_records_one_impression_or_nothing() {
        let served = ad();
        let (service_with_ad, store, _) = service(StubStore {
            served: Some(served.clone()),
            ..Default::default()
        });
        assert!(service_with_ad.serve(Topic::News).await.unwrap().is_some());
        assert_eq!(
            *store.events.lock().unwrap(),
            vec![(served.id, EventKind::Impression)]
        );

        let (empty, store, _) = service(StubStore::default());
        assert!(empty.serve(Topic::News).await.unwrap().is_none());
        assert!(store.events.lock().unwrap().is_empty());

        let (failing, _, _) = service(StubStore {
            served: Some(ad()),
            event_fails: true,
            ..Default::default()
        });
        assert!(failing.serve(Topic::News).await.is_err());
    }

    #[tokio::test]
    async fn clicks_record_then_return_the_link() {
        let (active, store, _) = service(StubStore {
            active_url: Some("https://example.com/austin".into()),
            ..Default::default()
        });
        assert_eq!(
            active.click(Uuid::new_v4()).await.unwrap(),
            "https://example.com/austin"
        );
        assert_eq!(store.events.lock().unwrap()[0].1, EventKind::Click);

        let (inactive, store, _) = service(StubStore::default());
        let result = inactive.click(Uuid::new_v4()).await;
        assert!(matches!(result, Err(AdError::NotFound)));
        assert!(store.events.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn crediting_rejects_empty_input() {
        let (service, store, _) = service(StubStore::default());
        let account = Uuid::new_v4();
        assert!(service.credit_top_up(account, "", 2500).await.is_err());
        assert!(service.credit_top_up(account, "cs_1", 0).await.is_err());
        service.credit_top_up(account, "cs_1", 2500).await.unwrap();
        assert_eq!(*store.credited.lock().unwrap(), vec![2500]);
    }
}
