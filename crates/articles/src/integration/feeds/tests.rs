use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use axum::Router;
use axum::http::{HeaderMap, StatusCode as ServerStatus};
use axum::routing::get;

use super::*;

const SAMPLE_RSS: &str = r#"<?xml version="1.0"?>
<rss version="2.0" xmlns:media="http://search.yahoo.com/mrss/">
  <channel>
    <title>Example Investor News</title>
    <item>
      <title>Airbnb changes host rules - www.wire.test</title>
      <link>https://example.test/airbnb-rules</link>
      <description><![CDATA[<a href="x">Airbnb</a>]]></description>
      <source url="https://wire.test">www.wire.test</source>
      <pubDate>Tue, 11 Nov 2026 10:00:00 +0000</pubDate>
      <media:thumbnail url="https://example.test/thumb.jpg"/>
      <media:content url="https://example.test/video.mp4" type="video/mp4"/>
      <media:content url="https://example.test/photo.jpg" medium="image"/>
    </item>
    <item>
      <title>Rates &amp; rents &#8212; down</title>
      <link>https://example.test/rates?a=1&amp;b=2</link>
      <description>Mortgage rates fell this week.</description>
      <enclosure url="https://example.test/e.png" type="image/png"/>
    </item>
    <item><title>No link</title></item>
  </channel>
</rss>"#;

const SAMPLE_ATOM: &str = r#"<?xml version="1.0" encoding="UTF-8"?>
<feed xmlns="http://www.w3.org/2005/Atom">
  <title>Example Atom Feed</title>
  <entry>
    <title>New zoning rule proposed</title>
    <link rel="self" href="https://example.test/self"/>
    <link rel="enclosure" type="image/jpeg" href="https://example.test/z.jpg"/>
    <link rel="alternate" href="https://example.test/zoning"/>
    <summary>A city council proposed a new zoning rule.</summary>
    <updated>2026-11-11T10:00:00Z</updated>
  </entry>
</feed>"#;

#[test]
fn rss_items_are_parsed() {
    let items = parse_feed(SAMPLE_RSS.as_bytes(), "fallback").unwrap();
    assert_eq!(items.len(), 2);
    assert_eq!(items[0].source_url, "https://example.test/airbnb-rules");
    assert_eq!(items[0].source_outlet, "wire.test");
    assert_eq!(items[0].title, "Airbnb changes host rules");
    assert_eq!(items[0].summary, "");
    assert_eq!(items[0].image_url, "https://example.test/photo.jpg");
    assert_eq!(items[1].source_outlet, "Example Investor News");
    assert_eq!(items[1].title, "Rates & rents \u{2014} down");
    assert_eq!(items[1].source_url, "https://example.test/rates?a=1&b=2");
    assert_eq!(items[1].image_url, "https://example.test/e.png");
}

#[test]
fn atom_entries_are_parsed() {
    let items = parse_feed(SAMPLE_ATOM.as_bytes(), "fallback").unwrap();
    assert_eq!(items.len(), 1);
    assert_eq!(items[0].source_url, "https://example.test/zoning");
    assert_eq!(items[0].source_outlet, "Example Atom Feed");
    assert_eq!(items[0].image_url, "https://example.test/z.jpg");
}

#[test]
fn pages_and_broken_xml_are_not_feeds() {
    for body in [
        "<html><body>not a feed</body></html>",
        "<rss><channel><item><link>x</link></item></channel>",
        "<rss><channel><item><title>&nbsp;</title><link>x</link></item></channel></rss>",
        "<?xml version=\"1.0\" encoding=\"ISO-8859-1\"?><rss><channel><item/></channel></rss>",
        "",
    ] {
        assert!(parse_feed(body.as_bytes(), "o").is_none(), "{body}");
    }
}

#[test]
fn outlets_come_from_the_host() {
    assert_eq!(
        outlet_from_url("https://www.example.test/feed.xml"),
        "example.test"
    );
    assert_eq!(
        outlet_from_url("https://news.example.test/feed.xml"),
        "news.example.test"
    );
    assert_eq!(outlet_from_url("not a url"), "source");
}

#[test]
fn rate_limit_waits_stay_within_bounds() {
    let cases = [
        ("", 5),
        ("soon", 5),
        ("-4", 5),
        ("3", 3),
        ("600", 20),
        (" 2 ", 2),
    ];
    for (header, seconds) in cases {
        assert_eq!(
            rate_limit_wait(header),
            Duration::from_secs(seconds),
            "{header}"
        );
    }
}

async fn serve(statuses: Vec<u16>, body: &'static str) -> (String, Arc<AtomicUsize>) {
    let requests = Arc::new(AtomicUsize::new(0));
    let seen = requests.clone();
    let router = Router::new().route(
        "/feed",
        get(move |headers: HeaderMap| {
            let index = seen.fetch_add(1, Ordering::SeqCst);
            let status = statuses[index.min(statuses.len() - 1)];
            assert_eq!(headers["user-agent"], USER_AGENT);
            assert_eq!(headers["accept"], FEED_ACCEPT);
            async move {
                (
                    ServerStatus::from_u16(status).unwrap(),
                    [("retry-after", "0")],
                    body,
                )
            }
        }),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move { axum::serve(listener, router).await });
    (format!("http://{address}/feed"), requests)
}

async fn fetch(url: &str) -> anyhow::Result<Vec<FeedItem>> {
    RssAtomFetcher::new().unwrap().fetch_items(url).await
}

#[tokio::test]
async fn failure_statuses_are_errors() {
    let (url, _) = serve(vec![404], "").await;
    let error = fetch(&url).await.unwrap_err();
    assert_eq!(error.to_string(), format!("fetch feed {url:?}: status 404"));
}

#[tokio::test]
async fn one_rate_limit_is_retried() {
    let (url, requests) = serve(vec![429, 200], SAMPLE_ATOM).await;
    assert_eq!(fetch(&url).await.unwrap().len(), 1);
    assert_eq!(requests.load(Ordering::SeqCst), 2);
    let (url, requests) = serve(vec![429], SAMPLE_ATOM).await;
    assert!(fetch(&url).await.is_err());
    assert_eq!(requests.load(Ordering::SeqCst), 2);
}

#[test]
fn picture_priority_matches_go() {
    let media = "xmlns:media=\"http://search.yahoo.com/mrss/\"";
    let content = r#"<media:content url="https://img.test/content.jpg" type="image/jpeg"/>"#;
    let thumbnail = r#"<media:thumbnail url="https://img.test/thumb.jpg"/>"#;
    let enclosure = r#"<enclosure url="https://img.test/enclosure.jpg" type="image/jpeg"/>"#;
    let audio = r#"<enclosure url="https://audio.test/a.mp3" type="audio/mpeg"/>"#;
    let rss = [
        (format!("{enclosure}{thumbnail}{content}"), "content.jpg"),
        (format!("{enclosure}{thumbnail}"), "thumb.jpg"),
        (enclosure.to_string(), "enclosure.jpg"),
        (audio.to_string(), ""),
    ];
    for (inner, expected) in rss {
        let body = format!(
            "<rss {media}><channel><item><link>https://a.test</link>{inner}</item></channel></rss>"
        );
        let items = parse_feed(body.as_bytes(), "o").unwrap();
        assert!(items[0].image_url.ends_with(expected), "{inner}");
        assert_eq!(items[0].image_url.is_empty(), expected.is_empty());
    }
    let link = r#"<link rel="enclosure" type="image/png" href="https://img.test/atom.png"/>"#;
    for (inner, expected) in [
        (format!("{thumbnail}{link}"), "atom.png"),
        (thumbnail.to_string(), "thumb.jpg"),
    ] {
        let body =
            format!("<feed {media}><entry><link href=\"https://a.test\"/>{inner}</entry></feed>");
        let items = parse_feed(body.as_bytes(), "o").unwrap();
        assert!(items[0].image_url.ends_with(expected), "{inner}");
    }
}
