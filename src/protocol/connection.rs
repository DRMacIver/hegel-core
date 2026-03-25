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
}
