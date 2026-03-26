use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Duration;

use crossbeam_channel::Receiver;

use crate::protocol::error::RequestError;
use crate::protocol::packet::{
    Packet, CLOSE_CHANNEL_MESSAGE_ID, CLOSE_CHANNEL_PAYLOAD,
};

use super::connection::ConnectionInner;

/// Default timeout for channel operations (30 seconds).
pub const CHANNEL_TIMEOUT: Duration = Duration::from_secs(30);

/// Get the channel timeout, respecting the HEGEL_CHANNEL_TIMEOUT env var.
pub fn channel_timeout() -> Duration {
    std::env::var("HEGEL_CHANNEL_TIMEOUT")
        .ok()
        .and_then(|s| s.parse::<f64>().ok())
        .map(Duration::from_secs_f64)
        .unwrap_or(CHANNEL_TIMEOUT)
}

/// A future-like handle for an in-flight request.
pub struct PendingRequest {
    channel: Arc<ChannelInner>,
    message_id: u32,
    consumed: bool,
}

impl PendingRequest {
    /// Block until the reply arrives and return the CBOR result.
    ///
    /// Returns `Err(RequestError)` if the reply contains an error field.
    pub fn get(&mut self) -> Result<ciborium::Value, ChannelError> {
        if self.consumed {
            return Err(ChannelError::AlreadyConsumed);
        }
        self.consumed = true;
        let packet = self.channel.read_reply(self.message_id)?;
        let payload: ciborium::Value = ciborium::from_reader(&packet.payload[..])
            .map_err(|e| ChannelError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;

        // Check for error response
        if let ciborium::Value::Map(ref entries) = payload {
            for (k, v) in entries {
                if k == &ciborium::Value::Text("error".to_string()) {
                    let error_msg = match v {
                        ciborium::Value::Text(s) => s.clone(),
                        other => format!("{other:?}"),
                    };
                    let error_type = entries
                        .iter()
                        .find(|(k, _)| k == &ciborium::Value::Text("type".to_string()))
                        .and_then(|(_, v)| match v {
                            ciborium::Value::Text(s) => Some(s.clone()),
                            _ => None,
                        })
                        .unwrap_or_default();
                    return Err(ChannelError::Request(RequestError {
                        message: error_msg,
                        error_type,
                    }));
                }
            }

            // Extract "result" field if present
            for (k, v) in entries {
                if k == &ciborium::Value::Text("result".to_string()) {
                    return Ok(v.clone());
                }
            }
        }

        Ok(payload)
    }
}

/// Errors that can occur during channel operations.
#[derive(Debug)]
pub enum ChannelError {
    Io(std::io::Error),
    Request(RequestError),
    AlreadyConsumed,
    ConnectionClosed,
    Timeout(Duration),
}

impl std::fmt::Display for ChannelError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ChannelError::Io(e) => write!(f, "IO error: {e}"),
            ChannelError::Request(e) => write!(f, "{e}"),
            ChannelError::AlreadyConsumed => write!(f, "PendingRequest already consumed"),
            ChannelError::ConnectionClosed => write!(f, "Connection closed"),
            ChannelError::Timeout(d) => write!(f, "Timed out after {d:?}"),
        }
    }
}

impl std::error::Error for ChannelError {}

impl From<std::io::Error> for ChannelError {
    fn from(e: std::io::Error) -> Self {
        ChannelError::Io(e)
    }
}

/// Sentinel value pushed into the channel receiver when shutting down.
const SHUTDOWN_SENTINEL_CHANNEL: u32 = u32::MAX;

pub(super) fn shutdown_packet() -> Packet {
    Packet {
        channel_id: SHUTDOWN_SENTINEL_CHANNEL,
        message_id: 0,
        is_reply: false,
        payload: vec![],
    }
}

pub(super) fn is_shutdown(packet: &Packet) -> bool {
    packet.channel_id == SHUTDOWN_SENTINEL_CHANNEL
}

/// Inner state of a channel, shared via Arc for PendingRequest access.
pub(super) struct ChannelInner {
    pub channel_id: u32,
    pub connection: Arc<ConnectionInner>,
    pub receiver: Receiver<Packet>,

    // Mutable state guarded by the fact that Channel has &mut self methods
    // and PendingRequest only calls read_reply which takes &self but
    // internally coordinates via the crossbeam receiver.
    requests: std::sync::Mutex<VecDeque<Packet>>,
    replies: std::sync::Mutex<HashMap<u32, Packet>>,
    next_message_id: std::sync::Mutex<u32>,
    pub closed: std::sync::Mutex<bool>,
    pub role: Option<String>,
}

impl ChannelInner {
    pub(super) fn new(
        channel_id: u32,
        connection: Arc<ConnectionInner>,
        receiver: Receiver<Packet>,
        role: Option<String>,
    ) -> Self {
        Self {
            channel_id,
            connection,
            receiver,
            requests: std::sync::Mutex::new(VecDeque::new()),
            replies: std::sync::Mutex::new(HashMap::new()),
            next_message_id: std::sync::Mutex::new(1),
            closed: std::sync::Mutex::new(false),
            role,
        }
    }

    fn read_one_packet(&self, timeout: Option<Duration>) -> Result<(), ChannelError> {
        let is_closed = *self.closed.lock().unwrap();

        let packet = if is_closed {
            // When closed, drain any already-queued packets with a non-blocking recv
            self.receiver
                .try_recv()
                .map_err(|_| ChannelError::ConnectionClosed)?
        } else {
            match timeout {
                Some(t) => self
                    .receiver
                    .recv_timeout(t)
                    .map_err(|e| match e {
                        crossbeam_channel::RecvTimeoutError::Timeout => ChannelError::Timeout(t),
                        crossbeam_channel::RecvTimeoutError::Disconnected => {
                            ChannelError::ConnectionClosed
                        }
                    })?,
                None => self
                    .receiver
                    .recv()
                    .map_err(|_| ChannelError::ConnectionClosed)?,
            }
        };

        if is_shutdown(&packet) {
            return Err(ChannelError::ConnectionClosed);
        }

        if packet.is_reply {
            self.replies.lock().unwrap().insert(packet.message_id, packet);
        } else {
            self.requests.lock().unwrap().push_back(packet);
        }

        Ok(())
    }

    pub fn read_reply(&self, message_id: u32) -> Result<Packet, ChannelError> {
        let timeout = channel_timeout();
        loop {
            if let Some(packet) = self.replies.lock().unwrap().remove(&message_id) {
                return Ok(packet);
            }
            self.read_one_packet(Some(timeout))?;
        }
    }
}

/// A channel organizes packets sent over the protocol.
///
/// Every packet is attached to a single channel. There is always a control
/// channel with id 0 for protocol-level communication (handshake, run_test).
pub struct Channel {
    pub(super) inner: Arc<ChannelInner>,
}

impl Channel {
    pub(super) fn new(inner: Arc<ChannelInner>) -> Self {
        Self { inner }
    }

    /// The channel ID.
    pub fn channel_id(&self) -> u32 {
        self.inner.channel_id
    }

    /// Close this channel by sending a close notification packet.
    pub fn close(&self) {
        let mut closed = self.inner.closed.lock().unwrap();
        if *closed {
            return;
        }
        *closed = true;

        if self.inner.connection.running() {
            let _ = self.inner.connection.write_packet(&Packet {
                payload: CLOSE_CHANNEL_PAYLOAD.to_vec(),
                message_id: CLOSE_CHANNEL_MESSAGE_ID,
                channel_id: self.inner.channel_id,
                is_reply: false,
            });
        }
    }

    /// Send a CBOR request and return a PendingRequest for the reply.
    pub fn send_request(&self, payload: &ciborium::Value) -> Result<PendingRequest, ChannelError> {
        let mut cbor_bytes = Vec::new();
        ciborium::into_writer(payload, &mut cbor_bytes)
            .map_err(|e| ChannelError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;

        let packet = self.write_request(cbor_bytes)?;
        Ok(PendingRequest {
            channel: Arc::clone(&self.inner),
            message_id: packet.message_id,
            consumed: false,
        })
    }

    /// Write a raw request packet. Returns the sent packet (for its message_id).
    pub fn write_request(&self, payload: Vec<u8>) -> Result<Packet, ChannelError> {
        let mut next_id = self.inner.next_message_id.lock().unwrap();
        let message_id = *next_id;
        *next_id += 1;

        let packet = Packet {
            payload,
            channel_id: self.inner.channel_id,
            is_reply: false,
            message_id,
        };
        self.inner.connection.write_packet(&packet)?;
        Ok(packet)
    }

    /// Process incoming requests until `until` returns true.
    ///
    /// Each request is CBOR-decoded, passed to `handler`, and the result is
    /// CBOR-encoded as a reply. If the handler returns an error, an error
    /// reply is sent.
    pub fn handle_requests<F>(&self, mut handler: F, until: impl Fn() -> bool) -> Result<(), ChannelError>
    where
        F: FnMut(ciborium::Value) -> Result<ciborium::Value, HandleRequestError>,
    {
        let timeout = channel_timeout();
        while !until() {
            let packet = self.read_request(Some(timeout))?;
            let message: ciborium::Value = ciborium::from_reader(&packet.payload[..])
                .map_err(|e| ChannelError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;

            match handler(message) {
                Ok(result) => {
                    self.write_reply(packet.message_id, &result)?;
                }
                Err(HandleRequestError::Application { error, error_type }) => {
                    self.write_reply_error(packet.message_id, &error, &error_type)?;
                }
                Err(HandleRequestError::Fatal(e)) => {
                    self.write_reply_error(
                        packet.message_id,
                        &e.to_string(),
                        &format!("{:?}", e),
                    )?;
                    return Err(e);
                }
            }
        }
        Ok(())
    }

    /// Read a request packet from this channel.
    pub fn read_request(&self, timeout: Option<Duration>) -> Result<Packet, ChannelError> {
        loop {
            if let Some(packet) = self.inner.requests.lock().unwrap().pop_front() {
                return Ok(packet);
            }
            self.inner.read_one_packet(timeout)?;
        }
    }

    /// Write a CBOR reply with `{"result": value}`.
    pub fn write_reply(&self, message_id: u32, value: &ciborium::Value) -> Result<(), ChannelError> {
        let reply = ciborium::Value::Map(vec![(
            ciborium::Value::Text("result".to_string()),
            value.clone(),
        )]);
        let mut cbor_bytes = Vec::new();
        ciborium::into_writer(&reply, &mut cbor_bytes)
            .map_err(|e| ChannelError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
        self.write_reply_bytes(message_id, cbor_bytes)
    }

    /// Write a CBOR error reply with `{"error": msg, "type": error_type}`.
    pub fn write_reply_error(
        &self,
        message_id: u32,
        error: &str,
        error_type: &str,
    ) -> Result<(), ChannelError> {
        let reply = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("error".to_string()),
                ciborium::Value::Text(error.to_string()),
            ),
            (
                ciborium::Value::Text("type".to_string()),
                ciborium::Value::Text(error_type.to_string()),
            ),
        ]);
        let mut cbor_bytes = Vec::new();
        ciborium::into_writer(&reply, &mut cbor_bytes)
            .map_err(|e| ChannelError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e)))?;
        self.write_reply_bytes(message_id, cbor_bytes)
    }

    /// Write raw reply bytes.
    pub fn write_reply_bytes(&self, message_id: u32, payload: Vec<u8>) -> Result<(), ChannelError> {
        self.inner.connection.write_packet(&Packet {
            payload,
            channel_id: self.inner.channel_id,
            is_reply: true,
            message_id,
        })?;
        Ok(())
    }
}

impl std::fmt::Display for Channel {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match (&self.inner.connection.name, &self.inner.role) {
            (None, None) => write!(f, "Channel {}", self.inner.channel_id),
            (Some(name), None) => write!(f, "{name} channel [id={}]", self.inner.channel_id),
            (Some(name), Some(role)) => {
                write!(f, "{name} channel [id={}] ({role})", self.inner.channel_id)
            }
            (None, Some(role)) => write!(f, "Channel {} ({role})", self.inner.channel_id),
        }
    }
}

/// Errors from request handlers in `handle_requests`.
pub enum HandleRequestError {
    /// Application-level error: sent back to client as an error reply.
    Application { error: String, error_type: String },
    /// Fatal error: sent as error reply and propagated.
    Fatal(ChannelError),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_channel_error_display_io() {
        let e = ChannelError::Io(std::io::Error::new(
            std::io::ErrorKind::BrokenPipe,
            "pipe broke",
        ));
        assert_eq!(format!("{e}"), "IO error: pipe broke");
    }

    #[test]
    fn test_channel_error_display_request() {
        let e = ChannelError::Request(RequestError {
            message: "bad schema".to_string(),
            error_type: "SchemaError".to_string(),
        });
        assert_eq!(format!("{e}"), "RequestError(SchemaError): bad schema");
    }

    #[test]
    fn test_channel_error_display_already_consumed() {
        let e = ChannelError::AlreadyConsumed;
        assert_eq!(format!("{e}"), "PendingRequest already consumed");
    }

    #[test]
    fn test_channel_error_display_connection_closed() {
        let e = ChannelError::ConnectionClosed;
        assert_eq!(format!("{e}"), "Connection closed");
    }

    #[test]
    fn test_channel_error_display_timeout() {
        let e = ChannelError::Timeout(Duration::from_millis(1500));
        assert_eq!(format!("{e}"), "Timed out after 1.5s");
    }

    #[test]
    fn test_channel_error_from_io_error() {
        let io_err = std::io::Error::new(std::io::ErrorKind::NotFound, "file missing");
        let e: ChannelError = io_err.into();
        match e {
            ChannelError::Io(inner) => {
                assert_eq!(inner.kind(), std::io::ErrorKind::NotFound);
            }
            _ => panic!("expected ChannelError::Io"),
        }
    }
}
