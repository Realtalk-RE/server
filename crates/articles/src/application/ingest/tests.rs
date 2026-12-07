use std::sync::Mutex;

use async_trait::async_trait;
use rt_uploads::MirrorError;

use super::*;
use crate::domain::{CITATION_HEADING, RewrittenArticle, feed_sources};

const FEED: &str = "https://feed.test/a";

#[derive(Default)]
struct Fetcher(HashMap<String, Vec<FeedItem>>);

#[async_trait]
impl FeedFetcher for Fetcher {
    async fn fetch_items(&self, url: &str) -> anyhow::Result<Vec<FeedItem>> {
        self.0
            .get(url)
            .cloned()
            .ok_or_else(|| anyhow::anyhow!("boom"))
    }
}

#[derive(Default)]
struct FakeRewriter {
    failing: bool,
}

#[async_trait]
impl Rewriter for FakeRewriter {
    async fn rewrite(&self, item: &FeedItem) -> anyhow::Result<RewrittenArticle> {
        anyhow::ensure!(!self.failing, "bad key");
        Ok(RewrittenArticle {
            topic: "Investing".to_string(),
            headline: format!("Rewritten: {}", item.title),
            dek: "Rewritten dek.".to_string(),
            sentiment: "up".to_string(),
            sentiment_label: "Good news".to_string(),
            body: Vec::new(),
        })
    }
}

#[derive(Default)]
struct Store {
    existing: HashSet<String>,
    inserted: Mutex<Vec<Article>>,
}

#[async_trait]
impl ArticleStore for Store {
    async fn exists(&self, source_url: &str) -> anyhow::Result<bool> {
        Ok(self.existing.contains(source_url))
    }

    async fn insert(&self, article: &Article) -> anyhow::Result<()> {
        self.inserted.lock().unwrap().push(article.clone());
        Ok(())
    }
}

#[derive(Default)]
struct Mirror {
    requested: Mutex<Vec<String>>,
    failing: bool,
}

#[async_trait]
impl PictureMirror for Mirror {
    async fn mirror(&self, article_id: Uuid, source_url: &str) -> Result<String, MirrorError> {
        self.requested.lock().unwrap().push(source_url.to_string());
        if self.failing {
            return Err(anyhow::anyhow!("picture too large").into());
        }
        Ok(format!("https://cdn.test/articles/{article_id}/stored.jpg"))
    }
}

#[derive(Default)]
struct Pages {
    requested: Mutex<Vec<String>>,
}

#[async_trait]
impl PageImageFinder for Pages {
    async fn page_image(&self, page_url: &str) -> anyhow::Result<String> {
        self.requested.lock().unwrap().push(page_url.to_string());
        Ok("https://img.test/og.jpg".to_string())
    }
}

fn item(url: &str, title: &str) -> FeedItem {
    FeedItem {
        source_url: url.to_string(),
        title: title.to_string(),
        source_outlet: "Example".to_string(),
        ..FeedItem::default()
    }
}

fn service(feeds: Vec<(&str, Vec<FeedItem>)>, store: Arc<Store>, failing: bool) -> ArticleService {
    let fetcher = Fetcher(
        feeds
            .into_iter()
            .map(|(url, items)| (url.to_string(), items))
            .collect(),
    );
    ArticleService::new(Arc::new(fetcher), Arc::new(FakeRewriter { failing }), store)
}

fn sources(urls: &[&str]) -> Vec<Source> {
    feed_sources(&urls.iter().map(|url| url.to_string()).collect::<Vec<_>>())
}

#[tokio::test]
async fn existing_items_are_skipped() {
    let store = Arc::new(Store {
        existing: HashSet::from(["https://example.test/seen".to_string()]),
        ..Store::default()
    });
    let items = vec![item(
        "https://example.test/seen",
        "An old story about rents",
    )];
    let stats = service(vec![(FEED, items)], store.clone(), false)
        .ingest(&sources(&[FEED]))
        .await;
    assert_eq!(stats.already_seen, 1);
    assert!(store.inserted.lock().unwrap().is_empty());
}

#[tokio::test]
async fn new_items_publish_with_a_citation_past_a_bad_feed() {
    let store = Arc::new(Store::default());
    let items = vec![item(
        "https://example.test/new",
        "New item about Phoenix rents",
    )];
    let mut list = sources(&["https://feed.test/bad", FEED]);
    list[1].outlet = "Example.com".to_string();
    list.push(Source {
        kind: "x_list".to_string(),
        ..Source::default()
    });
    let stats = service(vec![(FEED, items)], store.clone(), false)
        .ingest(&list)
        .await;
    assert_eq!((stats.fetched, stats.rewritten), (1, 1));
    let inserted = store.inserted.lock().unwrap();
    let article = &inserted[0];
    assert_eq!(article.status, Status::Published);
    assert_eq!(article.source_outlet, "Example.com");
    assert_eq!(article.headline, "Rewritten: New item about Phoenix rents");
    assert_eq!(article.body.len(), 1);
    assert_eq!(article.body[0].parts[0], Block::heading(CITATION_HEADING));
    assert_eq!(
        article.body[0].parts[1].text,
        "Example.com, \"New item about Phoenix rents\". https://example.test/new"
    );
}

#[tokio::test]
async fn filters_and_duplicates_are_counted() {
    let now = Utc::now();
    let at = |url: &str, title: &str, hours: i64| FeedItem {
        published_at: Some(now - TimeDelta::hours(hours)),
        ..item(url, title)
    };
    let broad = "https://broad.test";
    let trade = "https://trade.test";
    let feeds = vec![
        (
            broad,
            vec![
                at(
                    "https://a.test/fed?utm_source=x",
                    "Fed holds interest rates steady as mortgage costs ease",
                    1,
                ),
                at(
                    "https://b.test/pop",
                    "Pop star announces world tour dates",
                    1,
                ),
                at(
                    "https://c.test/ad",
                    "Sponsored: refinance your mortgage today",
                    1,
                ),
                at("https://d.test/old", "Home prices rise in Ohio", 240),
            ],
        ),
        (
            trade,
            vec![
                at(
                    "https://e.test/fed",
                    "Fed holds interest rates steady; mortgage costs ease slightly",
                    2,
                ),
                at(
                    "https://f.test/deal",
                    "Prado Group acquires another batch of Veritas units",
                    3,
                ),
            ],
        ),
    ];
    let store = Arc::new(Store::default());
    let mut list = sources(&[broad, trade]);
    list[0].broad = true;
    let stats = service(feeds, store.clone(), false)
        .with_clock(move || now)
        .ingest(&list)
        .await;
    let inserted = store.inserted.lock().unwrap();
    assert_eq!(inserted.len(), 2, "{stats:?}");
    assert_eq!(inserted[0].source_url, "https://a.test/fed");
    assert_eq!(
        (
            stats.off_topic,
            stats.blocked,
            stats.too_old,
            stats.duplicate
        ),
        (1, 1, 1, 1)
    );
}

fn five_stories() -> Vec<FeedItem> {
    [
        "Austin rents fall again",
        "Ohio foreclosures rise sharply",
        "Miami condo prices slip",
        "Phoenix landlords cut rents",
        "Denver home sales stall out",
    ]
    .iter()
    .enumerate()
    .map(|(index, title)| item(&format!("https://x.test/{index}"), title))
    .collect()
}

#[tokio::test]
async fn runs_stop_at_the_cap_and_after_repeated_failures() {
    let store = Arc::new(Store::default());
    let mut capped = service(vec![(FEED, five_stories())], store.clone(), false);
    capped.max_per_run = 2;
    capped.ingest(&sources(&[FEED])).await;
    assert_eq!(store.inserted.lock().unwrap().len(), 2);
    let failing = service(
        vec![(FEED, five_stories())],
        Arc::new(Store::default()),
        true,
    );
    let stats = failing.ingest(&sources(&[FEED])).await;
    assert_eq!(stats.failed, MAX_FAILURES_IN_A_ROW);
}

async fn ingest_one(
    story: FeedItem,
    mirror: Option<Arc<Mirror>>,
    pages: Option<Arc<Pages>>,
) -> Article {
    let store = Arc::new(Store::default());
    let mut pictured = service(vec![(FEED, vec![story])], store.clone(), false);
    pictured.images = mirror.map(|mirror| mirror as Arc<dyn PictureMirror>);
    pictured.page_images = pages.map(|pages| pages as Arc<dyn PageImageFinder>);
    pictured.ingest(&sources(&[FEED])).await;
    let inserted = store.inserted.lock().unwrap();
    assert_eq!(inserted.len(), 1);
    inserted[0].clone()
}

const TITLE: &str = "Phoenix apartment rents climb again this year";

#[tokio::test]
async fn the_story_picture_comes_first_with_the_title_as_alt() {
    let mirror = Arc::new(Mirror::default());
    let pages = Arc::new(Pages::default());
    let story = FeedItem {
        image_url: "https://img.test/feed.jpg".to_string(),
        ..item("https://example.test/new", TITLE)
    };
    let article = ingest_one(story, Some(mirror.clone()), Some(pages.clone())).await;
    assert_eq!(
        *mirror.requested.lock().unwrap(),
        ["https://img.test/feed.jpg"]
    );
    assert!(pages.requested.lock().unwrap().is_empty());
    let image = article.body[0].parts[0].image.clone().unwrap();
    assert_eq!(
        image.url,
        format!("https://cdn.test/articles/{}/stored.jpg", article.id)
    );
    assert_eq!(image.alt, TITLE);
    assert_eq!(article.body.len(), 2);
}

#[tokio::test]
async fn pictures_come_from_the_page_and_failures_keep_the_story() {
    let mirror = Arc::new(Mirror::default());
    let pages = Arc::new(Pages::default());
    let story = item("https://example.test/og", TITLE);
    let article = ingest_one(story.clone(), Some(mirror.clone()), Some(pages.clone())).await;
    assert_eq!(
        *pages.requested.lock().unwrap(),
        ["https://example.test/og"]
    );
    assert!(article.body[0].parts[0].image.is_some());

    let failing = Arc::new(Mirror {
        failing: true,
        ..Mirror::default()
    });
    let article = ingest_one(story.clone(), Some(failing), Some(Arc::default())).await;
    assert_eq!(article.status, Status::Published);
    assert!(article.body[0].parts[0].image.is_none());

    let pages = Arc::new(Pages::default());
    let article = ingest_one(story, None, Some(pages.clone())).await;
    assert!(pages.requested.lock().unwrap().is_empty());
    assert!(article.body[0].parts[0].image.is_none());
}
