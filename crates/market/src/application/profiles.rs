use std::sync::Arc;

use super::SeriesSource;
use crate::domain::{MarketError, Profile, ProfileText, build_profile, find_market};

pub struct ProfileService {
    texts: Vec<ProfileText>,
    rents: Arc<dyn SeriesSource>,
    values: Arc<dyn SeriesSource>,
}

impl ProfileService {
    pub fn new(
        texts: Vec<ProfileText>,
        rents: Arc<dyn SeriesSource>,
        values: Arc<dyn SeriesSource>,
    ) -> Self {
        Self {
            texts,
            rents,
            values,
        }
    }

    pub async fn profiles(&self) -> Vec<Profile> {
        let mut profiles = Vec::with_capacity(self.texts.len());
        for text in &self.texts {
            profiles.push(self.build(text).await);
        }
        profiles
    }

    pub async fn profile(&self, code: &str) -> Result<Profile, MarketError> {
        let text = self
            .texts
            .iter()
            .find(|text| text.code == code)
            .ok_or(MarketError::UnknownMarket)?;
        Ok(self.build(text).await)
    }

    async fn build(&self, text: &ProfileText) -> Profile {
        let market = find_market(&text.code).unwrap_or_default();
        let rents = self.rents.series(market).await;
        let values = self.values.series(market).await;
        build_profile(market, text.clone(), &rents, &values)
    }
}
