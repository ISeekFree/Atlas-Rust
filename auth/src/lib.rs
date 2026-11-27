//! JWT cryptography for Atlas.
//!
//! This crate deliberately does not know application claim names.  A business
//! `ContextLoader` verifies a token and maps whichever claims it owns into the
//! shared web context.
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use hmac::{Hmac, Mac};
use serde_json::{Map, Value};
use sha2::{Sha256, Sha384, Sha512};
use std::time::{SystemTime, UNIX_EPOCH};
use subtle::ConstantTimeEq;

pub const HS256: &str = "HS256";
pub const HS384: &str = "HS384";
pub const HS512: &str = "HS512";

#[derive(Debug, Clone)]
pub struct JwtCodec {
    secret: Vec<u8>,
    algorithm: String,
}

impl JwtCodec {
    pub fn new(secret: impl AsRef<[u8]>) -> Self {
        Self {
            secret: secret.as_ref().to_vec(),
            algorithm: HS256.into(),
        }
    }

    pub fn with_algorithm(
        secret: impl AsRef<[u8]>,
        algorithm: impl AsRef<str>,
    ) -> Result<Self, JwtError> {
        let algorithm = algorithm.as_ref().to_ascii_uppercase();
        if !matches!(algorithm.as_str(), HS256 | HS384 | HS512) {
            return Err(JwtError::UnsupportedAlgorithm(algorithm));
        }
        Ok(Self {
            secret: secret.as_ref().to_vec(),
            algorithm,
        })
    }

    pub fn algorithm(&self) -> &str {
        &self.algorithm
    }

    pub fn encode(&self, claims: &Map<String, Value>) -> Result<String, JwtError> {
        self.ensure_secret()?;
        let header = serde_json::json!({ "alg": self.algorithm, "typ": "JWT" });
        let header = URL_SAFE_NO_PAD.encode(serde_json::to_vec(&header).map_err(JwtError::Json)?);
        let payload = URL_SAFE_NO_PAD.encode(serde_json::to_vec(claims).map_err(JwtError::Json)?);
        let input = format!("{header}.{payload}");
        let signature = self.sign(input.as_bytes());
        Ok(format!("{input}.{}", URL_SAFE_NO_PAD.encode(signature)))
    }

    pub fn encode_value(&self, claims: Value) -> Result<String, JwtError> {
        let map = claims
            .as_object()
            .cloned()
            .ok_or_else(|| JwtError::InvalidClaims("claims must be a JSON object".into()))?;
        self.encode(&map)
    }

    pub fn verify(&self, token: &str) -> Result<Map<String, Value>, JwtError> {
        self.ensure_secret()?;
        let parts: Vec<&str> = token.trim().split('.').collect();
        if parts.len() != 3 || parts.iter().any(|part| part.is_empty()) {
            return Err(JwtError::Malformed);
        }
        let header: Value = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(parts[0])
                .map_err(|_| JwtError::Malformed)?,
        )
        .map_err(JwtError::Json)?;
        let alg = header
            .get("alg")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if alg != self.algorithm {
            return Err(JwtError::UnexpectedAlgorithm(alg.into()));
        }
        let actual = URL_SAFE_NO_PAD
            .decode(parts[2])
            .map_err(|_| JwtError::Malformed)?;
        let expected = self.sign(format!("{}.{}", parts[0], parts[1]).as_bytes());
        if actual.as_slice().ct_eq(expected.as_slice()).unwrap_u8() != 1 {
            return Err(JwtError::InvalidSignature);
        }
        let payload: Map<String, Value> = serde_json::from_slice(
            &URL_SAFE_NO_PAD
                .decode(parts[1])
                .map_err(|_| JwtError::Malformed)?,
        )
        .map_err(JwtError::Json)?;
        validate_time_claims(&payload)?;
        Ok(payload)
    }

    fn ensure_secret(&self) -> Result<(), JwtError> {
        if self.secret.is_empty() {
            Err(JwtError::MissingSecret)
        } else {
            Ok(())
        }
    }

    fn sign(&self, input: &[u8]) -> Vec<u8> {
        match self.algorithm.as_str() {
            HS384 => Hmac::<Sha384>::new_from_slice(&self.secret)
                .expect("HMAC accepts any key")
                .chain_update(input)
                .finalize()
                .into_bytes()
                .to_vec(),
            HS512 => Hmac::<Sha512>::new_from_slice(&self.secret)
                .expect("HMAC accepts any key")
                .chain_update(input)
                .finalize()
                .into_bytes()
                .to_vec(),
            _ => Hmac::<Sha256>::new_from_slice(&self.secret)
                .expect("HMAC accepts any key")
                .chain_update(input)
                .finalize()
                .into_bytes()
                .to_vec(),
        }
    }
}

fn validate_time_claims(claims: &Map<String, Value>) -> Result<(), JwtError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64;
    if let Some(exp) = numeric_claim(claims.get("exp")) {
        if now >= exp {
            return Err(JwtError::Expired);
        }
    }
    if let Some(nbf) = numeric_claim(claims.get("nbf")) {
        if now < nbf {
            return Err(JwtError::NotYetValid);
        }
    }
    Ok(())
}

fn numeric_claim(value: Option<&Value>) -> Option<i64> {
    value.and_then(|v| v.as_i64().or_else(|| v.as_f64().map(|n| n as i64)))
}

pub fn strip_bearer(token: &str) -> String {
    let token = token.trim();
    if token
        .get(..7)
        .is_some_and(|prefix| prefix.eq_ignore_ascii_case("Bearer "))
    {
        token[7..].trim().to_string()
    } else {
        token.to_string()
    }
}

#[derive(Debug)]
pub enum JwtError {
    MissingSecret,
    Malformed,
    InvalidSignature,
    Expired,
    NotYetValid,
    UnsupportedAlgorithm(String),
    UnexpectedAlgorithm(String),
    InvalidClaims(String),
    Json(serde_json::Error),
}

impl std::fmt::Display for JwtError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        use JwtError::*;
        match self {
            MissingSecret => write!(f, "JWT secret is not configured"),
            Malformed => write!(f, "malformed token"),
            InvalidSignature => write!(f, "invalid token signature"),
            Expired => write!(f, "token expired"),
            NotYetValid => write!(f, "token not yet valid"),
            UnsupportedAlgorithm(a) => write!(f, "unsupported JWT algorithm {a:?}"),
            UnexpectedAlgorithm(a) => write!(f, "unexpected JWT algorithm {a:?}"),
            InvalidClaims(e) => write!(f, "invalid JWT claims: {e}"),
            Json(e) => e.fmt(f),
        }
    }
}
impl std::error::Error for JwtError {}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn round_trip_and_bearer() {
        let codec = JwtCodec::new("secret");
        let mut claims = Map::new();
        claims.insert("uid".into(), Value::String("u1".into()));
        let token = codec.encode(&claims).unwrap();
        assert_eq!(codec.verify(&token).unwrap()["uid"], "u1");
        assert_eq!(strip_bearer(&format!("BEARER {token}")), token);
    }
}
