use atlas_starter::web::{AtlasWeb, CurrentContext, WebOptions};
use axum::{response::Json, routing::get, Router};
use serde_json::json;

async fn health() -> Json<serde_json::Value> {
    Json(json!({"status": "UP"}))
}
async fn current(CurrentContext(context): CurrentContext) -> Json<serde_json::Value> {
    Json(json!({"uid": context.uid, "ip": context.ip}))
}

#[tokio::main]
async fn main() {
    let sdk = AtlasWeb::new(WebOptions::default());
    let app = sdk.install(
        Router::new()
            .route("/health", get(health))
            .route("/current", get(current)),
    );
    let listener = tokio::net::TcpListener::bind("127.0.0.1:18080")
        .await
        .expect("bind demo");
    println!(
        "AtlasRS demo listening on http://{}",
        listener.local_addr().unwrap()
    );
    axum::serve(listener, app).await.expect("serve demo");
}
