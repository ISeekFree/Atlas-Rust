//! Shared response, paging and error contracts used by every Atlas transport.
use serde::{Deserialize, Serialize};
use std::{error::Error as StdError, fmt};

pub mod config;

pub const SUCCESS_CODE: i32 = 0;
pub const SYSTEM_ERROR_CODE: i32 = -90;
pub const UNAUTHORIZED_CODE: i32 = -94;

/// The stable `{code,msg,data}` envelope used by HTTP, gRPC adapters and
/// WebSocket responses.  `data` is omitted for failures and `None` values.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Response<T> {
    pub code: i32,
    pub msg: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub data: Option<T>,
}

impl<T> Response<T> {
    pub fn success(data: T) -> Self {
        Self {
            code: SUCCESS_CODE,
            msg: "success".into(),
            data: Some(data),
        }
    }

    pub fn failure(code: i32, message: impl Into<String>) -> Response<serde_json::Value> {
        Response {
            code,
            msg: message.into(),
            data: None,
        }
    }

    pub fn is_success(&self) -> bool {
        self.code == SUCCESS_CODE
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Paged<T> {
    pub total: i64,
    pub items: Vec<T>,
}

impl<T> Paged<T> {
    pub fn new(total: i64, items: Vec<T>) -> Self {
        Self { total, items }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AtlasError {
    pub code: i32,
    pub message: String,
    pub cause: Option<String>,
}

impl AtlasError {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            code: SYSTEM_ERROR_CODE,
            message: message.into(),
            cause: None,
        }
    }

    pub fn with_code(code: i32, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
            cause: None,
        }
    }

    pub fn unauthorized(message: impl Into<String>) -> Self {
        let message = message.into();
        Self::with_code(
            UNAUTHORIZED_CODE,
            if message.is_empty() {
                "Unauthorized".into()
            } else {
                message
            },
        )
    }

    pub fn wrap(message: impl Into<String>, cause: impl StdError) -> Self {
        Self {
            code: SYSTEM_ERROR_CODE,
            message: message.into(),
            cause: Some(cause.to_string()),
        }
    }

    pub fn wrap_code(code: i32, message: impl Into<String>, cause: impl StdError) -> Self {
        Self {
            code,
            message: message.into(),
            cause: Some(cause.to_string()),
        }
    }

    pub fn response(&self) -> Response<serde_json::Value> {
        Response::<serde_json::Value>::failure(
            self.code,
            if self.message.is_empty() {
                "Internal server error"
            } else {
                &self.message
            },
        )
    }
}

impl fmt::Display for AtlasError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.cause {
            Some(cause) => write!(f, "{}: {}: {}", self.code, self.message, cause),
            None => write!(f, "{}: {}", self.code, self.message),
        }
    }
}

impl StdError for AtlasError {}

pub type AtlasResult<T> = Result<T, AtlasError>;

pub fn success<T>(data: T) -> Response<T> {
    Response::success(data)
}
pub fn failure(code: i32, message: impl Into<String>) -> Response<serde_json::Value> {
    Response::<serde_json::Value>::failure(code, message)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn failure_omits_null_data() {
        let json =
            serde_json::to_string(&Response::<serde_json::Value>::failure(-7, "bad")).unwrap();
        assert_eq!(json, r#"{"code":-7,"msg":"bad"}"#);
    }

    #[test]
    fn parses_atlas_yaml_and_expands_environment() {
        std::env::remove_var("ATLAS_TEST_URI");
        let value = config::parse_yaml("framework:\n  mongo:\n    uri: ${ATLAS_TEST_URI:mongodb://localhost}\n    map-packages:\n      - demo.entity\n    auto-index: true\n").unwrap();
        assert_eq!(value["framework"]["mongo"]["uri"], "mongodb://localhost");
        assert_eq!(
            value["framework"]["mongo"]["map-packages"][0],
            "demo.entity"
        );
        assert_eq!(value["framework"]["mongo"]["auto-index"], true);
    }
}
