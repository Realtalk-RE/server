pub const PLACE_SEARCH_LIMIT: usize = 8;
pub const PLACE_QUERY_MIN: usize = 2;
pub const PLACE_QUERY_MAX: usize = 60;

#[derive(Debug, Clone, PartialEq)]
pub struct PlaceEntry {
    pub name: String,
    pub state: String,
    pub latitude: f64,
    pub longitude: f64,
    search_name: String,
}

fn fold(text: &str) -> String {
    text.chars()
        .filter(|c| c.is_alphanumeric() || *c == ' ')
        .flat_map(char::to_lowercase)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

pub fn parse_places(text: &str) -> anyhow::Result<Vec<PlaceEntry>> {
    let mut places = Vec::new();
    for (index, line) in text.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') || line.starts_with("name,") {
            continue;
        }
        let number = index + 1;
        let fields: Vec<&str> = line.split(',').collect();
        anyhow::ensure!(
            fields.len() == 5 && fields[1].len() == 2,
            "places.csv line {number}: want name,state,latitude,longitude,land_sqm"
        );
        let (Ok(latitude), Ok(longitude)) = (fields[2].parse(), fields[3].parse()) else {
            anyhow::bail!("places.csv line {number}: bad coordinates");
        };
        places.push(PlaceEntry {
            name: fields[0].to_string(),
            state: fields[1].to_string(),
            latitude,
            longitude,
            search_name: fold(fields[0]),
        });
    }
    Ok(places)
}

pub fn search_places<'a>(
    places: &'a [PlaceEntry],
    query: &str,
    limit: usize,
) -> Vec<&'a PlaceEntry> {
    let (name_part, state_part) = match query.split_once(',') {
        Some((name, state)) => (name, fold(state)),
        None => (query, String::new()),
    };
    let wanted = fold(name_part);
    if wanted.chars().count() < PLACE_QUERY_MIN {
        return Vec::new();
    }
    let state_ok = |place: &PlaceEntry| {
        state_part.is_empty() || place.state.to_lowercase().starts_with(&state_part)
    };
    let mut hits: Vec<(usize, &PlaceEntry)> = Vec::new();
    for (rank, place) in places.iter().enumerate() {
        if !state_ok(place) {
            continue;
        }
        let tier = if place.search_name == wanted {
            0
        } else if place.search_name.starts_with(&wanted) {
            1
        } else {
            continue;
        };
        hits.push((tier * places.len() + rank, place));
        if hits.len() > places.len() {
            break;
        }
    }
    hits.sort_by_key(|(order, _)| *order);
    hits.into_iter()
        .take(limit)
        .map(|(_, place)| place)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "# source\nname,state,latitude,longitude,land_sqm\nAustin,TX,30.2986,-97.7541,845280236\nAustin,MN,43.6721,-92.9779,34413462\nAustinville,AL,33.1,-86.0,1000\nBoise City,ID,43.6,-116.2,200000000\n";

    #[test]
    fn exact_names_rank_before_prefixes_and_keep_size_order() {
        let places = parse_places(SAMPLE).unwrap();
        let hits = search_places(&places, "austin", 8);
        let names: Vec<_> = hits.iter().map(|p| (&p.name[..], &p.state[..])).collect();
        assert_eq!(
            names,
            [("Austin", "TX"), ("Austin", "MN"), ("Austinville", "AL")]
        );
    }

    #[test]
    fn a_state_after_a_comma_narrows_the_search() {
        let places = parse_places(SAMPLE).unwrap();
        let hits = search_places(&places, "Austin, mn", 8);
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].state, "MN");
    }

    #[test]
    fn short_or_unknown_queries_find_nothing() {
        let places = parse_places(SAMPLE).unwrap();
        assert!(search_places(&places, "a", 8).is_empty());
        assert!(search_places(&places, "zzzz", 8).is_empty());
        assert!(parse_places("x,y").is_err());
    }
}
