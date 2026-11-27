//! Atlas WebMVC integration for Axum.
//!
//! Axum is the Tokio project web framework used by this crate.  `WebSdk` adds
//! the Atlas request context, response envelope, CORS, authentication rules
//! and error mapping through ordinary Axum middleware, so applications keep
//! the normal `Router`/extractor/handler programming model.
mod context;
mod options;
mod response;
mod sdk;

pub use atlas_common::{
    AtlasError, AtlasResult, Paged, Response, SYSTEM_ERROR_CODE, UNAUTHORIZED_CODE,
};
pub use context::{
    normalize_locale, resolve_client_ip, resolve_token, AtlasContext, AuthToken, ContextCustomizer,
    ContextLoader, ContextProvider, CurrentContext, WebRequest, WebsocketContext,
};
pub use options::{
    auth, cors, response as response_options, AuthOptions, AuthRule, CorsOptions, ErrorResolver,
    PermissionChecker, ResponseOptions, WebOptions,
};
pub use response::{fail, internal_error, ok, WebError};
pub use sdk::{auth_rule, domains, permissions, AtlasWeb, WebSdk};

/// A convenient alias for the framework context used by handlers.
pub type WebContext = AtlasContext;
