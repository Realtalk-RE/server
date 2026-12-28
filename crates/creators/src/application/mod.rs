mod aggregate;
mod feed;
mod ports;
mod sources;

pub use aggregate::{Aggregator, RunStats};
pub use feed::CreatorFeed;
pub use ports::{
    FeedReader, Fetched, Follow, PostReader, PostSource, PostStore, ShowFeed, ShowFinder,
};
pub(crate) use sources::one_at_a_time;
pub use sources::{BlogSource, PodcastSource};
