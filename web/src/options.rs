use crate::AtlasContext;
use async_trait::async_trait;
use atlas_common::{AtlasError, AtlasResult, Response};
use std::{sync::Arc, time::Duration};

#[derive(Clone)]
pub struct WebOptions {
    pub enabled: bool,
    pub response: ResponseOptions,
    pub cors: CorsOptions,
    pub auth: AuthOptions,
    pub context_provider: Option<crate::ContextProvider>,
    pub context_loaders: Vec<Arc<dyn crate::ContextLoader>>,
    pub context_customizers: Vec<Arc<dyn crate::ContextCustomizer>>,
    pub permission_checker: Option<Arc<dyn PermissionChecker>>,
    pub error_resolvers: Vec<Arc<dyn ErrorResolver>>,
}

impl Default for WebOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            response: ResponseOptions::default(),
            cors: CorsOptions::default(),
            auth: AuthOptions::default(),
            context_provider: None,
            context_loaders: vec![],
            context_customizers: vec![],
            permission_checker: None,
            error_resolvers: vec![],
        }
    }
}

#[derive(Debug, Clone)]
pub struct ResponseOptions {
    pub wrap: bool,
    pub not_wrap_prefixes: Vec<String>,
}
impl Default for ResponseOptions {
    fn default() -> Self {
        Self {
            wrap: true,
            not_wrap_prefixes: vec!["/actuator".into(), "/metrics".into(), "/healthz".into()],
        }
    }
}

#[derive(Debug, Clone)]
pub struct CorsOptions {
    pub enabled: bool,
    pub path_pattern: String,
    pub allowed_origin_patterns: Vec<String>,
    pub allowed_methods: Vec<String>,
    pub allowed_headers: Vec<String>,
    pub exposed_headers: Vec<String>,
    pub allow_credentials: bool,
    pub max_age: Duration,
}
impl Default for CorsOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            path_pattern: "/**".into(),
            allowed_origin_patterns: vec!["*".into()],
            allowed_methods: ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"]
                .iter()
                .map(|v| (*v).into())
                .collect(),
            allowed_headers: vec!["*".into()],
            exposed_headers: vec!["*".into()],
            allow_credentials: false,
            max_age: Duration::from_secs(1800),
        }
    }
}

#[derive(Debug, Clone)]
pub struct AuthOptions {
    pub enabled: bool,
    pub required_by_default: bool,
    pub token_headers: Vec<String>,
    pub admin_token_headers: Vec<String>,
    pub excluded_patterns: Vec<String>,
    pub jwt_secret: Option<String>,
}
impl Default for AuthOptions {
    fn default() -> Self {
        Self {
            enabled: true,
            required_by_default: false,
            token_headers: ["token", "authorization", "accesstoken"]
                .iter()
                .map(|v| (*v).into())
                .collect(),
            admin_token_headers: vec!["admintoken".into()],
            excluded_patterns: ["/favicon.ico", "*.css", "*.js", "*.png", "*.jpg", "*.jpeg"]
                .iter()
                .map(|v| (*v).into())
                .collect(),
            jwt_secret: None,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct AuthRule {
    pub domains: Vec<String>,
    pub permissions: Vec<String>,
}

#[async_trait]
pub trait PermissionChecker: Send + Sync {
    async fn is_permitted(&self, context: &AtlasContext, permissions: &[String]) -> bool;
}

#[async_trait]
pub trait ErrorResolver: Send + Sync {
    async fn resolve(
        &self,
        request: &crate::WebRequest,
        error: &AtlasError,
    ) -> Option<Response<serde_json::Value>>;
}

pub fn auth() -> AuthRule {
    AuthRule::default()
}
pub fn cors() -> CorsOptions {
    CorsOptions::default()
}
pub fn response() -> ResponseOptions {
    ResponseOptions::default()
}

impl WebOptions {
    /// Read the Java Atlas `framework.web` namespace from a JSON/YAML value.
    /// Function and trait extension points remain programmatic by design.
    pub fn from_value(root: serde_json::Value) -> AtlasResult<Self> {
        let value = root
            .get("framework")
            .and_then(|v| v.get("web"))
            .cloned()
            .unwrap_or(root);
        let mut options = Self::default();
        let object = value
            .as_object()
            .ok_or_else(|| AtlasError::new("framework.web must be an object"))?;
        if let Some(value) = object.get("enabled").and_then(|v| v.as_bool()) {
            options.enabled = value;
        }
        if let Some(response) = object.get("response").and_then(|v| v.as_object()) {
            if let Some(value) = response.get("wrap").and_then(|v| v.as_bool()) {
                options.response.wrap = value;
            }
            if let Some(value) = response
                .get("not-wrap")
                .or_else(|| response.get("not_wrap"))
                .and_then(as_strings)
            {
                options.response.not_wrap_prefixes = value;
            }
        }
        if let Some(cors) = object.get("cors").and_then(|v| v.as_object()) {
            if let Some(value) = cors.get("enabled").and_then(|v| v.as_bool()) {
                options.cors.enabled = value;
            }
            if let Some(value) = cors
                .get("path-pattern")
                .or_else(|| cors.get("path_pattern"))
                .and_then(|v| v.as_str())
            {
                options.cors.path_pattern = value.into();
            }
            for (target, names) in [
                (
                    &mut options.cors.allowed_origin_patterns,
                    &["allowed-origin-patterns", "allowed_origin_patterns"] as &[&str],
                ),
                (
                    &mut options.cors.allowed_methods,
                    &["allowed-methods", "allowed_methods"],
                ),
                (
                    &mut options.cors.allowed_headers,
                    &["allowed-headers", "allowed_headers"],
                ),
                (
                    &mut options.cors.exposed_headers,
                    &["exposed-headers", "exposed_headers"],
                ),
            ] {
                if let Some(value) = names
                    .iter()
                    .find_map(|name| cors.get(*name))
                    .and_then(as_strings)
                {
                    *target = value;
                }
            }
            if let Some(value) = cors
                .get("allow-credentials")
                .or_else(|| cors.get("allow_credentials"))
                .and_then(|v| v.as_bool())
            {
                options.cors.allow_credentials = value;
            }
            if let Some(value) = cors
                .get("max-age")
                .or_else(|| cors.get("max_age"))
                .and_then(|v| v.as_u64())
            {
                options.cors.max_age = Duration::from_secs(value);
            }
        }
        if let Some(auth) = object.get("auth").and_then(|v| v.as_object()) {
            if let Some(value) = auth
                .get("required-by-default")
                .or_else(|| auth.get("required_by_default"))
                .and_then(|v| v.as_bool())
            {
                options.auth.required_by_default = value;
            }
            for (target, names) in [
                (
                    &mut options.auth.token_headers,
                    &["token-headers", "token_headers"] as &[&str],
                ),
                (
                    &mut options.auth.admin_token_headers,
                    &["admin-token-headers", "admin_token_headers"],
                ),
            ] {
                if let Some(value) = names
                    .iter()
                    .find_map(|name| auth.get(*name))
                    .and_then(as_strings)
                {
                    *target = value;
                }
            }
            if let Some(secret) = auth
                .get("jwt")
                .and_then(|v| v.as_object())
                .and_then(|v| v.get("secret"))
                .and_then(|v| v.as_str())
            {
                options.auth.jwt_secret = Some(secret.into());
            }
        }
        Ok(options)
    }

    pub fn from_yaml_str(text: &str) -> AtlasResult<Self> {
        Self::from_value(atlas_common::config::parse_yaml(text)?)
    }
}

fn as_strings(value: &serde_json::Value) -> Option<Vec<String>> {
    value
        .as_array()
        .map(|values| {
            values
                .iter()
                .filter_map(|v| v.as_str().map(str::to_string))
                .collect()
        })
        .or_else(|| value.as_str().map(|v| vec![v.to_string()]))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn parses_java_framework_web_namespace() {
        let options = WebOptions::from_yaml_str("framework:\n  web:\n    response:\n      wrap: false\n      not-wrap: [/actuator]\n    cors:\n      path-pattern: /api/**\n      allow-credentials: true\n    auth:\n      jwt:\n        secret: test-secret\n").unwrap();
        assert!(!options.response.wrap);
        assert_eq!(options.cors.path_pattern, "/api/**");
        assert!(options.cors.allow_credentials);
        assert_eq!(options.auth.jwt_secret.as_deref(), Some("test-secret"));
    }
}
