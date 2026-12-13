mod application;
mod domain;
mod integration;
mod storage;
#[cfg(test)]
mod testing;

pub use application::ports::{
    Geocoder, ListingPageReader, MemberStore, PhotoMirror, Photos, SaleSource, UseCases,
};
pub use application::service::{Clock, IdGenerator, SearchResult, Service};
pub use domain::bbox::{BoundingBox, InvalidBoundingBox, filter_by_box, parse_bounding_box};
pub use domain::images::{allow_image_hosts, check_image_url};
pub use domain::links::site_name;
pub use domain::{
    DEFAULT_LIMIT, HotlinkedPhoto, Listing, ListingError, ListingRecord, MARKET_REACH_MILES,
    MARKETS, MAX_LIMIT, Market, NewListing, PROPERTY_TYPES, Place, Poster, PropertyDraft,
    SEARCH_RADIUS_MILES, Source, clamp_limit, parse_code,
};
pub use integration::bridge::{BridgeConfig, BridgePhotos};
pub use integration::census::CensusGeocoder;
pub use integration::http::{HttpHandler, public_routes, routes};
pub use integration::listing_page::PageReader;
pub use integration::rentcast::{RentCastConfig, RentCastSource};
pub use storage::backfill::PostgresPhotoBackfillStore;
pub use storage::postgres::PostgresMemberStore;
