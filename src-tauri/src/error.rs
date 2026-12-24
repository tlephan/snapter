use serde::{Serialize, Serializer};

pub type AppResult<T> = Result<T, AppError>;

/// Errors returned by commands. They serialize to a plain, user-presentable string.
#[derive(Debug, thiserror::Error)]
pub enum AppError {
    #[error("File error: {0}")]
    Io(#[from] std::io::Error),

    #[error("Invalid data: {0}")]
    Json(#[from] serde_json::Error),

    #[error("Window error: {0}")]
    Tauri(#[from] tauri::Error),

    #[error("Windows error: {0}")]
    Windows(#[from] windows::core::Error),

    #[error("The image could not be saved: {0}")]
    Encode(String),

    #[error("The image could not be read: {0}")]
    Decode(String),

    #[error("This capture is no longer in the library")]
    NotFound,

    #[error("{0}")]
    Unavailable(String),
}

impl From<png::EncodingError> for AppError {
    fn from(err: png::EncodingError) -> Self {
        AppError::Encode(err.to_string())
    }
}

impl From<png::DecodingError> for AppError {
    fn from(err: png::DecodingError) -> Self {
        AppError::Decode(err.to_string())
    }
}

impl From<jpeg_encoder::EncodingError> for AppError {
    fn from(err: jpeg_encoder::EncodingError) -> Self {
        AppError::Encode(err.to_string())
    }
}

impl Serialize for AppError {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(&self.to_string())
    }
}
