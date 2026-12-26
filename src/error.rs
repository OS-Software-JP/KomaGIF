use std::{fmt, io};

/// Result of a KomaGIF operation.
pub type Result<T> = std::result::Result<T, Error>;

/// Stable categories for handling failures without parsing messages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[non_exhaustive]
pub enum ErrorKind {
    /// Invalid dimensions, buffer length or options supplied by the caller.
    InvalidArgument,
    /// Malformed GIF structure or invalid image data.
    InvalidData,
    /// The input ended inside a required block.
    UnexpectedEof,
    /// An unsupported format or feature.
    Unsupported,
    /// More than one image was encountered by the still-image API.
    AnimatedInput,
    /// A configured or platform size limit was exceeded.
    LimitExceeded,
    /// A fallible buffer allocation failed.
    AllocationFailed,
    /// An operation cannot be performed in the current state.
    InvalidState,
    /// The output writer returned an error.
    Io,
}

/// Codec failure with an optional byte position or output writer error.
#[derive(Debug)]
pub struct Error {
    kind: ErrorKind,
    offset: Option<usize>,
    source: Option<io::Error>,
}

impl Error {
    pub(crate) fn new(kind: ErrorKind) -> Self {
        Self {
            kind,
            offset: None,
            source: None,
        }
    }

    pub(crate) fn at(kind: ErrorKind, offset: usize) -> Self {
        Self {
            offset: Some(offset),
            ..Self::new(kind)
        }
    }

    /// The category of this error.
    pub fn kind(&self) -> ErrorKind {
        self.kind
    }

    /// Zero-based byte offset in the GIF input, when known.
    /// For [`ErrorKind::UnexpectedEof`], this can equal the input length.
    pub fn offset(&self) -> Option<usize> {
        self.offset
    }
}

impl From<io::Error> for Error {
    fn from(source: io::Error) -> Self {
        Self {
            source: Some(source),
            ..Self::new(ErrorKind::Io)
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self.kind {
            ErrorKind::InvalidArgument => "invalid GIF codec argument",
            ErrorKind::InvalidData => "invalid GIF data",
            ErrorKind::UnexpectedEof => "unexpected end of GIF input",
            ErrorKind::Unsupported => "unsupported GIF format or feature",
            ErrorKind::AnimatedInput => "expected a still GIF, found multiple images",
            ErrorKind::LimitExceeded => "GIF resource limit exceeded",
            ErrorKind::AllocationFailed => "failed to allocate a GIF buffer",
            ErrorKind::InvalidState => "invalid GIF codec state",
            ErrorKind::Io => "failed to write GIF output",
        })?;
        if let Some(offset) = self.offset {
            write!(f, " at byte {offset}")?;
        }
        if let Some(source) = &self.source {
            write!(f, ": {source}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source.as_ref().map(|e| e as _)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::error::Error as _;

    #[test]
    fn preserves_error_context() {
        fn assert_thread_safe<T: Send + Sync + 'static>() {}
        assert_thread_safe::<Error>();
        let truncated = Error::at(ErrorKind::UnexpectedEof, 17);
        assert_eq!(truncated.offset(), Some(17));
        assert!(truncated.to_string().ends_with("at byte 17"));
        let failure: Error = io::Error::from(io::ErrorKind::BrokenPipe).into();
        assert_eq!(failure.kind(), ErrorKind::Io);
        assert_eq!(failure.offset(), None);
        let cause = failure
            .source()
            .unwrap()
            .downcast_ref::<io::Error>()
            .unwrap();
        assert_eq!(cause.kind(), io::ErrorKind::BrokenPipe);
    }
}
