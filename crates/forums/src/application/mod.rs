mod ports;
mod service;

pub use ports::{ForumStore, ForumUseCases};
pub use service::ForumService;

#[cfg(test)]
mod tests;
