//! gRPC configuration and shared context metadata contracts.
//!
//! The crate intentionally leaves auth policy to the business service. It
//! supplies stable metadata names, named channel configuration, and a lazy
//! channel factory seam that can be backed by tonic in the consuming binary.
use atlas_common::{AtlasError, AtlasResult};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

pub const METADATA_ACCESS_TOKEN: &str = "accessToken";
pub const METADATA_AUTHORIZATION: &str = "authorization";
pub const METADATA_GRPC_TOKEN: &str = "grpcToken";
pub const METADATA_X_FORWARDED_FOR: &str = "x-forwarded-for";
pub const METADATA_X_REAL_IP: &str = "x-real-ip";

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct GrpcConfig {
    pub server: ServerOptions,
    pub client: ClientOptions,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ServerOptions {
    pub host: String,
    pub port: u16,
    pub enabled: bool,
    #[serde(alias = "reflection-enabled", default = "default_true")]
    pub reflection_enabled: bool,
    #[serde(alias = "health-enabled", default = "default_true")]
    pub health_enabled: bool,
}
impl Default for ServerOptions {
    fn default() -> Self {
        Self {
            host: "0.0.0.0".into(),
            port: 9090,
            enabled: true,
            reflection_enabled: true,
            health_enabled: true,
        }
    }
}
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ClientOptions {
    pub channels: HashMap<String, ChannelOptions>,
}
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct ChannelOptions {
    pub target: String,
    pub plaintext: bool,
    pub timeout_ms: u64,
    #[serde(alias = "max-inbound-message-size")]
    pub max_inbound_message_size: usize,
}
impl Default for ChannelOptions {
    fn default() -> Self {
        Self {
            target: String::new(),
            plaintext: true,
            timeout_ms: 5000,
            max_inbound_message_size: 4 * 1024 * 1024,
        }
    }
}
fn default_true() -> bool {
    true
}
impl GrpcConfig {
    pub fn from_value(root: serde_json::Value) -> AtlasResult<Self> {
        let value = root
            .get("framework")
            .and_then(|v| v.get("grpc"))
            .cloned()
            .unwrap_or(root);
        serde_json::from_value(value)
            .map_err(|e| AtlasError::new(format!("invalid framework.grpc configuration: {e}")))
    }
    pub fn from_yaml_str(text: &str) -> AtlasResult<Self> {
        Self::from_value(atlas_common::config::parse_yaml(text)?)
    }
    pub fn from_yaml_file(path: impl AsRef<std::path::Path>) -> AtlasResult<Self> {
        Self::from_value(atlas_common::config::load_yaml_file(path)?)
    }
}
impl ServerOptions {
    pub fn listen_address(&self) -> String {
        format!("{}:{}", self.host, self.port)
    }
}

/// gRPC calls reuse the same Atlas context as HTTP. An interceptor resolves
/// the context and attaches it to a call carrier; service code can read it via
/// `GrpcContext::current` after the carrier is entered.
#[derive(Debug, Clone)]
pub struct GrpcContext {
    pub context: atlas_web::AtlasContext,
}
impl GrpcContext {
    pub fn new(context: atlas_web::AtlasContext) -> Self {
        Self { context }
    }
    pub fn current(carrier: &GrpcContextCarrier) -> Option<atlas_web::AtlasContext> {
        carrier.context.clone()
    }
    pub fn attach(carrier: &mut GrpcContextCarrier, context: atlas_web::AtlasContext) {
        carrier.context = Some(context);
    }
}
#[derive(Debug, Clone, Default)]
pub struct GrpcContextCarrier {
    context: Option<atlas_web::AtlasContext>,
}

/// Converts gRPC metadata into the transport-neutral loader request.
pub fn metadata_request(
    metadata: impl IntoIterator<Item = (String, String)>,
    path: impl Into<String>,
) -> atlas_web::WebRequest {
    let mut headers = http::HeaderMap::new();
    for (key, value) in metadata {
        if let (Ok(name), Ok(value)) = (
            http::header::HeaderName::from_bytes(key.as_bytes()),
            http::HeaderValue::from_str(&value),
        ) {
            headers.insert(name, value);
        }
    }
    atlas_web::WebRequest {
        headers,
        query: Default::default(),
        remote_ip: String::new(),
        method: "grpc".into(),
        path: path.into(),
    }
}

pub trait GrpcConnection: Send + Sync {
    fn target(&self) -> &str;
}
pub trait ChannelConnector: Send + Sync {
    fn connect(&self, name: &str, options: &ChannelOptions)
        -> AtlasResult<Arc<dyn GrpcConnection>>;
}

#[derive(Clone, Default)]
pub struct ChannelFactory {
    channels: HashMap<String, ChannelOptions>,
    connections: Arc<Mutex<HashMap<String, Arc<dyn GrpcConnection>>>>,
}
impl ChannelFactory {
    pub fn new(options: ClientOptions) -> Self {
        Self {
            channels: options.channels,
            connections: Arc::new(Mutex::new(HashMap::new())),
        }
    }
    pub fn channel_options(&self, name: &str) -> AtlasResult<&ChannelOptions> {
        self.channels
            .get(name)
            .ok_or_else(|| AtlasError::new(format!("unknown gRPC channel {name:?}")))
    }
    pub fn names(&self) -> impl Iterator<Item = &String> {
        self.channels.keys()
    }
    /// Lazily opens and caches a named channel through the application's tonic
    /// connector. Defining configuration never dials a service.
    pub fn open(
        &self,
        name: &str,
        connector: &dyn ChannelConnector,
    ) -> AtlasResult<Arc<dyn GrpcConnection>> {
        if let Some(connection) = self
            .connections
            .lock()
            .map_err(|_| AtlasError::new("gRPC lock poisoned"))?
            .get(name)
            .cloned()
        {
            return Ok(connection);
        }
        let options = self.channel_options(name)?;
        let connection = connector.connect(name, options)?;
        self.connections
            .lock()
            .map_err(|_| AtlasError::new("gRPC lock poisoned"))?
            .insert(name.into(), connection.clone());
        Ok(connection)
    }
    pub fn normalize_target(target: &str) -> String {
        if target.contains("://") {
            target.into()
        } else {
            format!("static://{target}")
        }
    }
}

pub trait GrpcService: Send + Sync {
    fn service_name(&self) -> &str;
}
#[derive(Default)]
pub struct GrpcServer {
    services: Vec<Arc<dyn GrpcService>>,
    running: bool,
}
impl GrpcServer {
    pub fn register(&mut self, service: Arc<dyn GrpcService>) {
        self.services.push(service);
    }
    pub fn services(&self) -> &[Arc<dyn GrpcService>] {
        &self.services
    }
    pub fn start(&mut self, options: &ServerOptions) -> AtlasResult<()> {
        if !options.enabled {
            return Err(AtlasError::new("gRPC server is disabled"));
        }
        self.running = true;
        Ok(())
    }
    pub fn stop(&mut self) {
        self.running = false;
    }
    pub fn is_running(&self) -> bool {
        self.running
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn target_without_scheme_is_static() {
        assert_eq!(
            ChannelFactory::normalize_target("127.0.0.1:19090"),
            "static://127.0.0.1:19090"
        );
    }
    #[test]
    fn spring_yaml_shape_is_supported() {
        let config = GrpcConfig::from_yaml_str("framework:\n  grpc:\n    server:\n      port: 19090\n    client:\n      channels:\n        account:\n          target: account.internal:19091\n          plaintext: true\n").unwrap();
        assert_eq!(config.server.listen_address(), "0.0.0.0:19090");
        assert_eq!(
            ChannelFactory::normalize_target(&config.client.channels["account"].target),
            "static://account.internal:19091"
        );
    }

    struct Connection(String);
    impl GrpcConnection for Connection {
        fn target(&self) -> &str {
            &self.0
        }
    }
    struct Connector(std::sync::Arc<std::sync::atomic::AtomicUsize>);
    impl ChannelConnector for Connector {
        fn connect(
            &self,
            _name: &str,
            options: &ChannelOptions,
        ) -> AtlasResult<std::sync::Arc<dyn GrpcConnection>> {
            self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
            Ok(std::sync::Arc::new(Connection(
                ChannelFactory::normalize_target(&options.target),
            )))
        }
    }
    #[test]
    fn channels_are_lazy_and_cached() {
        let mut channels = HashMap::new();
        channels.insert(
            "account".into(),
            ChannelOptions {
                target: "account:1".into(),
                ..Default::default()
            },
        );
        let factory = ChannelFactory::new(ClientOptions { channels });
        let connector = Connector(std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0)));
        assert_eq!(connector.0.load(std::sync::atomic::Ordering::SeqCst), 0);
        let first = factory.open("account", &connector).unwrap();
        let second = factory.open("account", &connector).unwrap();
        assert!(std::sync::Arc::ptr_eq(&first, &second));
        assert_eq!(connector.0.load(std::sync::atomic::Ordering::SeqCst), 1);
    }
}
