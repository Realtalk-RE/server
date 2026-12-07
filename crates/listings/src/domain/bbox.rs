use super::Listing;

#[derive(Debug, Clone, Copy, PartialEq, thiserror::Error)]
#[error("bbox must be west,south,east,north")]
pub struct InvalidBoundingBox;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BoundingBox {
    pub west: f64,
    pub south: f64,
    pub east: f64,
    pub north: f64,
}

fn parse_edge(part: &str) -> Result<f64, InvalidBoundingBox> {
    let part = part.trim();
    let value: f64 = part.parse().map_err(|_| InvalidBoundingBox)?;
    if value.is_infinite() && part.bytes().any(|byte| byte.is_ascii_digit()) {
        return Err(InvalidBoundingBox);
    }
    Ok(value)
}

pub fn parse_bounding_box(raw: &str) -> Result<Option<BoundingBox>, InvalidBoundingBox> {
    if raw.trim().is_empty() {
        return Ok(None);
    }
    let parts: Vec<&str> = raw.split(',').collect();
    let [west, south, east, north] = parts[..] else {
        return Err(InvalidBoundingBox);
    };
    let area = BoundingBox {
        west: parse_edge(west)?,
        south: parse_edge(south)?,
        east: parse_edge(east)?,
        north: parse_edge(north)?,
    };
    if area.west >= area.east
        || area.south >= area.north
        || area.west < -180.0
        || area.east > 180.0
        || area.south < -90.0
        || area.north > 90.0
    {
        return Err(InvalidBoundingBox);
    }
    Ok(Some(area))
}

impl BoundingBox {
    pub fn contains(&self, latitude: f64, longitude: f64) -> bool {
        latitude >= self.south
            && latitude <= self.north
            && longitude >= self.west
            && longitude <= self.east
    }
}

pub fn filter_by_box(items: Vec<Listing>, area: BoundingBox) -> Vec<Listing> {
    items
        .into_iter()
        .filter(|item| area.contains(item.latitude, item.longitude))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_a_well_formed_box() {
        let area = parse_bounding_box("-112.2,33.2,-111.6,33.7")
            .unwrap()
            .unwrap();
        assert_eq!((area.west, area.north), (-112.2, 33.7));
    }

    #[test]
    fn is_optional() {
        assert_eq!(parse_bounding_box(""), Ok(None));
        assert_eq!(parse_bounding_box("  "), Ok(None));
    }

    #[test]
    fn rejects_bad_input() {
        for raw in [
            "1,2,3",
            "a,b,c,d",
            "-111,33,-112,34",
            "-112,34,-111,33",
            "-190,33,-111,34",
            "-112,33,-111,91",
        ] {
            assert!(parse_bounding_box(raw).is_err(), "{raw}");
        }
    }

    #[test]
    fn filter_keeps_only_homes_inside() {
        let area = BoundingBox {
            west: -112.0,
            south: 33.0,
            east: -111.0,
            north: 34.0,
        };
        let at = |latitude, longitude| Listing {
            latitude,
            longitude,
            ..Listing::default()
        };
        let inside = filter_by_box(
            vec![at(33.5, -111.5), at(35.0, -111.5), at(33.5, -110.0)],
            area,
        );
        assert_eq!(inside, vec![at(33.5, -111.5)]);
    }
}
