//! The embedded web interface: the build output of `ui/`, which `task build:ui` produces.

use axum::body::Body;
use axum::http::{Request, StatusCode, header};
use http_body_util::BodyExt;
use kynes::server::ui::router;
use tower::ServiceExt;

async fn get(path: &str) -> (StatusCode, axum::http::HeaderMap, String) {
    let response = router().oneshot(Request::get(path).body(Body::empty()).unwrap()).await.unwrap();
    let (parts, body) = response.into_parts();
    let bytes = body.collect().await.unwrap().to_bytes();
    (parts.status, parts.headers, String::from_utf8_lossy(&bytes).into_owned())
}

#[tokio::test]
async fn serves_the_index_page_at_the_root() {
    let (status, headers, body) = get("/").await;
    assert_eq!(status, StatusCode::OK, "run `task build:ui` first: {body}");
    assert!(body.contains(r#"<div id="root">"#), "not the built index page: {body}");
    assert_eq!(headers[header::CACHE_CONTROL], "no-cache");
    assert!(headers.contains_key(header::CONTENT_SECURITY_POLICY));
}

#[tokio::test]
async fn serves_the_index_page_for_a_route_of_the_interface() {
    let (status, _, body) = get("/tokens/new").await;
    assert_eq!(status, StatusCode::OK);
    assert!(body.contains(r#"<div id="root">"#));
}

#[tokio::test]
async fn serves_the_files_the_index_page_links() {
    let (_, _, index) = get("/").await;
    let script = index.split(r#"src="/assets/"#).nth(1).and_then(|rest| rest.split('"').next()).expect("the index page links a script");
    let (status, headers, body) = get(&format!("/assets/{script}")).await;
    assert_eq!(status, StatusCode::OK);
    assert!(headers[header::CONTENT_TYPE].to_str().unwrap().contains("javascript"));
    assert!(headers[header::CACHE_CONTROL].to_str().unwrap().contains("immutable"));
    assert!(!body.is_empty());
}

#[tokio::test]
async fn refuses_a_file_that_is_not_there() {
    assert_eq!(get("/assets/missing.js").await.0, StatusCode::NOT_FOUND);
}
