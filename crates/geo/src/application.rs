use std::sync::Arc;

use async_trait::async_trait;

use crate::domain::{Coordinates, GeoError, Place, round_to_area, validate_coordinates};

#[async_trait]
pub trait PlaceSource: Send + Sync {
    async fn place_at(&self, at: Coordinates) -> anyhow::Result<Place>;
}

#[async_trait]
pub trait PlaceFinder: Send + Sync {
    async fn place_at(&self, at: Coordinates) -> Result<Place, GeoError>;
}

pub struct GeoService {
    source: Arc<dyn PlaceSource>,
}

impl GeoService {
    pub fn new(source: Arc<dyn PlaceSource>) -> Self {
        Self { source }
    }
}

#[async_trait]
impl PlaceFinder for GeoService {
    async fn place_at(&self, at: Coordinates) -> Result<Place, GeoError> {
        validate_coordinates(at)?;
        let place = self
            .source
            .place_at(round_to_area(at))
            .await
            .map_err(GeoError::Source)?;
        if place.city.is_empty() {
            return Err(GeoError::NoPlace);
        }
        Ok(place)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Mutex;

    use super::*;

    #[derive(Default)]
    struct FakeSource {
        place: Place,
        got: Mutex<Option<Coordinates>>,
    }

    #[async_trait]
    impl PlaceSource for FakeSource {
        async fn place_at(&self, at: Coordinates) -> anyhow::Result<Place> {
            *self.got.lock().unwrap() = Some(at);
            Ok(self.place.clone())
        }
    }

    fn at(latitude: f64, longitude: f64) -> Coordinates {
        Coordinates {
            latitude,
            longitude,
        }
    }

    #[tokio::test]
    async fn rejects_out_of_range_coordinates() {
        let service = GeoService::new(Arc::new(FakeSource::default()));
        for bad in [at(91.0, 0.0), at(0.0, -181.0), at(f64::NAN, 0.0)] {
            assert!(matches!(
                service.place_at(bad).await,
                Err(GeoError::InvalidCoordinates)
            ));
        }
    }

    #[tokio::test]
    async fn rounds_coordinates_before_lookup() {
        let source = Arc::new(FakeSource {
            place: Place {
                city: "Phoenix".into(),
                ..Place::default()
            },
            ..FakeSource::default()
        });
        GeoService::new(source.clone())
            .place_at(at(33.44838, -112.07404))
            .await
            .unwrap();
        assert_eq!(*source.got.lock().unwrap(), Some(at(33.45, -112.07)));
    }

    #[tokio::test]
    async fn reports_no_place_when_city_is_empty() {
        let service = GeoService::new(Arc::new(FakeSource::default()));
        assert!(matches!(
            service.place_at(at(0.0, 0.0)).await,
            Err(GeoError::NoPlace)
        ));
    }
}
