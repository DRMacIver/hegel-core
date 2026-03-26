use std::collections::HashMap;
use std::io::{Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};

use crossbeam_channel::Sender;

use crate::protocol::channel::{Channel, ChannelInner, shutdown_packet};
use crate::protocol::packet::{
    Packet, read_packet, write_packet, CLOSE_CHANNEL_MESSAGE_ID, CLOSE_CHANNEL_PAYLOAD,
};

const PROTOCOL_VERSION: f64 = 0.7;
const HANDSHAKE_STRING: &[u8] = b"hegel_handshake_start";

fn is_protocol_debug() -> bool {
    match std::env::var("HEGEL_PROTOCOL_DEBUG")
        .ok()
        .map(|s| s.to_lowercase())
        .as_deref()
    {
        Some("1") | Some("true") => true,
        Some("0") | Some("false") | None => false,
        Some(other) => panic!(
            "invalid value for HEGEL_PROTOCOL_DEBUG: expected '1', '0', 'true', 'false', or unset, but got {other:?}"
        ),
    }
}

/// Shared state of a connection, accessible from multiple threads.
pub struct ConnectionInner {
    pub name: Option<String>,
    debug: bool,
    running: AtomicBool,
    writer: Mutex<Box<dyn Write + Send>>,
    channel_senders: Mutex<HashMap<u32, Sender<Packet>>>,
    next_channel_id: Mutex<u32>,
}

impl ConnectionInner {
    pub fn running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
    }

    pub fn write_packet(&self, packet: &Packet) -> Result<(), std::io::Error> {
        let mut writer = self.writer.lock().unwrap();
        if self.debug {
            eprintln!(
                "[{}] SEND ch={} message_id={} {}: {:?}",
                self.name.as_deref().unwrap_or("?"),
                packet.channel_id,
                packet.message_id,
                if packet.is_reply { "reply" } else { "request" },
                String::from_utf8_lossy(&packet.payload),
            );
        }
        write_packet(&mut **writer, packet)
    }

    fn close(&self) {
        if !self.running.swap(false, Ordering::SeqCst) {
            return; // already closed
        }

        // Send shutdown sentinel to all channels
        let senders = self.channel_senders.lock().unwrap();
        for sender in senders.values() {
            let _ = sender.send(shutdown_packet());
        }
    }
}

/// The server-side half of the Hegel wire protocol.
///
/// A single connection supports multiple concurrent test executions via
/// channel multiplexing. The connection owns a background reader thread
/// that dispatches incoming packets to per-channel queues.
pub struct Connection {
    pub(super) inner: Arc<ConnectionInner>,
    handshake_done: bool,
    control_rx: Option<crossbeam_channel::Receiver<Packet>>,
}

impl Connection {
    /// Create a new server connection.
    ///
    /// Spawns a background reader thread that reads packets from `reader`
    /// and dispatches them to registered channels.
    pub fn new(
        reader: Box<dyn Read + Send>,
        writer: Box<dyn Write + Send>,
        name: Option<String>,
    ) -> Self {
        let debug = is_protocol_debug();

        // Pre-register channel 0 (control channel) before starting the
        // reader thread. Without this, the reader thread could receive the
        // handshake packet before the control channel is registered and
        // silently drop it.
        let mut initial_channels = HashMap::new();
        let (control_tx, control_rx) = crossbeam_channel::unbounded();
        initial_channels.insert(0u32, control_tx);

        let inner = Arc::new(ConnectionInner {
            name,
            debug,
            running: AtomicBool::new(true),
            writer: Mutex::new(writer),
            channel_senders: Mutex::new(initial_channels),
            next_channel_id: Mutex::new(1),
        });

        // Background reader thread
        let reader_inner = Arc::clone(&inner);
        std::thread::Builder::new()
            .name("hegel-reader".to_string())
            .spawn(move || {
                reader_loop(reader_inner, reader);
            })
            .expect("Failed to spawn reader thread");

        Self {
            inner,
            handshake_done: false,
            control_rx: Some(control_rx),
        }
    }

    /// Get or create the control channel (id 0).
    ///
    /// The first call creates and registers the channel. Subsequent calls
    /// will create a new channel handle that REPLACES the old sender, which
    /// is incorrect. Callers should store and reuse the returned channel.
    pub fn control_channel(&mut self) -> Channel {
        if let Some(rx) = self.control_rx.take() {
            // Use the pre-registered receiver to avoid race with reader thread
            let inner = Arc::new(ChannelInner::new(
                0,
                Arc::clone(&self.inner),
                rx,
                Some("Control".to_string()),
            ));
            Channel::new(inner)
        } else {
            self.make_channel(0, Some("Control".to_string()))
        }
    }

    /// Perform the server-side handshake.
    ///
    /// Returns the control channel which MUST be reused for all subsequent
    /// control channel operations.
    pub fn receive_handshake(&mut self) -> Result<Channel, std::io::Error> {
        assert!(!self.handshake_done);
        self.handshake_done = true;

        let control = self.control_channel();
        let packet = control
            .read_request(None)
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::InvalidData, e.to_string()))?;

        if packet.payload != HANDSHAKE_STRING {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!(
                    "Invalid handshake: expected {:?}, got {:?}",
                    String::from_utf8_lossy(HANDSHAKE_STRING),
                    String::from_utf8_lossy(&packet.payload),
                ),
            ));
        }

        control
            .write_reply_bytes(
                packet.message_id,
                format!("Hegel/{PROTOCOL_VERSION}").into_bytes(),
            )
            .map_err(|e| std::io::Error::new(std::io::ErrorKind::Other, e.to_string()))?;

        Ok(control)
    }

    /// Create a new server-created channel (even IDs).
    pub fn new_channel(&self, role: Option<String>) -> Channel {
        assert!(self.handshake_done);
        let mut next = self.inner.next_channel_id.lock().unwrap();
        let channel_id = *next << 1; // server channels get even ids
        *next += 1;
        self.make_channel(channel_id, role)
    }

    /// Register a channel created by the client (odd IDs).
    pub fn register_client_channel(&self, channel_id: u32, role: Option<String>) -> Channel {
        assert!(self.handshake_done);
        assert!(channel_id & 1 == 1, "Client channels must have odd IDs");
        assert!(
            !self.inner.channel_senders.lock().unwrap().contains_key(&channel_id),
            "Channel {channel_id} already registered"
        );
        self.make_channel(channel_id, role)
    }

    /// Whether the connection is still running.
    pub fn running(&self) -> bool {
        self.inner.running()
    }

    /// Close the connection and clean up resources.
    pub fn close(&self) {
        self.inner.close();
    }

    fn make_channel(&self, channel_id: u32, role: Option<String>) -> Channel {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut senders = self.inner.channel_senders.lock().unwrap();
        if senders.contains_key(&channel_id) {
            panic!(
                "Channel {channel_id} already registered. \
                 Channels must not be created twice — store and reuse the channel handle."
            );
        }
        senders.insert(channel_id, tx);
        let inner = Arc::new(ChannelInner::new(
            channel_id,
            Arc::clone(&self.inner),
            rx,
            role,
        ));
        Channel::new(inner)
    }
    /// Create a lightweight handle that can be sent to another thread.
    /// The handle can create new channels and write packets.
    pub fn clone_for_thread(&self) -> ConnectionHandle {
        ConnectionHandle {
            inner: Arc::clone(&self.inner),
            handshake_done: self.handshake_done,
        }
    }
}

/// A thread-safe handle to a Connection, for use in spawned threads.
pub struct ConnectionHandle {
    pub(crate) inner: Arc<ConnectionInner>,
    handshake_done: bool,
}

impl ConnectionHandle {
    pub fn new_channel(&self, role: Option<String>) -> Channel {
        assert!(self.handshake_done);
        let mut next = self.inner.next_channel_id.lock().unwrap();
        let channel_id = *next << 1;
        *next += 1;
        self.make_channel(channel_id, role)
    }

    fn make_channel(&self, channel_id: u32, role: Option<String>) -> Channel {
        let (tx, rx) = crossbeam_channel::unbounded();
        let mut senders = self.inner.channel_senders.lock().unwrap();
        if senders.contains_key(&channel_id) {
            panic!("Channel {channel_id} already registered");
        }
        senders.insert(channel_id, tx);
        drop(senders);
        let inner = Arc::new(ChannelInner::new(
            channel_id,
            Arc::clone(&self.inner),
            rx,
            role,
        ));
        Channel::new(inner)
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.close();
    }
}

fn reader_loop(inner: Arc<ConnectionInner>, mut reader: Box<dyn Read + Send>) {
    loop {
        if !inner.running() {
            break;
        }

        match read_packet(&mut *reader) {
            Ok(packet) => {
                if inner.debug {
                    eprintln!(
                        "[{}] RECEIVE ch={} message_id={} {}: {:?}",
                        inner.name.as_deref().unwrap_or("?"),
                        packet.channel_id,
                        packet.message_id,
                        if packet.is_reply { "reply" } else { "request" },
                        String::from_utf8_lossy(&packet.payload),
                    );
                }

                // Handle close channel notification
                if packet.payload == CLOSE_CHANNEL_PAYLOAD
                    && packet.message_id == CLOSE_CHANNEL_MESSAGE_ID
                {
                    if inner.debug {
                        eprintln!(
                            "[{}] Received close for channel {}",
                            inner.name.as_deref().unwrap_or("?"),
                            packet.channel_id,
                        );
                    }
                    // Send shutdown to this specific channel
                    let senders = inner.channel_senders.lock().unwrap();
                    if let Some(sender) = senders.get(&packet.channel_id) {
                        let _ = sender.send(shutdown_packet());
                    }
                    continue;
                }

                let senders = inner.channel_senders.lock().unwrap();
                if let Some(sender) = senders.get(&packet.channel_id) {
                    let _ = sender.send(packet);
                }
                // Packets for unknown channels are silently dropped
            }
            Err(_) => {
                // Stream closed or error
                if inner.running() {
                    inner.close();
                }
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    fn socket_pair() -> (Box<dyn Read + Send>, Box<dyn Write + Send>, Box<dyn Read + Send>, Box<dyn Write + Send>) {
        let (a, b) = UnixStream::pair().unwrap();
        let a_clone = a.try_clone().unwrap();
        let b_clone = b.try_clone().unwrap();
        (
            Box::new(a) as Box<dyn Read + Send>,
            Box::new(a_clone) as Box<dyn Write + Send>,
            Box::new(b) as Box<dyn Read + Send>,
            Box::new(b_clone) as Box<dyn Write + Send>,
        )
    }

    #[test]
    fn test_handshake() {
        let (server_reader, server_writer, _client_reader, mut client_writer) = socket_pair();

        let mut conn = Connection::new(server_reader, server_writer, Some("Test".to_string()));

        // Client sends handshake
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: 0,
                message_id: 1,
                is_reply: false,
                payload: HANDSHAKE_STRING.to_vec(),
            },
        )
        .unwrap();

        conn.receive_handshake().unwrap();
    }

    #[test]
    fn test_channel_request_reply() {
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

        let mut conn = Connection::new(server_reader, server_writer, Some("Test".to_string()));

        // Do handshake first
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: 0,
                message_id: 1,
                is_reply: false,
                payload: HANDSHAKE_STRING.to_vec(),
            },
        )
        .unwrap();
        conn.receive_handshake().unwrap();

        // Read the handshake reply from the server side
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);
        assert!(String::from_utf8_lossy(&reply.payload).starts_with("Hegel/"));

        // Client sends a request on channel 1 (odd = client channel)
        let request_payload = ciborium::Value::Map(vec![(
            ciborium::Value::Text("command".to_string()),
            ciborium::Value::Text("test".to_string()),
        )]);
        let mut cbor_bytes = Vec::new();
        ciborium::into_writer(&request_payload, &mut cbor_bytes).unwrap();

        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: 1,
                message_id: 1,
                is_reply: false,
                payload: cbor_bytes,
            },
        )
        .unwrap();

        // Server reads request from channel 1
        let channel = conn.register_client_channel(1, Some("Test channel".to_string()));
        let packet = channel.read_request(Some(std::time::Duration::from_secs(5))).unwrap();
        assert_eq!(packet.channel_id, 1);

        // Server sends reply
        channel.write_reply(packet.message_id, &ciborium::Value::Bool(true)).unwrap();

        // Client reads reply
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);
        assert_eq!(reply.message_id, 1);
    }

    #[test]
    fn test_server_send_request() {
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

        let mut conn = Connection::new(server_reader, server_writer, Some("Test".to_string()));

        // Handshake
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: 0,
                message_id: 1,
                is_reply: false,
                payload: HANDSHAKE_STRING.to_vec(),
            },
        )
        .unwrap();
        conn.receive_handshake().unwrap();
        let _hs_reply = read_packet(&mut *client_reader).unwrap();

        // Server creates a channel and sends a request
        let channel = conn.new_channel(Some("Test".to_string()));
        let channel_id = channel.channel_id();
        assert_eq!(channel_id % 2, 0); // server channels are even

        let request = ciborium::Value::Map(vec![(
            ciborium::Value::Text("event".to_string()),
            ciborium::Value::Text("test_case".to_string()),
        )]);
        let mut pending = channel.send_request(&request).unwrap();

        // Client reads the request
        let server_req = read_packet(&mut *client_reader).unwrap();
        assert_eq!(server_req.channel_id, channel_id);
        assert!(!server_req.is_reply);

        // Client sends reply
        let reply = ciborium::Value::Map(vec![(
            ciborium::Value::Text("result".to_string()),
            ciborium::Value::Null,
        )]);
        let mut reply_bytes = Vec::new();
        ciborium::into_writer(&reply, &mut reply_bytes).unwrap();
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id,
                message_id: server_req.message_id,
                is_reply: true,
                payload: reply_bytes,
            },
        )
        .unwrap();

        // Server gets the reply
        let result = pending.get().unwrap();
        assert_eq!(result, ciborium::Value::Null);
    }

    /// Helper: do handshake and drain the reply from the client reader
    fn do_handshake(
        conn: &mut Connection,
        client_writer: &mut dyn Write,
        client_reader: &mut dyn Read,
    ) {
        write_packet(
            client_writer,
            &Packet {
                channel_id: 0,
                message_id: 1,
                is_reply: false,
                payload: HANDSHAKE_STRING.to_vec(),
            },
        )
        .unwrap();
        conn.receive_handshake().unwrap();
        let _hs_reply = read_packet(client_reader).unwrap();
    }

    #[test]
    fn test_close_connection_twice() {
        // Exercises the "already closed" early return in ConnectionInner::close (line 62)
        let (server_reader, server_writer, _cr, mut cw) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("CloseTest".to_string()));
        write_packet(
            &mut *cw,
            &Packet {
                channel_id: 0,
                message_id: 1,
                is_reply: false,
                payload: HANDSHAKE_STRING.to_vec(),
            },
        )
        .unwrap();
        conn.receive_handshake().unwrap();

        conn.close();
        assert!(!conn.running());
        // Second close should not panic
        conn.close();
        assert!(!conn.running());
    }

    #[test]
    fn test_channel_close_sends_notification() {
        // Exercises Channel::close() (lines 231-244)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("ChanClose".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.new_channel(Some("Closeable".to_string()));
        let ch_id = channel.channel_id();

        // Close the channel — should send a CLOSE_CHANNEL packet
        channel.close();

        // Client should receive the close notification
        let pkt = read_packet(&mut *client_reader).unwrap();
        assert_eq!(pkt.channel_id, ch_id);
        assert_eq!(pkt.payload, CLOSE_CHANNEL_PAYLOAD);
        assert_eq!(pkt.message_id, CLOSE_CHANNEL_MESSAGE_ID);

        // Closing again should be a no-op (line 233-234)
        channel.close();
    }

    #[test]
    fn test_write_reply_error() {
        // Exercises Channel::write_reply_error (lines 336-355)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("ErrReply".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        // Client sends a request on channel 1
        let req = ciborium::Value::Map(vec![(
            ciborium::Value::Text("command".to_string()),
            ciborium::Value::Text("fail-me".to_string()),
        )]);
        let mut cbor = Vec::new();
        ciborium::into_writer(&req, &mut cbor).unwrap();
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: 1,
                message_id: 1,
                is_reply: false,
                payload: cbor,
            },
        )
        .unwrap();

        let channel = conn.register_client_channel(1, Some("ErrChan".to_string()));
        let packet = channel.read_request(Some(std::time::Duration::from_secs(5))).unwrap();

        // Send error reply
        channel
            .write_reply_error(packet.message_id, "something broke", "TestError")
            .unwrap();

        // Client reads the error reply
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);
        let decoded: ciborium::Value = ciborium::from_reader(&reply.payload[..]).unwrap();
        if let ciborium::Value::Map(entries) = decoded {
            let has_error = entries.iter().any(|(k, v)| {
                k == &ciborium::Value::Text("error".to_string())
                    && v == &ciborium::Value::Text("something broke".to_string())
            });
            assert!(has_error, "reply should contain error field");
        } else {
            panic!("expected CBOR map");
        }
    }

    #[test]
    fn test_pending_request_error_response() {
        // Exercises PendingRequest::get() error parsing (lines 50-64)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("PReq".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.new_channel(Some("PReqChan".to_string()));
        let ch_id = channel.channel_id();

        let request = ciborium::Value::Map(vec![(
            ciborium::Value::Text("action".to_string()),
            ciborium::Value::Text("do-thing".to_string()),
        )]);
        let mut pending = channel.send_request(&request).unwrap();

        // Client reads request
        let _ = read_packet(&mut *client_reader).unwrap();

        // Client sends error reply
        let error_reply = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("error".to_string()),
                ciborium::Value::Text("request denied".to_string()),
            ),
            (
                ciborium::Value::Text("type".to_string()),
                ciborium::Value::Text("DeniedError".to_string()),
            ),
        ]);
        let mut err_bytes = Vec::new();
        ciborium::into_writer(&error_reply, &mut err_bytes).unwrap();
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: ch_id,
                message_id: 1,
                is_reply: true,
                payload: err_bytes,
            },
        )
        .unwrap();

        // Server gets the error
        let result = pending.get();
        match result {
            Err(crate::protocol::channel::ChannelError::Request(e)) => {
                assert_eq!(e.message, "request denied");
                assert_eq!(e.error_type, "DeniedError");
            }
            other => panic!("expected Request error, got {other:?}"),
        }
    }

    #[test]
    fn test_pending_request_already_consumed() {
        // Exercises PendingRequest::get() already-consumed path (line 39)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("Consumed".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.new_channel(Some("ConsumeChan".to_string()));
        let ch_id = channel.channel_id();

        let request = ciborium::Value::Bool(true);
        let mut pending = channel.send_request(&request).unwrap();

        // Client reads request and sends reply
        let _ = read_packet(&mut *client_reader).unwrap();
        let reply = ciborium::Value::Map(vec![(
            ciborium::Value::Text("result".to_string()),
            ciborium::Value::Null,
        )]);
        let mut reply_bytes = Vec::new();
        ciborium::into_writer(&reply, &mut reply_bytes).unwrap();
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: ch_id,
                message_id: 1,
                is_reply: true,
                payload: reply_bytes,
            },
        )
        .unwrap();

        // First get succeeds
        let _ = pending.get().unwrap();

        // Second get returns AlreadyConsumed
        match pending.get() {
            Err(crate::protocol::channel::ChannelError::AlreadyConsumed) => {}
            other => panic!("expected AlreadyConsumed, got {other:?}"),
        }
    }

    #[test]
    fn test_pending_request_raw_payload_passthrough() {
        // When reply is not a Map (or has no result/error field), return it as-is (line 77)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("Raw".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.new_channel(Some("RawChan".to_string()));
        let ch_id = channel.channel_id();

        let request = ciborium::Value::Bool(true);
        let mut pending = channel.send_request(&request).unwrap();

        // Client reads request
        let _ = read_packet(&mut *client_reader).unwrap();

        // Client sends a non-Map reply (just a CBOR integer)
        let raw_reply = ciborium::Value::Integer(42.into());
        let mut raw_bytes = Vec::new();
        ciborium::into_writer(&raw_reply, &mut raw_bytes).unwrap();
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: ch_id,
                message_id: 1,
                is_reply: true,
                payload: raw_bytes,
            },
        )
        .unwrap();

        let result = pending.get().unwrap();
        assert_eq!(result, ciborium::Value::Integer(42.into()));
    }

    #[test]
    fn test_channel_display_all_variants() {
        // Exercises Channel Display impl (lines 371-378)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("DispConn".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        // (Some(name), Some(role)) — server channel with role
        let ch1 = conn.new_channel(Some("Worker".to_string()));
        let s1 = format!("{ch1}");
        assert!(s1.contains("DispConn"), "expected connection name in '{s1}'");
        assert!(s1.contains("Worker"), "expected role in '{s1}'");

        // (Some(name), None) — server channel without role
        let ch2 = conn.new_channel(None);
        let s2 = format!("{ch2}");
        assert!(s2.contains("DispConn"), "expected connection name in '{s2}'");

        // Clean up
        conn.close();
    }

    #[test]
    fn test_connection_handle_new_channel() {
        // Exercises ConnectionHandle::new_channel (lines 248-253)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("Handle".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let handle = conn.clone_for_thread();
        let channel = handle.new_channel(Some("FromHandle".to_string()));
        assert_eq!(channel.channel_id() % 2, 0); // server channels are even

        conn.close();
    }

    #[test]
    fn test_invalid_handshake_rejected() {
        // Exercises invalid handshake error path (lines 163-168)
        let (server_reader, server_writer, _cr, mut cw) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("BadHS".to_string()));

        // Client sends wrong handshake
        write_packet(
            &mut *cw,
            &Packet {
                channel_id: 0,
                message_id: 1,
                is_reply: false,
                payload: b"wrong_handshake".to_vec(),
            },
        )
        .unwrap();

        let result = conn.receive_handshake();
        let err = result.err().expect("expected handshake to fail");
        assert!(
            err.to_string().contains("Invalid handshake"),
            "expected 'Invalid handshake' error, got: {}",
            err
        );
    }

    #[test]
    fn test_client_close_channel_notification() {
        // Exercises reader_loop close-channel handling (lines 300-315)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("ClCh".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.register_client_channel(1, Some("ClientCh".to_string()));

        // Client sends a close-channel notification for channel 1
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: 1,
                message_id: CLOSE_CHANNEL_MESSAGE_ID,
                is_reply: false,
                payload: CLOSE_CHANNEL_PAYLOAD.to_vec(),
            },
        )
        .unwrap();

        // The channel should get ConnectionClosed when trying to read
        let result = channel.read_request(Some(std::time::Duration::from_secs(2)));
        assert!(result.is_err());

        conn.close();
    }

    #[test]
    fn test_handle_requests_ok_and_application_error() {
        // Exercises handle_requests (lines 283-310): Ok path and Application error path
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("HR".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.register_client_channel(1, Some("HRChan".to_string()));

        // Client sends two requests
        for i in 1..=2 {
            let req = ciborium::Value::Map(vec![(
                ciborium::Value::Text("n".to_string()),
                ciborium::Value::Integer(i.into()),
            )]);
            let mut cbor = Vec::new();
            ciborium::into_writer(&req, &mut cbor).unwrap();
            write_packet(
                &mut *client_writer,
                &Packet {
                    channel_id: 1,
                    message_id: i as u32,
                    is_reply: false,
                    payload: cbor,
                },
            )
            .unwrap();
        }

        let call_count = std::sync::Arc::new(std::sync::atomic::AtomicU32::new(0));
        let cc_handler = call_count.clone();
        let cc_until = call_count.clone();
        let result = channel.handle_requests(
            move |_msg| {
                let n = cc_handler.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
                if n == 1 {
                    // First request: success
                    Ok(ciborium::Value::Text("ok".to_string()))
                } else {
                    // Second request: application error
                    Err(crate::protocol::channel::HandleRequestError::Application {
                        error: "test failure".to_string(),
                        error_type: "TestError".to_string(),
                    })
                }
            },
            move || cc_until.load(std::sync::atomic::Ordering::SeqCst) >= 2,
        );
        assert!(result.is_ok());
        assert_eq!(call_count.load(std::sync::atomic::Ordering::SeqCst), 2);

        // Client reads both replies
        let reply1 = read_packet(&mut *client_reader).unwrap();
        assert!(reply1.is_reply);

        let reply2 = read_packet(&mut *client_reader).unwrap();
        assert!(reply2.is_reply);
        let decoded: ciborium::Value = ciborium::from_reader(&reply2.payload[..]).unwrap();
        if let ciborium::Value::Map(entries) = decoded {
            let has_error = entries.iter().any(|(k, _)| {
                k == &ciborium::Value::Text("error".to_string())
            });
            assert!(has_error, "second reply should be error");
        }

        conn.close();
    }

    #[test]
    fn test_pending_request_error_non_text_error_value() {
        // Exercises PendingRequest::get() where error value is not Text (line 52)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("NonText".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.new_channel(Some("NTChan".to_string()));
        let ch_id = channel.channel_id();

        let request = ciborium::Value::Bool(true);
        let mut pending = channel.send_request(&request).unwrap();

        // Client reads request
        let _ = read_packet(&mut *client_reader).unwrap();

        // Client sends error reply with non-text error value
        let error_reply = ciborium::Value::Map(vec![(
            ciborium::Value::Text("error".to_string()),
            ciborium::Value::Integer(999.into()),
        )]);
        let mut err_bytes = Vec::new();
        ciborium::into_writer(&error_reply, &mut err_bytes).unwrap();
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: ch_id,
                message_id: 1,
                is_reply: true,
                payload: err_bytes,
            },
        )
        .unwrap();

        // Server gets the error — message should be Debug-formatted
        match pending.get() {
            Err(crate::protocol::channel::ChannelError::Request(e)) => {
                assert!(
                    e.message.contains("999"),
                    "expected formatted integer in error message, got: {}",
                    e.message
                );
                // No "type" field present, so error_type should be empty (unwrap_or_default)
                assert_eq!(e.error_type, "");
            }
            other => panic!("expected Request error, got {other:?}"),
        }
    }

    #[test]
    fn test_channel_read_request_timeout() {
        // Exercises ChannelInner::read_one_packet timeout path (line 176)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("TO".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.register_client_channel(1, Some("TOChan".to_string()));

        // Try to read with a very short timeout — no data sent, should timeout
        let result = channel.read_request(Some(std::time::Duration::from_millis(50)));
        match result {
            Err(crate::protocol::channel::ChannelError::Timeout(_)) => {}
            other => panic!("expected Timeout, got {other:?}"),
        }

        conn.close();
    }

    #[test]
    fn test_channel_read_after_connection_close() {
        // Exercises shutdown_packet handling in read_one_packet (line 189)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("ShutCh".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.register_client_channel(1, Some("ShutChan".to_string()));

        // Close connection — sends shutdown sentinels to all channels
        conn.close();

        // Channel should get ConnectionClosed
        let result = channel.read_request(Some(std::time::Duration::from_secs(1)));
        match result {
            Err(crate::protocol::channel::ChannelError::ConnectionClosed) => {}
            other => panic!("expected ConnectionClosed, got {other:?}"),
        }
    }

    #[test]
    fn test_channel_display_no_name_no_role() {
        // (None, None) path in Channel Display — channel with unnamed connection and no role
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, None);
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let ch = conn.new_channel(None);
        let s = format!("{ch}");
        assert!(
            s.starts_with("Channel "),
            "expected 'Channel <id>' format, got: '{s}'"
        );

        // (None, Some(role)) — no connection name, with role
        let ch2 = conn.new_channel(Some("DataRole".to_string()));
        let s2 = format!("{ch2}");
        assert!(
            s2.contains("DataRole"),
            "expected role in '{s2}'"
        );

        conn.close();
    }

    #[test]
    fn test_handle_requests_fatal_error() {
        // Exercises HandleRequestError::Fatal path (lines 300-306)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("Fatal".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.register_client_channel(1, Some("FatalCh".to_string()));

        // Client sends a request
        let req = ciborium::Value::Bool(true);
        let mut cbor = Vec::new();
        ciborium::into_writer(&req, &mut cbor).unwrap();
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: 1,
                message_id: 1,
                is_reply: false,
                payload: cbor,
            },
        )
        .unwrap();

        let result = channel.handle_requests(
            |_msg| {
                Err(crate::protocol::channel::HandleRequestError::Fatal(
                    crate::protocol::channel::ChannelError::Io(std::io::Error::new(
                        std::io::ErrorKind::Other,
                        "fatal test error",
                    )),
                ))
            },
            || false,
        );

        // Should propagate the fatal error
        assert!(result.is_err());

        // Client should receive the error reply
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);
        let decoded: ciborium::Value = ciborium::from_reader(&reply.payload[..]).unwrap();
        if let ciborium::Value::Map(entries) = decoded {
            let has_error = entries
                .iter()
                .any(|(k, _)| k == &ciborium::Value::Text("error".to_string()));
            assert!(has_error, "fatal error reply should contain error field");
        }

        conn.close();
    }

    #[test]
    fn test_pending_request_error_non_text_type_field() {
        // Exercises the _ => None branch for error_type parsing (channel.rs line 59)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("NTType".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.new_channel(Some("NTTypeCh".to_string()));
        let ch_id = channel.channel_id();

        let request = ciborium::Value::Bool(true);
        let mut pending = channel.send_request(&request).unwrap();

        // Client reads request
        let _ = read_packet(&mut *client_reader).unwrap();

        // Client sends error reply where "type" field is an integer, not text
        let error_reply = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("error".to_string()),
                ciborium::Value::Text("something failed".to_string()),
            ),
            (
                ciborium::Value::Text("type".to_string()),
                ciborium::Value::Integer(42.into()), // non-text type
            ),
        ]);
        let mut err_bytes = Vec::new();
        ciborium::into_writer(&error_reply, &mut err_bytes).unwrap();
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: ch_id,
                message_id: 1,
                is_reply: true,
                payload: err_bytes,
            },
        )
        .unwrap();

        match pending.get() {
            Err(crate::protocol::channel::ChannelError::Request(e)) => {
                assert_eq!(e.message, "something failed");
                // Non-text type field falls through to unwrap_or_default → empty string
                assert_eq!(e.error_type, "");
            }
            other => panic!("expected Request error, got {other:?}"),
        }
    }

    #[test]
    fn test_connection_close_from_reader_thread() {
        // Exercises reader_loop error path when connection closes (line 327)
        let (server_reader, server_writer, cr, cw) = socket_pair();
        let conn = Connection::new(server_reader, server_writer, Some("ReadClose".to_string()));

        // Drop both client ends — reader thread will get EOF and call close
        drop(cw);
        drop(cr);

        // Poll until the reader thread detects the closed connection
        for _ in 0..50 {
            if !conn.running() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }

        assert!(!conn.running(), "reader thread should have closed the connection");
    }

    #[test]
    fn test_channel_recv_disconnected() {
        // Exercises the Disconnected error path in recv_timeout (channel.rs line 178)
        // by dropping all senders for a channel
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("Disc".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.register_client_channel(1, Some("DiscCh".to_string()));

        // Remove the sender from the connection's map to simulate a disconnected channel
        {
            let mut senders = conn.inner.channel_senders.lock().unwrap();
            senders.remove(&1);
        }

        // Close the client side to trigger the reader loop to stop
        drop(client_writer);
        drop(client_reader);

        // Wait for reader to finish
        std::thread::sleep(std::time::Duration::from_millis(100));

        // Now the channel's receiver has no senders, so recv_timeout returns Disconnected
        let result = channel.read_request(Some(std::time::Duration::from_secs(1)));
        assert!(result.is_err());
    }

    #[test]
    fn test_read_closed_channel_drains_queue() {
        // Exercises the try_recv path when channel is closed (lines 167-169)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("Drain".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let channel = conn.register_client_channel(1, Some("DrainCh".to_string()));

        // Client sends a request
        let req = ciborium::Value::Bool(true);
        let mut cbor = Vec::new();
        ciborium::into_writer(&req, &mut cbor).unwrap();
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: 1,
                message_id: 1,
                is_reply: false,
                payload: cbor,
            },
        )
        .unwrap();

        // Small delay to let the reader thread process
        std::thread::sleep(std::time::Duration::from_millis(50));

        // Close the channel
        channel.close();

        // Should still be able to read the queued request
        let result = channel.read_request(Some(std::time::Duration::from_secs(1)));
        assert!(result.is_ok(), "should drain queued request after close");

        // Next read should fail with ConnectionClosed
        let result2 = channel.read_request(Some(std::time::Duration::from_millis(50)));
        assert!(result2.is_err());

        conn.close();
    }

    #[test]
    fn test_is_protocol_debug_true() {
        // We can't safely set env vars in parallel tests, but we can test
        // the function indirectly by creating a connection with debug=true.
        // The is_protocol_debug function reads HEGEL_PROTOCOL_DEBUG.
        // Since env vars are process-global, we test the debug path by
        // constructing a ConnectionInner with debug=true directly.
        let (tx, _rx) = crossbeam_channel::unbounded::<Packet>();
        let mut channels = HashMap::new();
        channels.insert(0u32, tx);

        let inner = Arc::new(ConnectionInner {
            name: Some("DebugTest".to_string()),
            debug: true,
            running: AtomicBool::new(true),
            writer: Mutex::new(Box::new(Vec::<u8>::new()) as Box<dyn Write + Send>),
            channel_senders: Mutex::new(channels),
            next_channel_id: Mutex::new(1),
        });

        // write_packet with debug=true should succeed (eprintln! is side-effect only)
        let packet = Packet {
            channel_id: 0,
            message_id: 42,
            is_reply: false,
            payload: b"debug-test-payload".to_vec(),
        };
        inner.write_packet(&packet).unwrap();

        // Also test reply path
        let reply_packet = Packet {
            channel_id: 0,
            message_id: 43,
            is_reply: true,
            payload: b"debug-reply-payload".to_vec(),
        };
        inner.write_packet(&reply_packet).unwrap();
    }

    #[test]
    fn test_debug_reader_loop_logging() {
        // Exercises debug logging in reader_loop (lines 289-295, 304-307)
        // by creating a connection with debug=true and sending packets through it
        let (a, b) = UnixStream::pair().unwrap();
        let a_clone = a.try_clone().unwrap();
        let b_clone = b.try_clone().unwrap();

        // Manually construct connection with debug=true
        let mut initial_channels = HashMap::new();
        let (control_tx, control_rx) = crossbeam_channel::unbounded();
        initial_channels.insert(0u32, control_tx);

        let inner = Arc::new(ConnectionInner {
            name: Some("DebugReader".to_string()),
            debug: true,
            running: AtomicBool::new(true),
            writer: Mutex::new(Box::new(a_clone) as Box<dyn Write + Send>),
            channel_senders: Mutex::new(initial_channels),
            next_channel_id: Mutex::new(1),
        });

        // Start reader loop in a thread
        let reader_inner = Arc::clone(&inner);
        let reader_handle = std::thread::spawn(move || {
            reader_loop(reader_inner, Box::new(b) as Box<dyn Read + Send>);
        });

        // Send a normal packet from "client" side (writing to a, read from b)
        let mut client_writer = b_clone;
        write_packet(
            &mut client_writer,
            &Packet {
                channel_id: 0,
                message_id: 1,
                is_reply: false,
                payload: b"hello-debug".to_vec(),
            },
        ).unwrap();

        // Wait for it to be processed
        let packet = control_rx.recv_timeout(std::time::Duration::from_secs(5)).unwrap();
        assert_eq!(packet.payload, b"hello-debug");

        // Now send a close-channel notification to exercise debug close logging (lines 304-307)
        write_packet(
            &mut client_writer,
            &Packet {
                channel_id: 0,
                message_id: CLOSE_CHANNEL_MESSAGE_ID,
                is_reply: false,
                payload: CLOSE_CHANNEL_PAYLOAD.to_vec(),
            },
        ).unwrap();

        // Give reader time to process the close
        std::thread::sleep(std::time::Duration::from_millis(100));

        // Clean up
        inner.close();
        drop(client_writer);
        reader_handle.join().unwrap();
    }

    #[test]
    fn test_register_duplicate_client_channel_panics() {
        // Exercises the assertion in register_client_channel (line 198)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("DupCh".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let _ch1 = conn.register_client_channel(1, Some("First".to_string()));

        // Use catch_unwind to prevent panic-in-destructor abort
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ch2 = conn.register_client_channel(1, Some("Duplicate".to_string()));
        }));
        assert!(result.is_err(), "expected panic on duplicate channel registration");

        // Clean up explicitly before drop
        conn.close();
    }

    #[test]
    fn test_connection_handle_duplicate_channel_panics() {
        // Exercises the panic in ConnectionHandle::make_channel (line 260)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("DupHandle".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let handle = conn.clone_for_thread();

        // Pre-insert a channel_id that will collide with the next new_channel call
        {
            let (tx, _rx) = crossbeam_channel::unbounded();
            let mut senders = handle.inner.channel_senders.lock().unwrap();
            let next = *handle.inner.next_channel_id.lock().unwrap();
            let next_channel_id = next << 1;
            senders.insert(next_channel_id, tx);
        }

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ch = handle.new_channel(Some("Collision".to_string()));
        }));
        assert!(result.is_err(), "expected panic on duplicate channel in handle");

        conn.close();
    }

    #[test]
    fn test_make_channel_duplicate_panics() {
        // Exercises the panic in Connection::make_channel (lines 217-219)
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("DupMake".to_string()));
        do_handshake(&mut conn, &mut *client_writer, &mut *client_reader);

        let _ch = conn.new_channel(Some("First".to_string()));

        // Pre-insert a channel_id that will collide with the next new_channel call
        {
            let (tx, _rx) = crossbeam_channel::unbounded();
            let mut senders = conn.inner.channel_senders.lock().unwrap();
            let next = *conn.inner.next_channel_id.lock().unwrap();
            let next_channel_id = next << 1;
            senders.insert(next_channel_id, tx);
        }

        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let _ch2 = conn.new_channel(Some("Collision".to_string()));
        }));
        assert!(result.is_err(), "expected panic on duplicate channel");

        conn.close();
    }

    #[test]
    fn test_reader_loop_exits_when_not_running() {
        // Exercises the break in reader_loop when running() is false (line 283)
        let (a, b) = UnixStream::pair().unwrap();
        let a_clone = a.try_clone().unwrap();

        let mut initial_channels = HashMap::new();
        let (control_tx, _control_rx) = crossbeam_channel::unbounded();
        initial_channels.insert(0u32, control_tx);

        let inner = Arc::new(ConnectionInner {
            name: Some("BreakLoop".to_string()),
            debug: false,
            running: AtomicBool::new(true),
            writer: Mutex::new(Box::new(a_clone) as Box<dyn Write + Send>),
            channel_senders: Mutex::new(initial_channels),
            next_channel_id: Mutex::new(1),
        });

        // Set running to false before starting
        inner.running.store(false, Ordering::SeqCst);

        // Reader loop should exit immediately at the running() check
        let reader_inner = Arc::clone(&inner);
        let handle = std::thread::spawn(move || {
            reader_loop(reader_inner, Box::new(b) as Box<dyn Read + Send>);
        });

        // Should finish quickly
        handle.join().unwrap();
    }
}
