//! Redis configuration and key conventions used by Atlas.
use atlas_common::{AtlasError, AtlasResult};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct RedisConfig {
    #[serde(default)]
    pub enabled: bool,
    pub addr: String,
    pub host: String,
    pub port: u16,
    pub database: i64,
    pub username: Option<String>,
    pub password: Option<String>,
    #[serde(alias = "key-prefix", default)]
    pub key_prefix: String,
    #[serde(alias = "client-name", default)]
    pub client_name: Option<String>,
    #[serde(alias = "shutdown-timeout", default)]
    pub shutdown_timeout_ms: u64,
    #[serde(alias = "ssl-enabled", default)]
    pub ssl_enabled: bool,
    #[serde(alias = "ssl-verify-peer", default = "default_true")]
    pub ssl_verify_peer: bool,
    #[serde(alias = "ssl-start-tls", default)]
    pub ssl_start_tls: bool,
    pub connect_timeout_ms: u64,
    pub timeout_ms: u64,
    pub max_active: u32,
    pub max_idle: u32,
    pub min_idle: u32,
    pub max_wait_ms: u64,
    pub pool_enabled: bool,
    pub time_between_eviction_runs_ms: u64,
    pub tls: bool,
}

impl Default for RedisConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            addr: String::new(),
            host: "127.0.0.1".into(),
            port: 6379,
            database: 0,
            username: None,
            password: None,
            key_prefix: String::new(),
            client_name: None,
            shutdown_timeout_ms: 100,
            ssl_enabled: false,
            ssl_verify_peer: true,
            ssl_start_tls: false,
            connect_timeout_ms: 10_000,
            timeout_ms: 5_000,
            max_active: 8,
            max_idle: 8,
            min_idle: 0,
            max_wait_ms: u64::MAX,
            pool_enabled: true,
            time_between_eviction_runs_ms: u64::MAX,
            tls: false,
        }
    }
}

fn default_true() -> bool {
    true
}

impl RedisConfig {
    pub fn from_value(root: serde_json::Value) -> AtlasResult<Self> {
        let value = root
            .get("framework")
            .and_then(|v| v.get("redis"))
            .cloned()
            .unwrap_or(root);
        let mut value = value;
        if let Some(object) = value.as_object_mut() {
            for key in [
                "connect-timeout",
                "timeout",
                "shutdown-timeout",
                "max-wait",
                "time-between-eviction-runs",
            ] {
                if let Some(raw) = object
                    .get(key)
                    .and_then(|v| v.as_str())
                    .map(parse_duration_ms)
                {
                    object.insert(
                        format!("{key}_ms").replace('-', "_"),
                        serde_json::Value::from(raw),
                    );
                }
            }
            if let Some(value) = object.remove("key-prefix") {
                object.insert("key_prefix".into(), value);
            }
            if let Some(ssl) = object.get("ssl").and_then(|v| v.as_object()).cloned() {
                if let Some(value) = ssl.get("enabled") {
                    object.insert("ssl_enabled".into(), value.clone());
                }
                if let Some(value) = ssl.get("verify-peer").or_else(|| ssl.get("verify_peer")) {
                    object.insert("ssl_verify_peer".into(), value.clone());
                }
                if let Some(value) = ssl.get("start-tls").or_else(|| ssl.get("start_tls")) {
                    object.insert("ssl_start_tls".into(), value.clone());
                }
            }
            if let Some(pool) = object.get("pool").and_then(|v| v.as_object()).cloned() {
                for (source, target) in [
                    ("enabled", "pool_enabled"),
                    ("max-active", "max_active"),
                    ("max-idle", "max_idle"),
                    ("min-idle", "min_idle"),
                ] {
                    if let Some(value) = pool.get(source) {
                        object.insert(target.into(), value.clone());
                    }
                }
                for (source, target) in [
                    ("max-wait", "max_wait_ms"),
                    (
                        "time-between-eviction-runs",
                        "time_between_eviction_runs_ms",
                    ),
                ] {
                    if let Some(value) = pool
                        .get(source)
                        .and_then(|v| v.as_str())
                        .map(parse_duration_ms)
                    {
                        object.insert(target.into(), serde_json::Value::from(value));
                    }
                }
            }
        }
        let mut config: Self = serde_json::from_value(value)
            .map_err(|e| AtlasError::new(format!("invalid framework.redis configuration: {e}")))?;
        if config.addr.is_empty() {
            config.addr = format!("{}:{}", config.host, config.port);
        }
        Ok(config)
    }
    pub fn from_yaml_str(text: &str) -> AtlasResult<Self> {
        Self::from_value(atlas_common::config::parse_yaml(text)?)
    }
    pub fn from_yaml_file(path: impl AsRef<std::path::Path>) -> AtlasResult<Self> {
        Self::from_value(atlas_common::config::load_yaml_file(path)?)
    }
    pub fn is_enabled(&self) -> bool {
        self.enabled
    }
    pub fn url(&self) -> String {
        let scheme = if self.tls { "rediss" } else { "redis" };
        format!("{scheme}://{}", self.addr)
    }
}

fn parse_duration_ms(value: &str) -> u64 {
    let value = value.trim();
    if let Some(v) = value.strip_suffix("ms") {
        v.trim().parse().unwrap_or(0)
    } else if let Some(v) = value.strip_suffix('s') {
        v.trim().parse::<u64>().unwrap_or(0).saturating_mul(1000)
    } else {
        value.parse().unwrap_or(0)
    }
}

#[derive(Debug, Clone)]
pub struct KeyBuilder {
    prefix: String,
}
impl KeyBuilder {
    pub fn new(prefix: impl Into<String>) -> Self {
        Self {
            prefix: prefix.into().trim_end_matches(':').to_string(),
        }
    }
    pub fn build(&self, parts: impl IntoIterator<Item = impl AsRef<str>>) -> String {
        let mut values = Vec::new();
        if !self.prefix.is_empty() {
            values.push(self.prefix.clone());
        }
        values.extend(parts.into_iter().map(|part| part.as_ref().to_string()));
        values.join(":")
    }
}

/// Minimal Redis operation seam. A production adapter can implement it with
/// `redis-rs`/Lettuce-compatible clients; tests and local examples can use the
/// included in-memory implementation without starting Redis.
pub trait RedisClient: Send + Sync {
    fn set(&self, key: &str, value: Vec<u8>) -> AtlasResult<()>;
    fn set_ex(&self, key: &str, value: Vec<u8>, ttl: Duration) -> AtlasResult<()>;
    fn get(&self, key: &str) -> AtlasResult<Option<Vec<u8>>>;
    fn delete(&self, key: &str) -> AtlasResult<bool>;
}

#[derive(Clone, Default)]
pub struct MemoryRedis {
    values: Arc<Mutex<HashMap<String, (Vec<u8>, Option<Instant>)>>>,
}
impl MemoryRedis {
    pub fn new() -> Self {
        Self::default()
    }
    fn purge(&self, key: &str) {
        if let Ok(mut values) = self.values.lock() {
            if values
                .get(key)
                .and_then(|(_, expiry)| *expiry)
                .is_some_and(|expiry| expiry <= Instant::now())
            {
                values.remove(key);
            }
        }
    }
}
impl RedisClient for MemoryRedis {
    fn set(&self, key: &str, value: Vec<u8>) -> AtlasResult<()> {
        self.values
            .lock()
            .map_err(|_| AtlasError::new("Redis lock poisoned"))?
            .insert(key.into(), (value, None));
        Ok(())
    }
    fn set_ex(&self, key: &str, value: Vec<u8>, ttl: Duration) -> AtlasResult<()> {
        self.values
            .lock()
            .map_err(|_| AtlasError::new("Redis lock poisoned"))?
            .insert(key.into(), (value, Some(Instant::now() + ttl)));
        Ok(())
    }
    fn get(&self, key: &str) -> AtlasResult<Option<Vec<u8>>> {
        self.purge(key);
        Ok(self
            .values
            .lock()
            .map_err(|_| AtlasError::new("Redis lock poisoned"))?
            .get(key)
            .map(|(value, _)| value.clone()))
    }
    fn delete(&self, key: &str) -> AtlasResult<bool> {
        Ok(self
            .values
            .lock()
            .map_err(|_| AtlasError::new("Redis lock poisoned"))?
            .remove(key)
            .is_some())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn key_prefix_is_centralized() {
        assert_eq!(
            KeyBuilder::new("atlas:").build(["user", "1"]),
            "atlas:user:1"
        );
    }
    #[test]
    fn config_maps_java_pool_and_duration_names() {
        let config = RedisConfig::from_yaml_str("framework:\n  redis:\n    enabled: true\n    host: redis.local\n    port: 6380\n    connect-timeout: 2s\n    pool:\n      max-active: 32\n").unwrap();
        assert_eq!(config.addr, "redis.local:6380");
        assert_eq!(config.connect_timeout_ms, 2000);
        assert_eq!(config.max_active, 32);
    }
    #[test]
    fn memory_client_supports_basic_operations() {
        let client = MemoryRedis::new();
        client.set("k", b"v".to_vec()).unwrap();
        assert_eq!(client.get("k").unwrap(), Some(b"v".to_vec()));
        assert!(client.delete("k").unwrap());
    }
}
