// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

use thiserror::Error;

/// Port of C# `ContentDownloaderException`.
#[derive(Debug, Error)]
#[error("{0}")]
pub struct ContentDownloaderError(pub String);

pub type Result<T> = std::result::Result<T, ContentDownloaderError>;

impl ContentDownloaderError {
    pub fn new(msg: impl Into<String>) -> Self {
        Self(msg.into())
    }
}

impl From<std::io::Error> for ContentDownloaderError {
    fn from(e: std::io::Error) -> Self {
        Self(format!("io error: {e}"))
    }
}

impl From<prost::DecodeError> for ContentDownloaderError {
    fn from(e: prost::DecodeError) -> Self {
        Self(format!("protobuf decode error: {e}"))
    }
}

impl From<prost::EncodeError> for ContentDownloaderError {
    fn from(e: prost::EncodeError) -> Self {
        Self(format!("protobuf encode error: {e}"))
    }
}

impl From<protobuf::Error> for ContentDownloaderError {
    fn from(e: protobuf::Error) -> Self {
        ContentDownloaderError::new(e.to_string())
    }
}

impl From<flate2::CompressError> for ContentDownloaderError {
    fn from(e: flate2::CompressError) -> Self {
        Self(format!("deflate error: {e}"))
    }
}

impl From<flate2::DecompressError> for ContentDownloaderError {
    fn from(e: flate2::DecompressError) -> Self {
        Self(format!("inflate error: {e}"))
    }
}
