use std::sync::Arc;

use axum::Router;
use axum::body::Body;
use axum::extract::rejection::PathRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::response::Response;
use axum::routing::{get, put};
use chrono::{DateTime, Utc};
use rt_core::accounts::Viewer;
use rt_core::web::{self, null_as_default, serialize_time};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;

use crate::application::WishlistService;
use crate::domain::{Error, Item};

const MAX_REQUEST_BYTES: usize = 8 << 10;

pub struct HttpHandler {
    wishlist: Arc<WishlistService>,
}

impl HttpHandler {
    pub fn new(wishlist: Arc<WishlistService>) -> Self {
        Self { wishlist }
    }
}

pub fn routes(handler: Arc<HttpHandler>) -> Router {
    Router::new()
        .route("/api/v1/wishlist", get(list))
        .route("/api/v1/wishlist/{listing_id}", put(save).delete(remove))
        .with_state(handler)
}

#[derive(Serialize)]
struct ItemView {
    listing_id: String,
    market: String,
    title: String,
    specs: String,
    image: String,
    price: i64,
    #[serde(serialize_with = "serialize_time")]
    saved_at: DateTime<Utc>,
}

#[derive(Serialize)]
struct ItemsEnvelope {
    items: Vec<ItemView>,
}

type PathValue = Result<Path<String>, PathRejection>;

fn path_value(path: PathValue) -> String {
    path.map(|Path(value)| value).unwrap_or_default()
}

async fn list(State(handler): State<Arc<HttpHandler>>, viewer: Viewer) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    write_items("list wishlist", handler.wishlist.list(actor).await)
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
struct SaveRequest {
    #[serde(deserialize_with = "null_as_default")]
    market: String,
    #[serde(deserialize_with = "null_as_default")]
    title: String,
    #[serde(deserialize_with = "null_as_default")]
    specs: String,
    #[serde(deserialize_with = "null_as_default")]
    image: String,
    #[serde(deserialize_with = "null_as_default")]
    price: i64,
}

async fn save(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
    body: Body,
) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let request: SaveRequest = match decode_json(body).await {
        Ok(request) => request,
        Err(response) => return response,
    };
    let item = Item {
        listing_id: path_value(path),
        market: request.market,
        title: request.title,
        specs: request.specs,
        image: request.image,
        price: request.price,
        ..Item::default()
    };
    write_items("save to wishlist", handler.wishlist.save(actor, item).await)
}

async fn remove(
    State(handler): State<Arc<HttpHandler>>,
    viewer: Viewer,
    path: PathValue,
) -> Response {
    let actor = match require_actor(&viewer) {
        Ok(actor) => actor,
        Err(response) => return response,
    };
    let result = handler.wishlist.remove(actor, &path_value(path)).await;
    write_items("remove from wishlist", result)
}

fn write_items(action: &str, result: Result<Vec<Item>, Error>) -> Response {
    match result {
        Ok(items) => {
            let items = items
                .into_iter()
                .map(|item| ItemView {
                    listing_id: item.listing_id,
                    market: item.market,
                    title: item.title,
                    specs: item.specs,
                    image: item.image,
                    price: item.price,
                    saved_at: item.saved_at,
                })
                .collect();
            web::json(StatusCode::OK, &ItemsEnvelope { items })
        }
        Err(Error::Invalid(message)) => web::error(StatusCode::BAD_REQUEST, message),
        Err(Error::Full) => web::error(
            StatusCode::CONFLICT,
            "your wishlist is full, remove a home to save another",
        ),
        Err(error) => {
            tracing::error!(action, error = %error, "Wishlist request failed");
            web::error(StatusCode::INTERNAL_SERVER_ERROR, "something went wrong")
        }
    }
}

fn require_actor(viewer: &Viewer) -> Result<Uuid, Response> {
    viewer
        .user_id()
        .ok_or_else(|| web::error(StatusCode::UNAUTHORIZED, "authentication required"))
}

async fn decode_json<T: DeserializeOwned + Default>(body: Body) -> Result<T, Response> {
    let invalid = || web::error(StatusCode::BAD_REQUEST, "invalid JSON request");
    let bytes = web::read_body(body, MAX_REQUEST_BYTES)
        .await
        .map_err(|_| invalid())?;
    let mut stream = serde_json::Deserializer::from_slice(&bytes).into_iter::<Value>();
    let request = match stream.next() {
        Some(Ok(Value::Null)) => T::default(),
        Some(Ok(value @ Value::Object(_))) => {
            serde_json::from_value(value).map_err(|_| invalid())?
        }
        _ => return Err(invalid()),
    };
    let rest = &bytes[stream.byte_offset()..];
    if !rest.iter().all(|byte| b" \t\r\n".contains(byte)) {
        return Err(web::error(
            StatusCode::BAD_REQUEST,
            "request body must contain one JSON object",
        ));
    }
    Ok(request)
}
