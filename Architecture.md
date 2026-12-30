# AtlasRS architecture

AtlasRS follows the module and extension boundaries of `../Atlas`:

- `atlas-common` owns transport-neutral DTOs, `AtlasError`, error codes and the shared configuration reader. Failures default to `-90`; authentication failures use `-94`. Null `data` is omitted from serialized envelopes.
- `atlas-auth` owns only JWT cryptography. It returns raw JSON claims; the application decides which claim represents the user, domain or permissions.
- `atlas-web` is built on Axum 0.8/Tower. `AtlasWeb` installs one middleware layer that handles CORS, context creation, loaders/customizers, required-by-default auth, response wrapping and resolver-based exception mapping. `CurrentContext` is an Axum extractor. `WebError` is the Axum response adapter for `AtlasError`.
- `atlas-mongo` keeps the Java multi-cluster model: a cluster owns a URI; a globally unique datastore names a database and mapped entity packages; `auto-index` inherits global → cluster → datastore. Discriminators are disabled globally. `MongoRegistry::insert/find` and `MemoryMongo` recursively remove `_t`, `className`, and `_class`, so Rust type names never become part of the Mongo persistence contract and legacy fields are ignored on reads. `MongoBackend` is the driver boundary and `MemoryMongo` makes the contract testable without Mongo.
- `atlas-redis` maps the Java host/port, timeout, SSL and pool names and centralizes key construction. `RedisClient` is the driver boundary and `MemoryRedis` is the deterministic local backend.
- `atlas-grpc` keeps separate server settings and named lazy client channels. Targets without a scheme normalize to `static://...`; auth interceptors remain business-owned. Metadata names are shared constants.

The framework never opens an external connection while parsing configuration. Consumers can supply a Mongo/Redis/gRPC driver adapter after parsing and validation. This preserves the Java SDK's auto-configuration boundary while fitting Rust's explicit ownership and trait-based dependency model.

