//! The error type.
use thiserror::Error;

/// Everything that can go wrong. Each variant carries a message saying what and where.
#[derive(Debug, Clone, PartialEq, Error)]
pub enum PamError {
    /// Plan sequence is not Activity-Leg-Activity...
    #[error("plan sequence validation error: {0}")]
    SequenceValidation(String),
    /// Plan times are not consistent.
    #[error("invalid time sequence: {0}")]
    InvalidTimeSequence(String),
    /// A plan does not start at the start of the day.
    #[error("invalid start time: {0}")]
    InvalidStartTime(String),
    /// A plan does not end at the end of the day.
    #[error("invalid end time: {0}")]
    InvalidEndTime(String),
    /// Plan locations are not consistent.
    #[error("plan locations validation error: {0}")]
    LocationsValidation(String),
    /// A vehicle id is missing or used twice.
    #[error("vehicle id error: {0}")]
    VehicleId(String),
    /// A vehicle type is unknown.
    #[error("vehicle type error: {0}")]
    VehicleType(String),
    /// A plan cannot be written as MATSim xml, for example an activity with no location.
    #[error("invalid MATSim: {0}")]
    InvalidMatsim(String),
    /// The inputs or options given cannot be used together or as they are.
    #[error("{0}")]
    InvalidInput(String),
    /// A name was not found: an attribute, a zone, a household.
    #[error("{0}")]
    NotFound(String),
    /// A value is not acceptable: text that is not a number, a probability outside 0 to 1.
    #[error("{0}")]
    InvalidValue(String),
    /// A value is of the wrong kind, such as a missing weight where a number is needed.
    #[error("{0}")]
    WrongKind(String),
    /// A position is outside the plan or table.
    #[error("{0}")]
    OutOfRange(String),
    /// A file could not be read or written.
    #[error("io error: {0}")]
    Io(String),
    /// A file is not well formed xml, or stops before its end.
    #[error("xml error: {0}")]
    Xml(String),
    /// A random search gave up after the allowed number of attempts.
    #[error("{0}")]
    GaveUp(String),
    /// The operation is not available.
    #[error("{0}")]
    Unsupported(String),
}

impl From<std::io::Error> for PamError {
    fn from(e: std::io::Error) -> Self {
        PamError::Io(e.to_string())
    }
}
impl From<quick_xml::Error> for PamError {
    fn from(e: quick_xml::Error) -> Self {
        PamError::Xml(e.to_string())
    }
}
impl From<csv::Error> for PamError {
    fn from(e: csv::Error) -> Self {
        PamError::Io(e.to_string())
    }
}
impl From<serde_json::Error> for PamError {
    fn from(e: serde_json::Error) -> Self {
        PamError::InvalidValue(e.to_string())
    }
}

/// The result of anything that can fail.
pub type Result<T> = std::result::Result<T, PamError>;
