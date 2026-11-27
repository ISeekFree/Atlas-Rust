use async_trait::async_trait;
use atlas_web::{
    AtlasContext, AtlasWeb, AuthRule, ContextCustomizer, ContextLoader, CurrentContext, WebOptions,
};
use axum::{response::Json, routing::get, Router};
use http_body_util::BodyExt;
use serde_json::{json, Value};
use std::sync::Arc;
use tower::ServiceExt;

async fn public_handler() -> Json<Value> {
    Json(json!({"hello": "atlas"}))
}
async fn context_handler(CurrentContext(context): CurrentContext) -> Json<Value> {
    Json(json!({"uid": context.uid, "trace": context.attribute_string("traceId").unwrap_or("")}))
}

fn sdk() -> AtlasWeb {
    struct Loader;
    #[async_trait]
    impl ContextLoader for Loader {
        async fn load(
            &self,
            context: &mut AtlasContext,
            request: &atlas_web::WebRequest,
        ) -> atlas_web::AtlasResult<()> {
            if request.header("token") == "valid" {
                context.uid = "user-1".into();
                context.domain = "demo".into();
            }
            Ok(())
        }
    }
    struct Customizer;
    #[async_trait]
    impl ContextCustomizer for Customizer {
        async fn customize(
            &self,
            context: &mut AtlasContext,
            request: &atlas_web::WebRequest,
        ) -> atlas_web::AtlasResult<()> {
            context.set_attribute("traceId", json!(request.header("x-trace-id")));
            Ok(())
        }
    }
    let loader: Arc<dyn ContextLoader> = Arc::new(Loader);
    let customizer: Arc<dyn ContextCustomizer> = Arc::new(Customizer);
    AtlasWeb::new(WebOptions {
        context_loaders: vec![loader],
        context_customizers: vec![customizer],
        ..Default::default()
    })
}

async fn body_json(response: axum::response::Response) -> Value {
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    serde_json::from_slice(&bytes).unwrap()
}

#[tokio::test]
async fn public_responses_are_wrapped_and_context_is_injected() {
    let sdk = sdk();
    let protected = sdk.require_auth(
        Router::new().route("/me", get(context_handler)),
        AuthRule {
            domains: vec!["demo".into()],
            permissions: vec![],
        },
    );
    let app = sdk.install(
        Router::new()
            .route("/public", get(public_handler))
            .merge(protected),
    );
    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/public")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 200);
    assert_eq!(
        body_json(response).await,
        json!({"code": 0, "msg": "success", "data": {"hello": "atlas"}})
    );

    let response = app
        .clone()
        .oneshot(
            axum::http::Request::builder()
                .uri("/me")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        body_json(response).await,
        json!({"code": -94, "msg": "Unauthorized"})
    );

    let response = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/me")
                .header("token", "valid")
                .header("x-trace-id", "trace-7")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(
        body_json(response).await,
        json!({"code": 0, "msg": "success", "data": {"uid": "user-1", "trace": "trace-7"}})
    );
}

#[tokio::test]
async fn cors_preflight_is_handled_before_routes() {
    let app = sdk().install(Router::new().route("/public", get(public_handler)));
    let response = app
        .oneshot(
            axum::http::Request::builder()
                .method("OPTIONS")
                .uri("/public")
                .header("origin", "https://client.example")
                .header("access-control-request-headers", "authorization,x-trace-id")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 204);
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-origin")
            .unwrap(),
        "https://client.example"
    );
    assert_eq!(
        response
            .headers()
            .get("access-control-allow-headers")
            .unwrap(),
        "authorization,x-trace-id"
    );
}

#[tokio::test]
async fn missing_routes_use_atlas_not_found_envelope() {
    let app = sdk().install(Router::new().route("/public", get(public_handler)));
    let response = app
        .oneshot(
            axum::http::Request::builder()
                .uri("/missing")
                .body(axum::body::Body::empty())
                .unwrap(),
        )
        .await
        .unwrap();
    assert_eq!(response.status(), 404);
    assert_eq!(
        body_json(response).await,
        json!({"code": 404, "msg": "Not found"})
    );
}
