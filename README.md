# AtlasRS

AtlasRS 是 `../Atlas` Java SDK 的 Rust 实现，采用 Tokio 生态中官方维护、生产使用广泛的 **Axum** 作为 WebMVC 基础。它保留 Java 版的模块边界和统一约定，同时保持 Axum 的 Router、Tower middleware 和 extractor 用法。

## Workspace modules

| crate | Java Atlas 对应能力 |
| --- | --- |
| `atlas-common` | `Response`、`Paged`、`AtlasException`、错误码、`framework.*` 配置读取 |
| `atlas-auth` | JWT HMAC 签名/验证；不硬编码业务 claim |
| `atlas-web` | Axum WebMVC 统一层：上下文、loader/customizer、统一响应、异常、CORS、鉴权 |
| `atlas-mongo` | Mongo 多 cluster/datastore 路由、索引描述、无 discriminator 的 CRUD 后端抽象 |
| `atlas-redis` | Redis 配置、key builder、客户端抽象和内存测试后端 |
| `atlas-grpc` | gRPC server/client 配置、命名 channel、目标地址和 metadata 契约 |

可只依赖需要的 crate，也可以直接依赖根 crate `atlas-rs` 获得 common/auth/web 的 facade。Mongo、Redis、gRPC 的真实客户端由应用按需接入各自 Rust 官方/主流 driver；框架提供与 Java Atlas 一致的配置、路由和扩展边界，解析配置不会连接外部服务。

`atlas-mongo` 默认全局关闭 discriminator。通过 `MongoRegistry::insert/find` 或内置的 `MemoryMongo` 写入、读取时，`_t`、`className` 和 `_class` 等类型字段都会被移除，历史文档中的这些字段不会参与应用读取。驱动适配器应通过同一 registry 边界提交文档，集合名和业务字段才是持久化契约。

## Axum quick start

```rust
use atlas_web::{AtlasWeb, CurrentContext, WebOptions};
use axum::{routing::get, response::Json, Router};
use serde_json::json;

async fn me(CurrentContext(ctx): CurrentContext) -> Json<serde_json::Value> {
    Json(json!({ "uid": ctx.uid }))
}

let sdk = AtlasWeb::new(WebOptions::default());
let app = sdk.install(Router::new().route("/me", get(me)));
// serve `app` with axum::serve(listener, app)
```

`AtlasWeb::install` 会先构造 `AtlasContext`，按顺序执行 `ContextLoader` 和 `ContextCustomizer`，再把 `Arc<AtlasContext>` 放入 Axum request extensions。成功的 JSON/text 结果自动变成 `{code:0,msg:"success",data:...}`，已有 envelope、二进制、SSE、非 2xx 和排除路径保持原样。业务错误使用 `WebError` 返回统一失败 envelope。

鉴权由业务 loader 填充 `context.uid/domain`，再通过 `sdk.require_auth(router, AuthRule { ... })` 保护路由；权限检查注入 `PermissionChecker`。这对应 Java Atlas 中业务自有 `WebContextLoader`、`HandlerInterceptor` 和 `WebContextAuthorizer` 的边界，SDK 不猜测 claim 名称，也不下发固定 token policy。

## Java-compatible configuration

每个集成只读取自己的 `framework` namespace，并支持 `${ENV:default}`：

```yaml
framework:
  web:
    enabled: true
    response:
      wrap: true
      not-wrap: [/actuator, /healthz]
    cors:
      allowed-origin-patterns: ["*"]
      allowed-methods: [GET, HEAD, POST, PUT, PATCH, DELETE, OPTIONS]
    auth:
      token-headers: [token, Authorization, accessToken]
      admin-token-headers: [adminToken]
      jwt:
        secret: ${ATLAS_JWT_SECRET:local-development-secret}
  mongo:
    enabled: true
    auto-index: true
    clusters:
      primary:
        uri: ${MONGO_URI:mongodb://127.0.0.1:27017}
        datastores:
          catalog:
            database: atlas_catalog
            map-packages: [demo::catalog]
  redis:
    enabled: false
    host: 127.0.0.1
    port: 6379
    key-prefix: atlas
  grpc:
    server:
      enabled: true
      port: 9090
    client:
      channels:
        account:
          target: account.internal:19091
          plaintext: true
```

## Verify

```bash
./test.sh
```

`test.sh` 默认以离线锁定模式运行格式检查和全 workspace 测试；依赖尚未缓存时可使用 `./test.sh --online`，发布构建验证可使用 `./test.sh --release`。

The root `tests/e2e.rs` boots an Axum `Router` in-process and verifies response wrapping, context injection/customization, auth failures/success, CORS preflight and the shared response contract. Unit tests cover JWT time/signature checks, YAML/environment parsing, multi-cluster datastore uniqueness/index inheritance, Redis operations and gRPC target normalization.

