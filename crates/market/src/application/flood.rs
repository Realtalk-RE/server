use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use super::{FloodSource, LayerService};
use crate::domain::{
    FLOOD_MAX_SPAN, Layer, METERS_PER_DEGREE_LAT, flood_layer, meters_per_degree_lon,
};

const FLOOD_CACHE_TTL: Duration = Duration::from_secs(6 * 60 * 60);
const FLOOD_CACHE_MAX: usize = 256;

pub(super) struct FloodStore {
    source: Arc<dyn FloodSource>,
    entries: Mutex<HashMap<String, (Layer, Instant)>>,
}

impl FloodStore {
    pub(super) fn new(source: Arc<dyn FloodSource>) -> Self {
        Self {
            source,
            entries: Mutex::default(),
        }
    }
}

impl LayerService {
    pub async fn flood_layer(
        &self,
        latitude: f64,
        longitude: f64,
        span: f64,
        grid: usize,
        wait: Duration,
    ) -> Option<Layer> {
        let store = self.flood.as_ref().filter(|_| span <= FLOOD_MAX_SPAN)?;
        let key = format!("{latitude:.4},{longitude:.4},{span:.0},{grid}");
        let cached = store
            .entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .get(&key)
            .filter(|(_, at)| at.elapsed() < FLOOD_CACHE_TTL)
            .map(|(layer, _)| layer.clone());
        if cached.is_some() {
            return cached;
        }

        let half_lon = span * 0.55 / meters_per_degree_lon(latitude);
        let half_lat = span * 0.55 / METERS_PER_DEGREE_LAT;
        let request = store.source.zones(
            longitude - half_lon,
            latitude - half_lat,
            longitude + half_lon,
            latitude + half_lat,
        );
        let zones = match tokio::time::timeout(wait, request).await {
            Ok(Ok(zones)) => zones,
            Ok(Err(error)) => {
                tracing::error!(error = %format!("{error:#}"), "Flood zones");
                return None;
            }
            Err(error) => {
                tracing::error!(%error, "Flood zones");
                return None;
            }
        };
        let layer = flood_layer(&zones, latitude, longitude, span, grid);
        let mut entries = store.entries.lock().unwrap_or_else(PoisonError::into_inner);
        if entries.len() >= FLOOD_CACHE_MAX {
            entries.clear();
        }
        entries.insert(key, (layer.clone(), Instant::now()));
        Some(layer)
    }
}
