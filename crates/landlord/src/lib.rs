mod application;
mod domain;
mod integration;
mod storage;
#[cfg(test)]
mod tests;

pub use application::{Clock, IdGenerator, Service, Store, TokenGenerator};
pub use domain::{
    Error, Line, MARKETS, MIN_REPORTS, Manager, NewManager, NewReview, NewSharedDeal, PriceLine,
    PriceReport, PricedService, Ratings, Review, SERVICES, SharedDeal, ZipSummary, service_label,
    shared_deal_ttl,
};
pub use integration::http::{HttpHandler, optional_routes, public_routes, routes};
pub use storage::postgres::PostgresStore;
