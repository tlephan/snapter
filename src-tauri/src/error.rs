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

    #[cfg(windows)]
    #[error("Windows error: {0}")]
    Windows(#[from] windows::core::Error),

    #[error("The image could not be saved: {0}")]
    Encode(String),

    #[error("The image could not be read: {0}")]
    Decode(String),

    #[error("This capture is no longer in the library")]
    NotFound,

    /// The user has to allow it first, in the system's settings.
    #[cfg(target_os = "macos")]
    #[error(
        "macOS doesn't let Snapter see the screen yet. Allow it in System Settings \u{2192} Privacy \
         & Security \u{2192} Screen & System Audio Recording. Then quit Snapter and open it again."
    )]
    ScreenNotAllowed,

    #[error("{0}")]
    Unavailable(String),
}

impl AppError {
    /// Whether the user has to do something about it. The window then shows, although they may have
    /// been in another program: without the message, nothing would seem to happen.
    pub fn needs_the_user(&self) -> bool {
        match self {
            #[cfg(target_os = "macos")]
            Self::ScreenNotAllowed => true,
            _ => false,
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_error_reaches_the_page_as_a_sentence() {
        let not_a_png = png::Decoder::new(std::io::Cursor::new(b"text")).read_info();
        let no_width = png::Encoder::new(Vec::new(), 0, 1).write_header();
        let no_pixels = jpeg_encoder::Encoder::new(Vec::new(), 90).encode(
            &[],
            1,
            1,
            jpeg_encoder::ColorType::Rgb,
        );
        let errors: [(AppError, &str); 7] = [
            (std::io::Error::other("full").into(), "File error: full"),
            (
                serde_json::from_str::<u32>("x").unwrap_err().into(),
                "Invalid data: ",
            ),
            (
                not_a_png.err().unwrap().into(),
                "The image could not be read: ",
            ),
            (
                no_width.err().unwrap().into(),
                "The image could not be saved: ",
            ),
            (
                no_pixels.unwrap_err().into(),
                "The image could not be saved: ",
            ),
            (
                AppError::NotFound,
                "This capture is no longer in the library",
            ),
            (AppError::Unavailable("As it is.".into()), "As it is."),
        ];
        for (err, start) in errors {
            let shown = serde_json::to_value(&err).unwrap();
            let shown = shown.as_str().expect("text, not an object");
            assert!(shown.starts_with(start), "{shown}");
        }
    }

    #[test]
    fn only_a_missing_permission_brings_the_window_to_the_front() {
        for err in [
            AppError::NotFound,
            AppError::Unavailable("Another app is using the clipboard.".into()),
            std::io::Error::other("full").into(),
        ] {
            assert!(!err.needs_the_user(), "{err}");
        }
        #[cfg(target_os = "macos")]
        assert!(AppError::ScreenNotAllowed.needs_the_user());
    }
}
