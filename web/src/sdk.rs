use crate::{context::*, options::*, response};
use atlas_common::{AtlasError, Response, UNAUTHORIZED_CODE};
use axum::{
    body::Body,
    http::{header, Request, StatusCode},
    response::Response as AxumResponse,
    Router,
};
use futures_util::future::BoxFuture;
use std::{
    convert::Infallible,
    sync::Arc,
    task::{Context, Poll},
};
use tower::{Layer, Service};

pub type WebSdk = AtlasWeb;

#[derive(Clone)]
pub struct AtlasWeb {
    options: Arc<WebOptions>,
}

impl AtlasWeb {
    pub fn new(options: WebOptions) -> Self {
        Self {
            options: Arc::new(options),
        }
    }
    pub fn default_sdk() -> Self {
        Self::new(WebOptions::default())
    }
    pub fn options(&self) -> &WebOptions {
        &self.options
    }

    /// Install the Atlas middleware as one ordinary Tower layer around an
    /// Axum router. Axum remains the only HTTP runtime and extractor model.
    pub fn install(&self, router: Router) -> Router {
        router.layer(AtlasLayer {
            sdk: Arc::new(self.clone()),
        })
    }

    /// Apply authentication to a route group. Build the context with
    /// `install` on the enclosing router, as in `sdk.install(router)`, then
    /// apply this helper to the protected group.
    pub fn require_auth(&self, router: Router, rule: AuthRule) -> Router {
        router.layer(AuthLayer {
            sdk: Arc::new(self.clone()),
            rule,
        })
    }

    pub fn resolve_auth_token(&self, request: &WebRequest) -> AuthToken {
        resolve_token(
            request,
            &self.options.auth.admin_token_headers,
            &self.options.auth.token_headers,
        )
    }
}

pub fn domains(values: impl IntoIterator<Item = impl Into<String>>) -> impl FnOnce(&mut AuthRule) {
    move |rule| rule.domains.extend(values.into_iter().map(Into::into))
}
pub fn permissions(
    values: impl IntoIterator<Item = impl Into<String>>,
) -> impl FnOnce(&mut AuthRule) {
    move |rule| rule.permissions.extend(values.into_iter().map(Into::into))
}

#[derive(Clone)]
struct AtlasLayer {
    sdk: Arc<AtlasWeb>,
}
impl<S> Layer<S> for AtlasLayer {
    type Service = AtlasService<S>;
    fn layer(&self, inner: S) -> Self::Service {
        AtlasService {
            inner,
            sdk: self.sdk.clone(),
        }
    }
}
#[derive(Clone)]
struct AtlasService<S> {
    inner: S,
    sdk: Arc<AtlasWeb>,
}

impl<S> Service<Request<Body>> for AtlasService<S>
where
    S: Service<Request<Body>, Response = AxumResponse, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send + 'static,
{
    type Response = AxumResponse;
    type Error = Infallible;
    type Future = BoxFuture<'static, Result<Self::Response, Self::Error>>;
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }
    fn call(&mut self, request: Request<Body>) -> Self::Future {
        let sdk = self.sdk.clone();
        let mut inner = self.inner.clone();
        Box::pin(async move {
            if !sdk.options.enabled {
                return inner.call(request).await;
            }
            let origin = request
                .headers()
                .get(header::ORIGIN)
                .and_then(|v| v.to_str().ok())
                .unwrap_or("")
                .to_string();
            if request.method() == axum::http::Method::OPTIONS
                && sdk.options.cors.enabled
                && cors_applies(request.uri().path(), &sdk.options.cors.path_pattern)
            {
                let mut response = AxumResponse::new(Body::empty());
                *response.status_mut() = StatusCode::NO_CONTENT;
                add_cors_headers(&mut response, &origin, request.headers(), &sdk.options.cors);
                return Ok(response);
            }
            let path = request.uri().path().to_string();
            let web_request = WebRequest::from_request(&request);
            let context = match build_context(&sdk, web_request.clone()).await {
                Ok(context) => context,
                Err(error) => return Ok(resolve_error(&sdk, &web_request, error).await),
            };
            if sdk.options.auth.enabled
                && sdk.options.auth.required_by_default
                && !path_excluded(&path, &sdk.options.auth.excluded_patterns)
                && context.uid.trim().is_empty()
            {
                return Ok(response::error_response(
                    StatusCode::OK,
                    Response::<serde_json::Value>::failure(UNAUTHORIZED_CODE, "Unauthorized"),
                ));
            }
            let mut request = request;
            request.extensions_mut().insert(Arc::new(context));
            let mut response = response::normalize_failure(inner.call(request).await?).await;
            if sdk.options.cors.enabled && cors_applies(&path, &sdk.options.cors.path_pattern) {
                add_cors_headers(
                    &mut response,
                    &origin,
                    &http::HeaderMap::new(),
                    &sdk.options.cors,
                );
            }
            Ok(response::wrap_response(
                &path,
                response,
                sdk.options.response.wrap,
                &sdk.options.response.not_wrap_prefixes,
            )
            .await)
        })
    }
}

#[derive(Clone)]
struct AuthLayer {
    sdk: Arc<AtlasWeb>,
    rule: AuthRule,
}
impl<S> Layer<S> for AuthLayer {
    type Service = AuthService<S>;
    fn layer(&self, inner: S) -> Self::Service {
        AuthService {
            inner,
            sdk: self.sdk.clone(),
            rule: self.rule.clone(),
        }
    }
}
#[derive(Clone)]
struct AuthService<S> {
    inner: S,
    sdk: Arc<AtlasWeb>,
    rule: AuthRule,
}
impl<S> Service<Request<Body>> for AuthService<S>
where
    S: Service<Request<Body>, Response = AxumResponse, Error = Infallible> + Clone + Send + 'static,
    S::Future: Send + 'static,
{
    type Response = AxumResponse;
    type Error = Infallible;
    type Future = BoxFuture<'static, Result<Self::Response, Self::Error>>;
    fn poll_ready(&mut self, cx: &mut Context<'_>) -> Poll<Result<(), Self::Error>> {
        self.inner.poll_ready(cx)
    }
    fn call(&mut self, request: Request<Body>) -> Self::Future {
        let sdk = self.sdk.clone();
        let rule = self.rule.clone();
        let mut inner = self.inner.clone();
        Box::pin(async move {
            if !sdk.options.enabled || !sdk.options.auth.enabled {
                return inner.call(request).await;
            }
            let context = request
                .extensions()
                .get::<Arc<AtlasContext>>()
                .cloned()
                .unwrap_or_else(|| Arc::new(AtlasContext::default()));
            if context.uid.trim().is_empty() {
                return Ok(response::error_response(
                    StatusCode::OK,
                    Response::<serde_json::Value>::failure(UNAUTHORIZED_CODE, "Unauthorized"),
                ));
            }
            if !rule.domains.is_empty()
                && !rule.domains.iter().any(|domain| domain == &context.domain)
            {
                return Ok(response::error_response(
                    StatusCode::OK,
                    Response::<serde_json::Value>::failure(
                        UNAUTHORIZED_CODE,
                        "Invalid domain visit",
                    ),
                ));
            }
            if !rule.permissions.is_empty() {
                let permitted = match sdk.options.permission_checker.as_ref() {
                    Some(checker) => checker.is_permitted(&context, &rule.permissions).await,
                    None => false,
                };
                if !permitted {
                    return Ok(response::error_response(
                        StatusCode::OK,
                        Response::<serde_json::Value>::failure(UNAUTHORIZED_CODE, "No permission"),
                    ));
                }
            }
            inner.call(request).await
        })
    }
}

async fn build_context(
    sdk: &AtlasWeb,
    web_request: WebRequest,
) -> Result<AtlasContext, AtlasError> {
    let mut context = sdk
        .options
        .context_provider
        .as_ref()
        .map(|provider| provider(&web_request))
        .unwrap_or_default();
    context.request = Some(web_request.clone());
    context.ip = web_request.remote_ip.clone();
    context.os = web_request.header("os").to_string();
    context.os_version = web_request.header("osv").to_string();
    context.app_version = web_request.header("av").to_string();
    context.app_tag = web_request.header("apptag").to_string();
    context.simply_args = web_request
        .query
        .iter()
        .map(|(key, value)| format!("{key}={value}"))
        .collect::<Vec<_>>()
        .join("&");
    normalize_locale(&mut context, &web_request);
    for loader in &sdk.options.context_loaders {
        loader.load(&mut context, &web_request).await?;
    }
    for customizer in &sdk.options.context_customizers {
        customizer.customize(&mut context, &web_request).await?;
    }
    Ok(context)
}

fn add_cors_headers(
    response: &mut AxumResponse,
    origin: &str,
    request_headers: &http::HeaderMap,
    cors: &CorsOptions,
) {
    if origin.is_empty() || !origin_allowed(origin, &cors.allowed_origin_patterns) {
        return;
    }
    let headers = response.headers_mut();
    if let Ok(value) = origin.parse() {
        headers.insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, value);
    }
    headers.insert(header::VARY, header::HeaderValue::from_static("Origin"));
    if let Ok(value) = cors.allowed_methods.join(", ").parse() {
        headers.insert(header::ACCESS_CONTROL_ALLOW_METHODS, value);
    }
    let requested = request_headers
        .get(header::ACCESS_CONTROL_REQUEST_HEADERS)
        .and_then(|v| v.to_str().ok());
    let allow_headers = if cors.allowed_headers.iter().any(|v| v == "*") {
        requested.unwrap_or("*").to_string()
    } else {
        cors.allowed_headers.join(", ")
    };
    if let Ok(value) = allow_headers.parse() {
        headers.insert(header::ACCESS_CONTROL_ALLOW_HEADERS, value);
    }
    if let Ok(value) = cors.exposed_headers.join(", ").parse() {
        headers.insert(header::ACCESS_CONTROL_EXPOSE_HEADERS, value);
    }
    if cors.allow_credentials {
        headers.insert(
            header::ACCESS_CONTROL_ALLOW_CREDENTIALS,
            header::HeaderValue::from_static("true"),
        );
    }
    if let Ok(value) = cors.max_age.as_secs().to_string().parse() {
        headers.insert(header::ACCESS_CONTROL_MAX_AGE, value);
    }
}
fn origin_allowed(origin: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pattern| {
        pattern == "*"
            || pattern == origin
            || (pattern.starts_with("*.")
                && origin
                    .split("://")
                    .last()
                    .unwrap_or(origin)
                    .ends_with(&pattern[1..]))
    })
}

fn cors_applies(path: &str, pattern: &str) -> bool {
    if pattern == "/**" || pattern == "*" {
        return true;
    }
    if let Some(prefix) = pattern.strip_suffix("/**") {
        return path.starts_with(prefix);
    }
    path == pattern
}

async fn resolve_error(sdk: &AtlasWeb, request: &WebRequest, error: AtlasError) -> AxumResponse {
    for resolver in &sdk.options.error_resolvers {
        if let Some(value) = resolver.resolve(request, &error).await {
            return response::error_response(StatusCode::OK, value);
        }
    }
    response::error_response(StatusCode::OK, error.response())
}
fn path_excluded(path: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pattern| {
        if let Some(suffix) = pattern.strip_prefix("*.") {
            path.ends_with(suffix)
        } else if let Some(prefix) = pattern.strip_suffix("/**") {
            path.starts_with(prefix)
        } else if let Some(prefix) = pattern.strip_suffix('*') {
            path.starts_with(prefix)
        } else {
            path == pattern
        }
    })
}
pub fn auth_rule(options: &[fn(&mut AuthRule)]) -> AuthRule {
    let mut rule = AuthRule::default();
    for option in options {
        option(&mut rule);
    }
    rule
}
