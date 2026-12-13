mod application;
mod domain;
mod integration;
mod storage;
#[cfg(test)]
mod tests;

pub use application::{Clock, IdGenerator, SquadService, Store};
pub use domain::{
    ALL_MARKETS, ALL_ROLES, DEFAULT_SEARCH_LIMIT, Error, Invite, MAX_SEARCH_LIMIT, MAX_SQUAD_ROWS,
    Person, Pro, Search, SearchResult, Squad, Status,
};
pub use integration::http::{HttpHandler, routes};
pub use storage::postgres::PostgresSquadStore;
