mod fbi;
mod fema;
mod http;
mod zillow;

#[cfg(test)]
mod tests;

pub use fbi::FbiCrimeSource;
pub use fema::FemaFloodSource;
pub use http::{HttpHandler, LayerHandler, ProfileHandler, public_routes};
pub use zillow::ZillowRentSource;

const GO_USER_AGENT: &str = "Go-http-client/1.1";

fn client(timeout: std::time::Duration) -> reqwest::Client {
    reqwest::Client::builder()
        .timeout(timeout)
        .user_agent(GO_USER_AGENT)
        .build()
        .expect("build HTTP client")
}

fn first_json_value<T: serde::de::DeserializeOwned>(body: &[u8]) -> serde_json::Result<T> {
    T::deserialize(&mut serde_json::Deserializer::from_slice(body))
}
