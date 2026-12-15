mod application;
mod domain;
mod integration;
mod storage;
#[cfg(test)]
mod tests;

pub use application::{Clock, DealStore, Outcome, Saved, Service};
pub use domain::{Deal, DealError, DealInput, Link, Sub};
pub use integration::{HttpHandler, routes};
pub use storage::PostgresStore;
