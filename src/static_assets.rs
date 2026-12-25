//! Compile-time embedded Svelte 5 UI static asset server.

use axum::body::Body;
use axum::extract::Path;
use axum::http::{header, StatusCode};
use axum::response::{IntoResponse, Response};

include!(concat!(env!("OUT_DIR"), "/embedded_ui.rs"));

/// Return `index.html` bytes and MIME type for `GET /`.
pub async fn serve_index() -> Response {
    match EMBEDDED_ASSETS
        .iter()
        .find(|(route, _, _)| *route == "/static/index.html")
    {
        Some((_, mime, bytes)) => (
            StatusCode::OK,
            [(header::CONTENT_TYPE, *mime)],
            Body::from(*bytes),
        )
            .into_response(),
        None => (
            StatusCode::SERVICE_UNAVAILABLE,
            "Статический фронтенд не собран (выполните npm run build в frontend/).",
        )
            .into_response(),
    }
}

/// Return an embedded static asset for `GET /static/*path`.
pub async fn serve_asset(Path(rel): Path<String>) -> Response {
    let key = format!("/static/{}", rel.trim_start_matches('/'));
    match EMBEDDED_ASSETS.iter().find(|(route, _, _)| *route == key) {
        Some((_, mime, bytes)) => {
            let cache = if key.contains("/assets/") {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, *mime),
                    (header::CACHE_CONTROL, cache),
                ],
                Body::from(*bytes),
            )
                .into_response()
        }
        None => (StatusCode::NOT_FOUND, "Not Found").into_response(),
    }
}
