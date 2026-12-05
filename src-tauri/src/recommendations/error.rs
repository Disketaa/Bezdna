/*! Typed error model for the Bezdna Recommendation Engine. */

use thiserror::Error;

use crate::error::AppError;

#[derive(Debug, Error)]
pub enum RecommendationError {
    #[error("provider '{provider}' unavailable: {message}")]
    ProviderUnavailable { provider: String, message: String },

    #[error("provider '{provider}' does not support capability '{capability}'")]
    CapabilityUnsupported {
        provider: String,
        capability: &'static str,
    },

    #[error("provider '{provider}' requires authentication")]
    AuthRequired { provider: String },

    #[error("provider '{provider}' rate limited")]
    RateLimited { provider: String },

    #[error("invalid recommendation seed: {0}")]
    InvalidSeed(String),

    #[error("storage error: {0}")]
    Storage(String),

    #[error("recommendation request cancelled")]
    Cancelled,

    #[error("provider call budget exhausted")]
    CallBudgetExhausted,

    #[error("provider call cancelled before admission")]
    CallCancelled,
}

impl From<RecommendationError> for AppError {
    fn from(err: RecommendationError) -> Self {
        match err {
            RecommendationError::Storage(msg) => AppError::Db(msg),
            other => AppError::Recommendation(other.to_string()),
        }
    }
}

impl From<AppError> for RecommendationError {
    fn from(err: AppError) -> Self {
        match err {
            AppError::Db(msg) => Self::Storage(msg),
            other => Self::ProviderUnavailable {
                provider: "source".to_string(),
                message: other.to_string(),
            },
        }
    }
}
