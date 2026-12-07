pub mod anthropic;
pub mod feed_time;
pub mod feed_xml;
pub mod feeds;
pub mod http;
pub mod page_images;
pub mod xlists;

const USER_AGENT: &str = "RealTalkNewsBot/1.0 (+https://www.realtalkrealestate.com)";

async fn read_capped(mut response: reqwest::Response, limit: usize) -> reqwest::Result<Vec<u8>> {
    let mut body = Vec::new();
    while body.len() < limit {
        let Some(chunk) = response.chunk().await? else {
            break;
        };
        body.extend_from_slice(&chunk);
    }
    body.truncate(limit);
    Ok(body)
}
