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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_protocol_error_display() {
        let e = ProtocolError {
            message: "bad handshake data".to_string(),
        };
        assert_eq!(format!("{e}"), "ProtocolError: bad handshake data");
    }

    #[test]
    fn test_protocol_error_to_io_error() {
        let e = ProtocolError {
            message: "invalid frame".to_string(),
        };
        let io_err: std::io::Error = e.into();
        assert_eq!(io_err.kind(), std::io::ErrorKind::InvalidData);
        assert!(io_err.to_string().contains("invalid frame"));
    }

    #[test]
    fn test_connection_closed_error_display() {
        let e = ConnectionClosedError {
            message: "peer went away".to_string(),
        };
        assert_eq!(format!("{e}"), "ConnectionClosedError: peer went away");
    }

    #[test]
    fn test_connection_closed_error_to_io_error() {
        let e = ConnectionClosedError {
            message: "remote shutdown".to_string(),
        };
        let io_err: std::io::Error = e.into();
        assert_eq!(io_err.kind(), std::io::ErrorKind::ConnectionAborted);
        assert!(io_err.to_string().contains("remote shutdown"));
    }

    #[test]
    fn test_request_error_display() {
        let e = RequestError {
            message: "schema validation failed".to_string(),
            error_type: "ValidationError".to_string(),
        };
        assert_eq!(
            format!("{e}"),
            "RequestError(ValidationError): schema validation failed"
        );
    }
}
