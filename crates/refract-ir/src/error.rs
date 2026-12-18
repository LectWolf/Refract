use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Coarse failure classification used across Codec, Router, Upstream, and Billing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ErrorKind {
    BadRequest,
    Unauthorized,
    Forbidden,
    ModelNotFound,
    /// Hard-block error when requested model has no explicit CNY pricing rule.
    ModelPriceNotConfigured,
    InsufficientBalance,
    RateLimited,
    UpstreamAuthExpired,
    /// Upstream capacity/5xx outage (e.g. 503 Service temporarily unavailable / api_error).
    UpstreamUnavailable,
    UpstreamTimeout,
    CapabilityUnsupported,
    StreamInterrupted,
    CodecError,
    Internal,
}

/// First-byte barrier state for a streaming or buffered response.
/// Once `Committed` is reached, failover to another account is strictly forbidden.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FirstByteBarrier {
    #[default]
    PreFirstByte,
    Committed,
}

impl FirstByteBarrier {
    pub fn commit(&mut self) {
        *self = Self::Committed;
    }

    pub fn is_committed(self) -> bool {
        matches!(self, Self::Committed)
    }
}

/// Action the router/scheduler should take for a given CanonicalError + barrier state.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RetryDisposition {
    FailoverNextAccount,
    RetrySameAccount,
    NonRetryable,
    PostFirstByteFatal,
}

/// Normalized error object passed across pipeline layers and emitted to clients/logs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Error)]
#[error("{kind:?} ({http_status}): {message}")]
pub struct CanonicalError {
    pub kind: ErrorKind,
    pub http_status: u16,
    pub message: String,
    pub upstream_code: Option<String>,
    pub upstream_type: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub upstream_param: Option<String>,
    pub retry_after_ms: Option<u64>,
}

impl CanonicalError {
    pub fn new(kind: ErrorKind, http_status: u16, message: impl Into<String>) -> Self {
        Self {
            kind,
            http_status,
            message: message.into(),
            upstream_code: None,
            upstream_type: None,
            upstream_param: None,
            retry_after_ms: None,
        }
    }

    pub fn bad_request(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::BadRequest, 400, message)
    }

    pub fn capability_unsupported(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::CapabilityUnsupported, 400, message)
    }

    pub fn codec(message: impl Into<String>) -> Self {
        Self::new(ErrorKind::CodecError, 502, message)
    }

    pub fn model_price_not_configured(model: &str) -> Self {
        Self::new(
            ErrorKind::ModelPriceNotConfigured,
            403,
            format!("pricing is not configured for model '{model}'"),
        )
    }

    pub fn with_upstream_meta(
        mut self,
        code: Option<String>,
        err_type: Option<String>,
        retry_after_ms: Option<u64>,
    ) -> Self {
        self.upstream_code = code;
        self.upstream_type = err_type;
        self.retry_after_ms = retry_after_ms;
        self
    }

    pub fn with_upstream_param(mut self, param: Option<String>) -> Self {
        self.upstream_param = param;
        self
    }

    /// Evaluates whether the caller may fail over, respecting the First-Byte Barrier.
    pub fn retry_disposition(&self, barrier: FirstByteBarrier) -> RetryDisposition {
        if barrier.is_committed() {
            return RetryDisposition::PostFirstByteFatal;
        }
        match self.kind {
            ErrorKind::RateLimited
            | ErrorKind::UpstreamAuthExpired
            | ErrorKind::UpstreamUnavailable
            | ErrorKind::UpstreamTimeout => RetryDisposition::FailoverNextAccount,
            ErrorKind::StreamInterrupted => RetryDisposition::RetrySameAccount,
            ErrorKind::BadRequest
            | ErrorKind::Unauthorized
            | ErrorKind::Forbidden
            | ErrorKind::ModelNotFound
            | ErrorKind::ModelPriceNotConfigured
            | ErrorKind::InsufficientBalance
            | ErrorKind::CapabilityUnsupported
            | ErrorKind::CodecError
            | ErrorKind::Internal => RetryDisposition::NonRetryable,
        }
    }
}
