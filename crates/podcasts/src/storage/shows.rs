use crate::domain::{PodcastError, Show, validate_shows};

const SHOWS_JSON: &str = include_str!("../../data/shows.json");

pub fn default_shows() -> Result<Vec<Show>, PodcastError> {
    let shows: Vec<Show> = serde_json::from_str(SHOWS_JSON)
        .map_err(|error| PodcastError::Parse(error.to_string()).context("parse shows.json"))?;
    validate_shows(&shows)?;
    Ok(shows)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn default_shows_are_david_greene_playlists() {
        let shows = default_shows().unwrap();
        assert!(shows.iter().all(|show| !show.playlist_id.is_empty()));
        let names: Vec<&str> = shows.iter().map(|show| show.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "All episodes",
                "The David Greene Show",
                "Mortgage Monday",
                "Real Talk Real Estate",
                "Real Talk Realtor"
            ]
        );
    }
}
