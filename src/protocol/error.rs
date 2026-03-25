use std::fmt;

/// The server has encountered an internal protocol error.
/// If this is raised, either the server or the client has implemented the protocol incorrectly.
#[derive(Debug)]
pub struct ProtocolError {
    pub message: String,
}

impl fmt::Display for ProtocolError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ProtocolError: {}", self.message)
    }
}

impl std::error::Error for ProtocolError {}

impl From<ProtocolError> for std::io::Error {
    fn from(e: ProtocolError) -> Self {
        std::io::Error::new(std::io::ErrorKind::InvalidData, e.message)
    }
}

/// The remote end closed the connection.
#[derive(Debug)]
pub struct ConnectionClosedError {
    pub message: String,
}

impl fmt::Display for ConnectionClosedError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "ConnectionClosedError: {}", self.message)
    }
}

impl std::error::Error for ConnectionClosedError {}

impl From<ConnectionClosedError> for std::io::Error {
    fn from(e: ConnectionClosedError) -> Self {
        std::io::Error::new(std::io::ErrorKind::ConnectionAborted, e.message)
    }
}

/// Application-level error sent back to the client.
#[derive(Debug)]
pub struct RequestError {
    pub message: String,
    pub error_type: String,
}

impl fmt::Display for RequestError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "RequestError({}): {}", self.error_type, self.message)
    }
}

impl std::error::Error for RequestError {}
