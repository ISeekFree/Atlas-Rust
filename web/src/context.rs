use async_trait::async_trait;
use atlas_auth::strip_bearer;
use atlas_common::AtlasResult;
use axum::{
    extract::FromRequestParts,
    http::{request::Parts, HeaderMap, Request, Uri},
    response::{IntoResponse, Response as AxumResponse},
};
use serde_json::Value;
use std::{collections::HashMap, net::SocketAddr, sync::Arc, time::SystemTime};

/// Transport-neutral view consumed by loaders. HTTP, gRPC and WebSocket
/// adapters can construct the same type, keeping token mapping in one place.
#[derive(Debug, Clone)]
pub struct WebRequest {
    pub headers: HeaderMap,
    pub query: HashMap<String, String>,
    pub remote_ip: String,
    pub method: String,
    pub path: String,
}

impl WebRequest {
    pub fn from_parts(parts: &Parts) -> Self {
        Self {
            headers: parts.headers.clone(),
            query: parse_query(parts.uri.query().unwrap_or_default()),
            remote_ip: resolve_client_ip(&parts.headers, None),
            method: parts.method.to_string(),
            path: parts.uri.path().to_string(),
        }
    }

    pub fn from_request(request: &Request<axum::body::Body>) -> Self {
        Self {
            headers: request.headers().clone(),
            query: parse_query(request.uri().query().unwrap_or_default()),
            remote_ip: resolve_client_ip(request.headers(), None),
            method: request.method().to_string(),
            path: request.uri().path().to_string(),
        }
    }

    pub fn header(&self, name: &str) -> &str {
        self.headers
            .get(name)
            .and_then(|v| v.to_str().ok())
            .unwrap_or("")
    }
    pub fn parameter(&self, name: &str) -> &str {
        self.query.get(name).map(String::as_str).unwrap_or("")
    }
}

fn parse_query(raw: &str) -> HashMap<String, String> {
    raw.split('&')
        .filter(|p| !p.is_empty())
        .filter_map(|part| {
            let (key, value) = part.split_once('=').unwrap_or((part, ""));
            Some((percent_decode(key), percent_decode(value)))
        })
        .collect()
}

fn percent_decode(value: &str) -> String {
    let mut output = String::with_capacity(value.len());
    let bytes = value.as_bytes();
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let Ok(decoded) = u8::from_str_radix(&value[index + 1..index + 3], 16) {
                output.push(decoded as char);
                index += 3;
                continue;
            }
        }
        output.push(bytes[index] as char);
        index += 1;
    }
    output.replace('+', " ")
}

/// Per-request state shared by HTTP, gRPC and WebSocket business code.
#[derive(Debug, Clone)]
pub struct AtlasContext {
    pub uid: String,
    pub ip: String,
    pub os: String,
    pub os_version: String,
    pub language: String,
    pub area: String,
    pub domain: String,
    pub session: String,
    pub expired_at: Option<SystemTime>,
    pub app_version: String,
    pub app_tag: String,
    pub simply_args: String,
    pub attributes: HashMap<String, Value>,
    pub request: Option<WebRequest>,
}

impl Default for AtlasContext {
    fn default() -> Self {
        Self {
            uid: String::new(),
            ip: String::new(),
            os: String::new(),
            os_version: String::new(),
            language: "en".into(),
            area: String::new(),
            domain: String::new(),
            session: String::new(),
            expired_at: None,
            app_version: String::new(),
            app_tag: String::new(),
            simply_args: String::new(),
            attributes: HashMap::new(),
            request: None,
        }
    }
}

impl AtlasContext {
    pub fn copy_to(&self, target: &mut AtlasContext) {
        if std::ptr::eq(self, target) {
            return;
        }
        target.uid = self.uid.clone();
        target.ip = self.ip.clone();
        target.os = self.os.clone();
        target.os_version = self.os_version.clone();
        target.language = self.language.clone();
        target.area = self.area.clone();
        target.domain = self.domain.clone();
        target.session = self.session.clone();
        target.expired_at = self.expired_at;
        target.app_version = self.app_version.clone();
        target.app_tag = self.app_tag.clone();
        target.simply_args = self.simply_args.clone();
        target.attributes = self.attributes.clone();
    }
    pub fn get_attribute(&self, key: &str) -> Option<&Value> {
        self.attributes.get(key)
    }
    pub fn set_attribute(&mut self, key: impl Into<String>, value: Value) {
        let key = key.into();
        if key.trim().is_empty() {
            return;
        }
        self.attributes.insert(key, value);
    }
    pub fn remove_attribute(&mut self, key: &str) {
        self.attributes.remove(key);
    }
    pub fn attribute_string(&self, key: &str) -> Option<&str> {
        self.get_attribute(key).and_then(Value::as_str)
    }
    pub fn server_name(&self) -> &str {
        self.request
            .as_ref()
            .map(|r| r.header("host"))
            .unwrap_or("")
    }
    pub fn is_ios(&self) -> bool {
        let value = format!("{}/{}", self.os, self.os_version).to_ascii_lowercase();
        ["iphone", "ipad", "ipod", "ios"]
            .iter()
            .any(|p| value.contains(p))
    }
    pub fn is_android(&self) -> bool {
        format!("{}/{}", self.os, self.os_version)
            .to_ascii_lowercase()
            .contains("android")
    }
    pub fn is_pc(&self) -> bool {
        !self.is_ios() && !self.is_android()
    }
}

/// The extension extractor used by handlers: `CurrentContext` is cheap to
/// clone because the middleware stores the request context in an `Arc`.
#[derive(Debug, Clone)]
pub struct CurrentContext(pub Arc<AtlasContext>);

#[derive(Debug)]
pub struct ContextRejection;
impl IntoResponse for ContextRejection {
    fn into_response(self) -> AxumResponse {
        (
            axum::http::StatusCode::INTERNAL_SERVER_ERROR,
            "web context is not installed",
        )
            .into_response()
    }
}

impl<S> FromRequestParts<S> for CurrentContext
where
    S: Send + Sync,
{
    type Rejection = ContextRejection;
    fn from_request_parts(
        parts: &mut Parts,
        _state: &S,
    ) -> impl std::future::Future<Output = Result<Self, Self::Rejection>> + Send {
        let context = parts.extensions.get::<Arc<AtlasContext>>().cloned();
        async move { context.map(Self).ok_or(ContextRejection) }
    }
}

/// Allocates a context before loaders run. Business projects can seed custom
/// attributes or return an application-specific context wrapper in an adapter.
pub type ContextProvider = Arc<dyn Fn(&WebRequest) -> AtlasContext + Send + Sync>;

#[async_trait]
pub trait ContextLoader: Send + Sync {
    async fn load(&self, context: &mut AtlasContext, request: &WebRequest) -> AtlasResult<()>;
}

#[async_trait]
impl<F, Fut> ContextLoader for F
where
    F: Fn(&mut AtlasContext, &WebRequest) -> Fut + Send + Sync,
    Fut: std::future::Future<Output = AtlasResult<()>> + Send,
{
    async fn load(&self, context: &mut AtlasContext, request: &WebRequest) -> AtlasResult<()> {
        (self)(context, request).await
    }
}

#[async_trait]
pub trait ContextCustomizer: Send + Sync {
    async fn customize(&self, context: &mut AtlasContext, request: &WebRequest) -> AtlasResult<()>;
}

#[async_trait]
impl<F, Fut> ContextCustomizer for F
where
    F: Fn(&mut AtlasContext, &WebRequest) -> Fut + Send + Sync,
    Fut: std::future::Future<Output = AtlasResult<()>> + Send,
{
    async fn customize(&self, context: &mut AtlasContext, request: &WebRequest) -> AtlasResult<()> {
        (self)(context, request).await
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthToken {
    pub value: String,
    pub admin: bool,
}
impl AuthToken {
    pub fn present(&self) -> bool {
        !self.value.trim().is_empty()
    }
}

/// Resolve admin headers before user headers and strip an optional Bearer
/// prefix. This is the one token lookup entry point for all transports.
pub fn resolve_token(
    request: &WebRequest,
    admin_headers: &[String],
    token_headers: &[String],
) -> AuthToken {
    for header in admin_headers {
        let value = request.header(header);
        if !value.trim().is_empty() {
            return AuthToken {
                value: strip_bearer(value),
                admin: true,
            };
        }
    }
    for header in token_headers {
        let value = request.header(header);
        if !value.trim().is_empty() {
            return AuthToken {
                value: strip_bearer(value),
                admin: false,
            };
        }
    }
    AuthToken {
        value: String::new(),
        admin: false,
    }
}

pub fn normalize_locale(context: &mut AtlasContext, request: &WebRequest) {
    let value = request
        .header("accept-language")
        .split(',')
        .next()
        .unwrap_or("en")
        .trim();
    let mut pieces = value.split(['-', '_']);
    context.language = pieces
        .next()
        .filter(|v| !v.is_empty())
        .unwrap_or("en")
        .to_ascii_lowercase();
    context.area = pieces.next().unwrap_or("").to_ascii_lowercase();
}

pub fn resolve_client_ip(headers: &HeaderMap, remote: Option<SocketAddr>) -> String {
    let forwarded = [
        "x-forwarded-for",
        "x-real-ip",
        "proxy-client-ip",
        "wl-proxy-client-ip",
    ];
    for key in forwarded {
        if let Some(value) = headers.get(key).and_then(|v| v.to_str().ok()) {
            let value = value.split(',').next().unwrap_or("").trim();
            if !value.is_empty() {
                return normalize_ip(value);
            }
        }
    }
    remote
        .map(|a| normalize_ip(&a.ip().to_string()))
        .unwrap_or_default()
}

fn normalize_ip(value: &str) -> String {
    let value = value.trim().trim_start_matches('[').trim_end_matches(']');
    match value {
        "::1" | "0:0:0:0:0:0:0:1" => "127.0.0.1".into(),
        value if value.starts_with("::ffff:") => value[7..].into(),
        value => value.into(),
    }
}

/// Context carried by an upgraded WebSocket session. The application owns the
/// actual socket; this helper keeps the same AtlasContext contract.
#[derive(Debug, Clone, Default)]
pub struct WebsocketContext {
    pub context: AtlasContext,
}

impl From<Request<axum::body::Body>> for WebRequest {
    fn from(request: Request<axum::body::Body>) -> Self {
        Self::from_parts(&request.into_parts().0)
    }
}

#[allow(dead_code)]
fn _uri(_: Uri) {}
