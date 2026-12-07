use std::sync::{Arc, PoisonError, RwLock};
use std::time::Duration;

use super::crime::CrimeStore;
use super::flood::FloodStore;
use super::{CrimeSource, FloodSource, RentSource, SchoolDirectory};
use crate::domain::{
    LAYER_DEFS, Layer, LayerData, Market, ZipPoint, build_indexes, build_layer, field_around,
    school_layer,
};

const LAYER_REFRESH: Duration = Duration::from_secs(12 * 60 * 60);
const LAYER_RETRY_AFTER: Duration = Duration::from_secs(15 * 60);

pub struct LayerService {
    zips: Vec<ZipPoint>,
    rents: Arc<dyn RentSource>,
    values: Arc<dyn RentSource>,
    schools: Arc<dyn SchoolDirectory>,
    pub(super) flood: Option<FloodStore>,
    pub(super) crime: Option<Arc<CrimeStore>>,
    data: RwLock<LayerData>,
}

impl LayerService {
    pub fn new(
        zips: Vec<ZipPoint>,
        rents: Arc<dyn RentSource>,
        values: Arc<dyn RentSource>,
        schools: Arc<dyn SchoolDirectory>,
    ) -> Self {
        Self {
            zips,
            rents,
            values,
            schools,
            flood: None,
            crime: None,
            data: RwLock::default(),
        }
    }

    pub fn with_flood(mut self, source: Arc<dyn FloodSource>) -> Self {
        self.flood = Some(FloodStore::new(source));
        self
    }

    pub fn with_crime(mut self, source: Arc<dyn CrimeSource>) -> Self {
        self.crime = Some(Arc::new(CrimeStore::new(source)));
        self
    }

    pub async fn run(self: Arc<Self>) {
        loop {
            let wait = match self.refresh().await {
                Ok(()) => LAYER_REFRESH,
                Err(error) => {
                    tracing::error!(%error, "Refresh map layers");
                    LAYER_RETRY_AFTER
                }
            };
            tokio::time::sleep(wait).await;
        }
    }

    pub async fn refresh(&self) -> anyhow::Result<()> {
        let rents = self.rents.metro_rents().await;
        let values = self.values.metro_rents().await;
        let mut failures = Vec::new();
        let mut data = self.data.write().unwrap_or_else(PoisonError::into_inner);
        match rents {
            Ok(rents) => data.rents = Arc::new(rents),
            Err(error) => failures.push(format!("{error:#}")),
        }
        match values {
            Ok(values) => data.values = Arc::new(values),
            Err(error) => failures.push(format!("{error:#}")),
        }
        data.index = Arc::new(build_indexes(&self.zips, &data));
        anyhow::ensure!(failures.is_empty(), "{}", failures.join("\n"));
        Ok(())
    }

    fn snapshot(&self) -> LayerData {
        self.data
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }

    pub fn layers(&self, market: Market) -> Vec<Layer> {
        let data = self.snapshot();
        LAYER_DEFS
            .into_iter()
            .filter_map(|def| build_layer(def, def.series(&data), &self.zips, market))
            .collect()
    }

    pub fn layers_in(&self, latitude: f64, longitude: f64, span: f64, grid: usize) -> Vec<Layer> {
        let data = self.snapshot();
        LAYER_DEFS
            .into_iter()
            .filter_map(|def| {
                let index = data.index.get(&def)?;
                field_around(def, index, latitude, longitude, span, grid)
            })
            .collect()
    }

    pub fn school_layer(
        &self,
        latitude: f64,
        longitude: f64,
        span: f64,
        grid: usize,
    ) -> Option<Layer> {
        school_layer(
            self.schools.school_points(),
            latitude,
            longitude,
            span,
            grid,
        )
    }
}
