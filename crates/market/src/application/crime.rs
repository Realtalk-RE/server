use std::collections::HashMap;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use tokio::sync::{Semaphore, watch};

use super::{CrimeSource, LayerService};
use crate::domain::{CrimeAgency, Layer, PlacedValue, agencies_near, crime_layer, offset_meters};

const CRIME_WORKERS: usize = 8;
const CRIME_RATE_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const CRIME_MISS_TTL: Duration = Duration::from_secs(24 * 60 * 60);
const CRIME_AGENCY_TTL: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const CRIME_RETRY_AFTER: Duration = Duration::from_secs(5 * 60);
const CRIME_BACKGROUND: Duration = Duration::from_secs(2 * 60);

#[derive(Clone, Copy)]
struct CachedRate {
    value: Option<f64>,
    at: Instant,
}

#[derive(Default)]
struct State {
    agencies: Arc<Vec<CrimeAgency>>,
    loaded: bool,
    loading: bool,
    rates: HashMap<String, CachedRate>,
    inflight: HashMap<String, watch::Receiver<()>>,
}

impl State {
    fn fresh(&self, ori: &str) -> Option<CachedRate> {
        self.rates.get(ori).copied().filter(|rate| {
            let ttl = if rate.value.is_some() {
                CRIME_RATE_TTL
            } else {
                CRIME_MISS_TTL
            };
            rate.at.elapsed() < ttl
        })
    }
}

pub(super) struct CrimeStore {
    source: Arc<dyn CrimeSource>,
    slots: Semaphore,
    state: Mutex<State>,
}

impl CrimeStore {
    pub(super) fn new(source: Arc<dyn CrimeSource>) -> Self {
        Self {
            source,
            slots: Semaphore::new(CRIME_WORKERS),
            state: Mutex::default(),
        }
    }

    fn state(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    async fn load_agencies(&self) {
        {
            let mut state = self.state();
            if state.loading {
                return;
            }
            state.loading = true;
        }
        let result = self.source.agencies().await;
        let mut state = self.state();
        state.loading = false;
        match result {
            Ok(agencies) => {
                let count = agencies.len();
                state.agencies = Arc::new(agencies);
                state.loaded = true;
                tracing::info!(count, "Crime agencies loaded");
            }
            Err(error) => tracing::error!(error = %format!("{error:#}"), "Crime agencies"),
        }
    }

    fn fetch(self: &Arc<Self>, agency: CrimeAgency) -> watch::Receiver<()> {
        let mut state = self.state();
        if let Some(done) = state.inflight.get(&agency.ori) {
            return done.clone();
        }
        let (finished, done) = watch::channel(());
        state.inflight.insert(agency.ori.clone(), done.clone());
        drop(state);

        let store = Arc::clone(self);
        tokio::spawn(async move {
            let result = {
                let _slot = store.slots.acquire().await;
                tokio::time::timeout(CRIME_BACKGROUND, store.source.rate(&agency))
                    .await
                    .map_err(anyhow::Error::from)
                    .and_then(|result| result)
            };
            let mut state = store.state();
            match result {
                Ok(value) => {
                    let rate = CachedRate {
                        value,
                        at: Instant::now(),
                    };
                    state.rates.insert(agency.ori.clone(), rate);
                }
                Err(error) => {
                    tracing::warn!(ori = %agency.ori, error = %format!("{error:#}"), "Crime rate")
                }
            }
            state.inflight.remove(&agency.ori);
            drop(state);
            drop(finished);
        });
        done
    }
}

impl LayerService {
    pub async fn run_crime(self: Arc<Self>) {
        let Some(store) = self.crime.clone() else {
            return;
        };
        loop {
            store.load_agencies().await;
            let wait = if store.state().loaded {
                CRIME_AGENCY_TTL
            } else {
                CRIME_RETRY_AFTER
            };
            tokio::time::sleep(wait).await;
        }
    }

    pub async fn load_crime_agencies(&self) {
        if let Some(store) = &self.crime {
            store.load_agencies().await;
        }
    }

    pub async fn crime_layer(
        &self,
        latitude: f64,
        longitude: f64,
        span: f64,
        grid: usize,
        wait: Duration,
    ) -> (Option<Layer>, bool) {
        let Some(store) = &self.crime else {
            return (None, true);
        };
        let agencies = store.state().agencies.clone();
        let near = agencies_near(&agencies, latitude, longitude, span);
        if near.is_empty() {
            return (None, true);
        }

        let missing: Vec<CrimeAgency> = {
            let state = store.state();
            near.iter()
                .filter(|agency| state.fresh(&agency.ori).is_none())
                .cloned()
                .collect()
        };
        let pending: Vec<_> = missing
            .into_iter()
            .map(|agency| store.fetch(agency))
            .collect();
        let deadline = tokio::time::Instant::now() + wait;
        let mut complete = true;
        for mut done in pending {
            if tokio::time::timeout_at(deadline, done.changed())
                .await
                .is_err()
            {
                complete = false;
                break;
            }
        }

        let mut known = Vec::new();
        {
            let state = store.state();
            for agency in &near {
                let Some(rate) = state.fresh(&agency.ori) else {
                    complete = false;
                    continue;
                };
                let Some(value) = rate.value else {
                    continue;
                };
                let (dx, dy) =
                    offset_meters(latitude, longitude, agency.latitude, agency.longitude);
                known.push(PlacedValue {
                    x: dx + span / 2.0,
                    y: dy + span / 2.0,
                    value,
                });
            }
        }
        (crime_layer(&known, span, grid), complete)
    }
}
