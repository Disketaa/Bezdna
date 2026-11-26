use thiserror::Error;

use crate::sources::StreamFailureKind;

#[derive(Debug, Error)]
#[allow(dead_code)]
pub enum AppError {
    #[error("configuration error: {0}")]
    Config(String),
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    #[error("json error: {0}")]
    Json(#[from] serde_json::Error),
    #[error("toml error: {0}")]
    Toml(#[from] toml::de::Error),
    #[error("database error: {0}")]
    Db(String),
    #[error("listenbrainz api error ({code}): {message}")]
    ListenBrainz { code: i64, message: String },
    #[error("musicbrainz api error ({code}): {message}")]
    MusicBrainz { code: i64, message: String },
    #[error("recommendation error: {0}")]
    Recommendation(String),
    #[error("source error: {0}")]
    Source(String),
    #[error("{kind}: {message}", kind = kind.label())]
    SourceUnavailable {
        kind: StreamFailureKind,
        message: String,
    },
    #[error("audio error: {0}")]
    Audio(String),
    #[error("{0}")]
    Other(String),
}

impl AppError {
    pub fn stream_failure_kind(&self) -> Option<StreamFailureKind> {
        match self {
            Self::SourceUnavailable { kind, .. } => Some(*kind),
            _ => None,
        }
    }

    pub fn is_transient_source_error(&self) -> bool {
        matches!(
            self,
            Self::SourceUnavailable { kind, .. } if kind.is_transient()
        )
    }
}

impl From<rusqlite::Error> for AppError {
    fn from(err: rusqlite::Error) -> Self {
        Self::Db(err.to_string())
    }
}

impl serde::Serialize for AppError {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(&self.to_string())
    }
}
