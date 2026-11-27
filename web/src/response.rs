use atlas_common::{AtlasError, Response, SYSTEM_ERROR_CODE};
use axum::{
    body::Body,
    http::{header, HeaderValue, StatusCode},
    response::Response as AxumResponse,
};
use http_body_util::BodyExt;
use serde_json::Value;

/// Axum-friendly wrapper for the shared Atlas exception. Rust's orphan rules
/// prevent implementing Axum's `IntoResponse` directly for a type from the
/// common crate, so handlers can return `Result<T, WebError>`.
#[derive(Debug)]
pub struct WebError(pub AtlasError);
impl From<AtlasError> for WebError {
    fn from(error: AtlasError) -> Self {
        Self(error)
    }
}
impl std::fmt::Display for WebError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0.fmt(f)
    }
}
impl std::error::Error for WebError {}
impl axum::response::IntoResponse for WebError {
    fn into_response(self) -> AxumResponse {
        error_response(StatusCode::OK, self.0.response())
    }
}

pub(crate) async fn wrap_response(
    path: &str,
    mut response: AxumResponse,
    wrap: bool,
    excluded: &[String],
) -> AxumResponse {
    if !wrap {
        return response;
    }
    let status = response.status();
    let content_type = response
        .headers()
        .get(header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .unwrap_or("")
        .to_string();
    let collected = match response.body_mut().collect().await {
        Ok(c) => c,
        Err(_) => return response,
    };
    let bytes = collected.to_bytes();
    if !should_wrap(path, status, &content_type, &bytes, excluded) {
        return AxumResponse::from_parts(response.into_parts().0, Body::from(bytes));
    }
    let data = if content_type.contains("json") {
        serde_json::from_slice::<Value>(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).to_string()))
    } else {
        Value::String(String::from_utf8_lossy(&bytes).to_string())
    };
    let body = serde_json::to_vec(&Response::success(data))
        .unwrap_or_else(|_| b"{\"code\":-90,\"msg\":\"Internal server error\"}".to_vec());
    let (mut parts, _) = response.into_parts();
    parts.headers.insert(
        header::CONTENT_TYPE,
        HeaderValue::from_static("application/json; charset=utf-8"),
    );
    parts.headers.remove(header::CONTENT_LENGTH);
    AxumResponse::from_parts(parts, Body::from(body))
}

pub(crate) fn error_response(status: StatusCode, response: Response<Value>) -> AxumResponse {
    let body = serde_json::to_vec(&response)
        .unwrap_or_else(|_| b"{\"code\":-90,\"msg\":\"Internal server error\"}".to_vec());
    AxumResponse::builder()
        .status(status)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(body))
        .unwrap()
}

fn should_wrap(
    path: &str,
    status: StatusCode,
    content_type: &str,
    body: &[u8],
    excluded: &[String],
) -> bool {
    if body.is_empty() || !status.is_success() {
        return false;
    }
    if excluded
        .iter()
        .any(|p| !p.is_empty() && path.starts_with(p))
    {
        return false;
    }
    if content_type.contains("text/event-stream") || content_type.contains("octet-stream") {
        return false;
    }
    if let Ok(value) = serde_json::from_slice::<Value>(body) {
        if value.get("code").is_some()
            && (value.get("msg").is_some() || value.get("data").is_some())
        {
            return false;
        }
    }
    true
}

pub fn ok<T: serde::Serialize>(data: T) -> AxumResponse {
    let body = serde_json::to_vec(&Response::success(data)).unwrap();
    AxumResponse::builder()
        .status(StatusCode::OK)
        .header(header::CONTENT_TYPE, "application/json; charset=utf-8")
        .body(Body::from(body))
        .unwrap()
}
pub fn fail(code: i32, message: impl Into<String>) -> AxumResponse {
    error_response(StatusCode::OK, Response::<Value>::failure(code, message))
}
pub fn internal_error() -> AxumResponse {
    error_response(
        StatusCode::OK,
        Response::<Value>::failure(SYSTEM_ERROR_CODE, "Internal server error"),
    )
}

pub(crate) async fn normalize_failure(mut response: AxumResponse) -> AxumResponse {
    let status = response.status();
    if status != StatusCode::NOT_FOUND && status != StatusCode::INTERNAL_SERVER_ERROR {
        return response;
    }
    let headers = response.headers().clone();
    let _ = response.body_mut().collect().await;
    let body = if status == StatusCode::NOT_FOUND {
        Response::<Value>::failure(404, "Not found")
    } else {
        Response::<Value>::failure(SYSTEM_ERROR_CODE, "Internal server error")
    };
    let mut normalized = error_response(
        if status == StatusCode::NOT_FOUND {
            StatusCode::NOT_FOUND
        } else {
            StatusCode::OK
        },
        body,
    );
    for (key, value) in headers {
        if let Some(key) = key {
            normalized.headers_mut().insert(key, value);
        }
    }
    normalized
}
