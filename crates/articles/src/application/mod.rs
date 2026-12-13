mod editorial;
mod editors;
mod ingest;
mod ports;

pub use editorial::EditorialService;
pub use editors::{EditorCheck, Editors};
pub use ingest::{ArticleService, DEFAULT_MAX_AGE, DEFAULT_MAX_PER_RUN, IngestStats};
pub use ports::{
    ArticleImageReader, ArticleReader, ArticleStore, EditorialStore, FeedFetcher, NotRealEstate,
    PageImageFinder, PictureMirror, PictureStore, Rewriter,
};
