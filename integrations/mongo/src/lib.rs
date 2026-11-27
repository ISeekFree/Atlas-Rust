//! MongoDB integration contracts matching Atlas' multi-cluster model.
//!
//! Configuration and routing are dependency-free so applications can parse
//! settings during startup without opening a socket. Enable a driver adapter
//! in the consuming application and use the registry's named datastore APIs.
use atlas_common::{AtlasError, AtlasResult};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MongoConfig {
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    #[serde(alias = "mongo-uri")]
    pub uri: Option<String>,
    pub database: Option<String>,
    #[serde(alias = "map-packages", default)]
    pub map_packages: Vec<String>,
    #[serde(alias = "auto-index")]
    pub auto_index: Option<bool>,
    pub clusters: HashMap<String, ClusterOptions>,
    pub datastores: HashMap<String, DatastoreOptions>,
}

impl Default for MongoConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            uri: Some("mongodb://127.0.0.1:27017".into()),
            database: Some("atlas".into()),
            map_packages: Vec::new(),
            auto_index: Some(true),
            clusters: HashMap::new(),
            datastores: HashMap::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct ClusterOptions {
    pub uri: String,
    #[serde(alias = "auto-index")]
    pub auto_index: Option<bool>,
    pub datastores: HashMap<String, DatastoreOptions>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct DatastoreOptions {
    pub cluster: Option<String>,
    pub database: String,
    #[serde(alias = "map-packages", default)]
    pub map_packages: Vec<String>,
    #[serde(alias = "auto-index")]
    pub auto_index: Option<bool>,
}

fn default_enabled() -> bool {
    true
}

impl MongoConfig {
    /// Load only `framework.mongo` from a JSON document. YAML users can
    /// deserialize their YAML with their chosen parser into `serde_json::Value`
    /// and call `from_value`; this keeps the core module lightweight.
    pub fn from_value(root: serde_json::Value) -> AtlasResult<Self> {
        let value = root
            .get("framework")
            .and_then(|v| v.get("mongo"))
            .cloned()
            .unwrap_or(root);
        serde_json::from_value(value)
            .map_err(|e| AtlasError::new(format!("invalid framework.mongo configuration: {e}")))
    }

    pub fn from_yaml_str(text: &str) -> AtlasResult<Self> {
        Self::from_value(atlas_common::config::parse_yaml(text)?)
    }
    pub fn from_yaml_file(path: impl AsRef<std::path::Path>) -> AtlasResult<Self> {
        Self::from_value(atlas_common::config::load_yaml_file(path)?)
    }

    pub fn effective_datastores(&self) -> AtlasResult<HashMap<String, ResolvedDatastore>> {
        let mut resolved = HashMap::new();
        for (name, options) in &self.datastores {
            let mut options = options.clone();
            if options.database.is_empty() {
                options.database = self.database.clone().unwrap_or_else(|| "atlas".into());
            }
            if options.map_packages.is_empty() {
                options.map_packages = self.map_packages.clone();
            }
            insert_datastore(&mut resolved, name, options, self.auto_index, None)?;
        }
        for (cluster_name, cluster) in &self.clusters {
            for (name, options) in &cluster.datastores {
                let mut options = options.clone();
                if options.map_packages.is_empty() {
                    options.map_packages = self.map_packages.clone();
                }
                insert_datastore(
                    &mut resolved,
                    name,
                    options,
                    self.auto_index.or(cluster.auto_index),
                    Some(cluster_name.clone()),
                )?;
            }
        }
        // Java Atlas preserves the legacy single-cluster contract: with no
        // explicit map, the configured `framework.mongo.database` is exposed
        // as the `default` datastore. A package mapping also enables it even
        // when named cluster entries are present.
        if (self.clusters.is_empty() && self.datastores.is_empty()) || !self.map_packages.is_empty()
        {
            if !resolved.contains_key("default") {
                let options = DatastoreOptions {
                    database: self.database.clone().unwrap_or_else(|| "atlas".into()),
                    map_packages: self.map_packages.clone(),
                    ..Default::default()
                };
                insert_datastore(
                    &mut resolved,
                    "default",
                    options,
                    self.auto_index,
                    Some("default".into()),
                )?;
            }
        }
        Ok(resolved)
    }
}

fn insert_datastore(
    target: &mut HashMap<String, ResolvedDatastore>,
    name: &str,
    options: DatastoreOptions,
    inherited_index: Option<bool>,
    cluster: Option<String>,
) -> AtlasResult<()> {
    if target.contains_key(name) {
        return Err(AtlasError::new(format!(
            "duplicate Mongo datastore {name:?}"
        )));
    }
    let cluster = options.cluster.or(cluster);
    target.insert(
        name.into(),
        ResolvedDatastore {
            name: name.into(),
            cluster,
            database: options.database,
            map_packages: options.map_packages,
            auto_index: options.auto_index.or(inherited_index).unwrap_or(false),
        },
    );
    Ok(())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ResolvedDatastore {
    pub name: String,
    pub cluster: Option<String>,
    pub database: String,
    pub map_packages: Vec<String>,
    pub auto_index: bool,
}

/// A driver-neutral registry. Driver adapters can associate their native
/// collection/datastore value with each name while retaining Atlas routing.
#[derive(Clone, Default)]
pub struct MongoRegistry<T> {
    values: Arc<HashMap<String, T>>,
    routes: Arc<HashMap<String, ResolvedDatastore>>,
}

impl<T> MongoRegistry<T> {
    pub fn new(config: &MongoConfig, values: HashMap<String, T>) -> AtlasResult<Self> {
        Ok(Self {
            values: Arc::new(values),
            routes: Arc::new(config.effective_datastores()?),
        })
    }
    pub fn get(&self, name: &str) -> AtlasResult<&T> {
        self.values
            .get(name)
            .ok_or_else(|| AtlasError::new(format!("unknown Mongo datastore {name:?}")))
    }
    pub fn route(&self, name: &str) -> AtlasResult<&ResolvedDatastore> {
        self.routes
            .get(name)
            .ok_or_else(|| AtlasError::new(format!("unknown Mongo datastore {name:?}")))
    }
}

pub trait EntityMetadata {
    fn mongo_datastore(&self) -> &str {
        "default"
    }
    fn mongo_collection(&self) -> &str;
    fn mongo_indexes(&self) -> Vec<IndexDefinition> {
        Vec::new()
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexDefinition {
    pub name: String,
    pub keys: Vec<(String, i32)>,
    pub unique: bool,
    pub sparse: bool,
    pub hidden: bool,
    pub expire_after_seconds: Option<u64>,
}
impl IndexDefinition {
    pub fn new(name: impl Into<String>, keys: Vec<(String, i32)>) -> Self {
        Self {
            name: name.into(),
            keys,
            unique: false,
            sparse: false,
            hidden: false,
            expire_after_seconds: None,
        }
    }
    pub fn unique(mut self) -> Self {
        self.unique = true;
        self
    }
    pub fn ttl(mut self, seconds: u64) -> Self {
        self.expire_after_seconds = Some(seconds);
        self
    }
    pub fn asc(field: impl Into<String>) -> (String, i32) {
        (field.into(), 1)
    }
    pub fn desc(field: impl Into<String>) -> (String, i32) {
        (field.into(), -1)
    }
}

/// A small synchronous backend contract. The framework owns routing and index
/// declarations; a Mongo driver adapter only implements these four operations.
pub trait MongoBackend: Send + Sync {
    fn insert(
        &self,
        datastore: &str,
        collection: &str,
        id: &str,
        document: serde_json::Value,
    ) -> AtlasResult<()>;
    fn find(
        &self,
        datastore: &str,
        collection: &str,
        id: &str,
    ) -> AtlasResult<Option<serde_json::Value>>;
    fn delete(&self, datastore: &str, collection: &str, id: &str) -> AtlasResult<bool>;
    fn ensure_indexes(
        &self,
        datastore: &str,
        collection: &str,
        indexes: &[IndexDefinition],
    ) -> AtlasResult<()>;
}

#[derive(Clone, Default)]
pub struct MemoryMongo {
    values: Arc<Mutex<HashMap<(String, String, String), serde_json::Value>>>,
    indexes: Arc<Mutex<HashMap<(String, String), Vec<IndexDefinition>>>>,
}
impl MongoBackend for MemoryMongo {
    fn insert(
        &self,
        datastore: &str,
        collection: &str,
        id: &str,
        document: serde_json::Value,
    ) -> AtlasResult<()> {
        self.values
            .lock()
            .map_err(|_| AtlasError::new("Mongo lock poisoned"))?
            .insert((datastore.into(), collection.into(), id.into()), document);
        Ok(())
    }
    fn find(
        &self,
        datastore: &str,
        collection: &str,
        id: &str,
    ) -> AtlasResult<Option<serde_json::Value>> {
        Ok(self
            .values
            .lock()
            .map_err(|_| AtlasError::new("Mongo lock poisoned"))?
            .get(&(datastore.into(), collection.into(), id.into()))
            .cloned())
    }
    fn delete(&self, datastore: &str, collection: &str, id: &str) -> AtlasResult<bool> {
        Ok(self
            .values
            .lock()
            .map_err(|_| AtlasError::new("Mongo lock poisoned"))?
            .remove(&(datastore.into(), collection.into(), id.into()))
            .is_some())
    }
    fn ensure_indexes(
        &self,
        datastore: &str,
        collection: &str,
        indexes: &[IndexDefinition],
    ) -> AtlasResult<()> {
        self.indexes
            .lock()
            .map_err(|_| AtlasError::new("Mongo lock poisoned"))?
            .insert((datastore.into(), collection.into()), indexes.to_vec());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn nested_datastores_are_global_and_inherit_index() {
        let root = serde_json::json!({"framework":{"mongo":{"auto_index":true,"clusters":{"primary":{"uri":"mongodb://a","datastores":{"catalog":{"database":"catalog"}}}}}}});
        let config = MongoConfig::from_value(root).unwrap();
        assert!(config.effective_datastores().unwrap()["catalog"].auto_index);
    }

    #[test]
    fn spring_yaml_shape_is_supported() {
        let config = MongoConfig::from_yaml_str("framework:\n  mongo:\n    auto-index: true\n    clusters:\n      primary:\n        uri: mongodb://primary\n        datastores:\n          catalog:\n            database: catalog\n            map-packages:\n              - demo.catalog\n").unwrap();
        let datastore = config
            .effective_datastores()
            .unwrap()
            .remove("catalog")
            .unwrap();
        assert_eq!(datastore.cluster.as_deref(), Some("primary"));
        assert_eq!(datastore.map_packages, vec!["demo.catalog"]);
    }
}
