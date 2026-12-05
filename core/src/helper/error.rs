use std::collections::BTreeMap;
use std::fmt;

use connectrpc::{ConnectError, ErrorCode, ErrorDetail};
use serde_json::json;

const ERROR_INFO_TYPE: &str = "google.rpc.ErrorInfo";
const BAD_REQUEST_TYPE: &str = "google.rpc.BadRequest";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    NotFound,
    Unauthorized,
    Forbidden,
    BadRequest,
    Conflict,
    Internal,
}

impl Kind {
    #[must_use]
    pub fn connect_code(self) -> ErrorCode {
        match self {
            Kind::NotFound => ErrorCode::NotFound,
            Kind::Unauthorized => ErrorCode::Unauthenticated,
            Kind::Forbidden => ErrorCode::PermissionDenied,
            Kind::BadRequest => ErrorCode::InvalidArgument,
            Kind::Conflict => ErrorCode::FailedPrecondition,
            Kind::Internal => ErrorCode::Internal,
        }
    }

    #[must_use]
    pub fn http_status(self) -> u16 {
        match self {
            Kind::NotFound => 404,
            Kind::Unauthorized => 401,
            Kind::Forbidden => 403,
            Kind::BadRequest => 400,
            Kind::Conflict => 409,
            Kind::Internal => 500,
        }
    }

    #[must_use]
    pub fn message(self) -> &'static str {
        match self {
            Kind::NotFound => "The requested resource could not be found",
            Kind::Unauthorized => "The request could not be authorized",
            Kind::Forbidden => "The requested action was forbidden",
            Kind::BadRequest => "The request was malformed or contained invalid parameters",
            Kind::Conflict => "The resource could not be created due to a conflict",
            Kind::Internal => "An internal server error occurred, please contact the system administrator",
        }
    }
}

/// Transport-facing error. Only `kind`, `reason` and `details` reach the client; `id`, `debug`
/// and `source` stay in the logs.
#[derive(Debug)]
pub struct AppError {
    pub kind: Kind,
    pub id: Option<&'static str>,
    pub reason: String,
    pub debug: Option<String>,
    pub details: BTreeMap<String, String>,
    source: Option<anyhow::Error>,
}

impl AppError {
    fn new(kind: Kind) -> Self {
        Self {
            kind,
            id: None,
            reason: String::new(),
            debug: None,
            details: BTreeMap::new(),
            source: None,
        }
    }

    #[must_use]
    pub fn not_found() -> Self {
        Self::new(Kind::NotFound)
    }

    #[must_use]
    pub fn unauthorized() -> Self {
        Self::new(Kind::Unauthorized)
    }

    #[must_use]
    pub fn forbidden() -> Self {
        Self::new(Kind::Forbidden)
    }

    #[must_use]
    pub fn bad_request() -> Self {
        Self::new(Kind::BadRequest)
    }

    #[must_use]
    pub fn conflict() -> Self {
        Self::new(Kind::Conflict)
    }

    #[must_use]
    pub fn internal() -> Self {
        Self::new(Kind::Internal)
    }

    #[must_use]
    pub fn with_id(mut self, id: &'static str) -> Self {
        self.id = Some(id);
        self
    }

    #[must_use]
    pub fn with_reason(mut self, reason: impl Into<String>) -> Self {
        self.reason = reason.into();
        self
    }

    #[must_use]
    pub fn with_debug(mut self, debug: impl Into<String>) -> Self {
        self.debug = Some(debug.into());
        self
    }

    #[must_use]
    pub fn with_detail(mut self, field: impl Into<String>, description: impl Into<String>) -> Self {
        self.details.insert(field.into(), description.into());
        self
    }

    #[must_use]
    pub fn with_source(mut self, source: impl Into<anyhow::Error>) -> Self {
        self.source = Some(source.into());
        self
    }

    /// Sets `debug` to the error's message followed by its causes, and keeps it as the source.
    #[must_use]
    pub fn with_error(self, err: impl std::error::Error + Send + Sync + 'static) -> Self {
        let debug = error_chain(&err);
        self.with_debug(debug).with_source(anyhow::Error::new(err))
    }

    /// Converts to the wire error exactly once, at the handler boundary. The `AppError` itself
    /// rides along as the `ConnectError` source so the request logger can read the log-only fields.
    #[must_use]
    pub fn into_connect(self) -> ConnectError {
        let mut err = ConnectError::new(self.kind.connect_code(), self.kind.message());

        err = err.with_detail(error_info_detail(&self.reason));
        if !self.details.is_empty() {
            err = err.with_detail(bad_request_detail(&self.details));
        }
        err.with_source(self)
    }
}

impl fmt::Display for AppError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}", self.kind.message())?;
        if !self.reason.is_empty() {
            write!(f, ": {}", self.reason)?;
        }
        Ok(())
    }
}

impl std::error::Error for AppError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source
            .as_ref()
            .map(|e| e.as_ref() as &(dyn std::error::Error + 'static))
    }
}

fn error_chain(err: &(dyn std::error::Error + 'static)) -> String {
    let mut out = err.to_string();
    let mut cause = err.source();
    while let Some(c) = cause {
        out.push_str(": ");
        out.push_str(&c.to_string());
        cause = c.source();
    }
    out
}

fn error_info_detail(reason: &str) -> ErrorDetail {
    let mut value = Vec::new();
    put_string(&mut value, 1, reason);
    detail(ERROR_INFO_TYPE, &value, json!({ "reason": reason }))
}

fn bad_request_detail(details: &BTreeMap<String, String>) -> ErrorDetail {
    let mut value = Vec::new();
    for (field, description) in details {
        let mut violation = Vec::new();
        put_string(&mut violation, 1, field);
        put_string(&mut violation, 2, description);
        put_bytes(&mut value, 1, &violation);
    }
    let violations: Vec<_> = details
        .iter()
        .map(|(field, description)| json!({ "field": field, "description": description }))
        .collect();
    detail(BAD_REQUEST_TYPE, &value, json!({ "fieldViolations": violations }))
}

// connect-rust only builds details from buffa messages, and google.rpc.* are not in the registry.
// `debug` is what the frontend reads (shared/lib/errors.ts), `value` keeps the detail valid for
// protobuf-aware clients.
fn detail(type_url: &str, value: &[u8], debug: serde_json::Value) -> ErrorDetail {
    use base64::Engine as _;
    ErrorDetail {
        type_url: type_url.to_string(),
        value: Some(base64::engine::general_purpose::STANDARD_NO_PAD.encode(value)),
        debug: Some(debug),
    }
}

fn put_string(buf: &mut Vec<u8>, field: u32, value: &str) {
    if !value.is_empty() {
        put_bytes(buf, field, value.as_bytes());
    }
}

fn put_bytes(buf: &mut Vec<u8>, field: u32, value: &[u8]) {
    put_varint(buf, u64::from(field << 3 | 2));
    put_varint(buf, value.len() as u64);
    buf.extend_from_slice(value);
}

fn put_varint(buf: &mut Vec<u8>, mut v: u64) {
    while v >= 0x80 {
        buf.push((v & 0x7f) as u8 | 0x80);
        v >>= 7;
    }
    buf.push(v.to_le_bytes()[0]);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn debug_and_id_never_reach_the_wire() {
        let err = AppError::internal()
            .with_id("SECRET_ID")
            .with_reason("internal error")
            .with_debug("pg: connection refused")
            .into_connect();
        let body = String::from_utf8(err.to_json().to_vec()).unwrap();
        assert!(!body.contains("SECRET_ID"), "{body}");
        assert!(!body.contains("connection refused"), "{body}");
    }
}
