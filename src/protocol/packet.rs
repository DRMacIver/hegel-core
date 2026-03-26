use std::io::{Read, Write};

use crate::protocol::error::ConnectionClosedError;

const PACKET_MAGIC: u32 = 0x4845474C; // "HEGL" in big-endian
const PACKET_HEADER_SIZE: usize = 20;
const PACKET_TERMINATOR: u8 = 0x0A;
const REPLY_BIT: u32 = 1 << 31;

/// Special payload sent on a channel when it is shut down. The shutdown
/// is not acked and is handled specially.
/// Chosen to be invalid CBOR as per RFC 8949 (reserved tag byte 0xFE).
pub const CLOSE_CHANNEL_PAYLOAD: &[u8] = &[0xFE];

/// Message ID used for close channel packets.
pub const CLOSE_CHANNEL_MESSAGE_ID: u32 = (1u32 << 31) - 1;

/// A logical message in the protocol.
///
/// Packets are the only valid way to send bytes over the wire. No "raw"
/// bytes are ever sent.
///
/// Wire format: 20-byte header (magic, CRC32, channel ID, message ID,
/// payload length) + variable payload + terminator byte (0x0A).
#[derive(Debug, Clone)]
pub struct Packet {
    pub channel_id: u32,
    pub message_id: u32,
    pub is_reply: bool,
    pub payload: Vec<u8>,
}

/// Write a packet to the given writer.
pub fn write_packet<W: Write + ?Sized>(writer: &mut W, packet: &Packet) -> std::io::Result<()> {
    let message_id = if packet.is_reply {
        packet.message_id | REPLY_BIT
    } else {
        packet.message_id
    };

    let mut header = [0u8; PACKET_HEADER_SIZE];
    header[0..4].copy_from_slice(&PACKET_MAGIC.to_be_bytes());
    // Checksum placeholder at 4..8, filled after
    header[8..12].copy_from_slice(&packet.channel_id.to_be_bytes());
    header[12..16].copy_from_slice(&message_id.to_be_bytes());
    header[16..20].copy_from_slice(&(packet.payload.len() as u32).to_be_bytes());

    // CRC32 over header (with checksum field zeroed) + payload
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&header);
    hasher.update(&packet.payload);
    let checksum = hasher.finalize();
    header[4..8].copy_from_slice(&checksum.to_be_bytes());

    writer.write_all(&header)?;
    writer.write_all(&packet.payload)?;
    writer.write_all(&[PACKET_TERMINATOR])?;
    writer.flush()?;

    Ok(())
}

/// Read exactly `n` bytes from the reader.
///
/// Returns `ConnectionClosedError` if the connection is closed before any
/// bytes are read, or `ProtocolError` if it closes mid-read.
fn read_exact<R: Read + ?Sized>(reader: &mut R, buf: &mut [u8]) -> std::io::Result<()> {
    match reader.read_exact(buf) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::UnexpectedEof => {
            Err(ConnectionClosedError {
                message: "Connection closed".to_string(),
            }
            .into())
        }
        Err(e) => Err(e),
    }
}

/// Read a packet from the given reader.
pub fn read_packet<R: Read + ?Sized>(reader: &mut R) -> std::io::Result<Packet> {
    let mut header = [0u8; PACKET_HEADER_SIZE];
    read_exact(reader, &mut header)?;

    let magic = u32::from_be_bytes([header[0], header[1], header[2], header[3]]);
    let checksum = u32::from_be_bytes([header[4], header[5], header[6], header[7]]);
    let channel_id = u32::from_be_bytes([header[8], header[9], header[10], header[11]]);
    let message_id_raw = u32::from_be_bytes([header[12], header[13], header[14], header[15]]);
    let length = u32::from_be_bytes([header[16], header[17], header[18], header[19]]);

    if magic != PACKET_MAGIC {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "Invalid magic number: expected 0x{PACKET_MAGIC:08X}, got 0x{magic:08X}"
            ),
        ));
    }

    let is_reply = message_id_raw & REPLY_BIT != 0;
    let message_id = message_id_raw & !REPLY_BIT;

    let mut payload = vec![0u8; length as usize];
    read_exact(reader, &mut payload)?;

    let mut terminator = [0u8; 1];
    read_exact(reader, &mut terminator)?;
    if terminator[0] != PACKET_TERMINATOR {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "Invalid terminator: expected 0x{PACKET_TERMINATOR:02X}, got 0x{:02X}",
                terminator[0]
            ),
        ));
    }

    // Verify CRC32: checksum over header (with checksum field zeroed) + payload
    let mut header_for_check = header;
    header_for_check[4..8].copy_from_slice(&[0, 0, 0, 0]);
    let mut hasher = crc32fast::Hasher::new();
    hasher.update(&header_for_check);
    hasher.update(&payload);
    let computed_checksum = hasher.finalize();
    if computed_checksum != checksum {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "Checksum mismatch: expected 0x{checksum:08X}, got 0x{computed_checksum:08X}"
            ),
        ));
    }

    Ok(Packet {
        channel_id,
        message_id,
        is_reply,
        payload,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;

    #[test]
    fn test_packet_roundtrip() {
        let (mut writer, mut reader) = UnixStream::pair().unwrap();

        let packet = Packet {
            channel_id: 1,
            message_id: 42,
            is_reply: false,
            payload: b"hello world".to_vec(),
        };
        write_packet(&mut writer, &packet).unwrap();

        let received = read_packet(&mut reader).unwrap();
        assert_eq!(received.channel_id, 1);
        assert_eq!(received.message_id, 42);
        assert!(!received.is_reply);
        assert_eq!(received.payload, b"hello world");
    }

    #[test]
    fn test_reply_packet() {
        let (mut writer, mut reader) = UnixStream::pair().unwrap();

        let packet = Packet {
            channel_id: 2,
            message_id: 100,
            is_reply: true,
            payload: b"response".to_vec(),
        };
        write_packet(&mut writer, &packet).unwrap();

        let received = read_packet(&mut reader).unwrap();
        assert_eq!(received.channel_id, 2);
        assert_eq!(received.message_id, 100);
        assert!(received.is_reply);
        assert_eq!(received.payload, b"response");
    }

    #[test]
    fn test_empty_payload() {
        let (mut writer, mut reader) = UnixStream::pair().unwrap();

        let packet = Packet {
            channel_id: 0,
            message_id: 1,
            is_reply: false,
            payload: vec![],
        };
        write_packet(&mut writer, &packet).unwrap();

        let received = read_packet(&mut reader).unwrap();
        assert_eq!(received.channel_id, 0);
        assert!(received.payload.is_empty());
    }

    #[test]
    fn test_close_channel_packet() {
        let (mut writer, mut reader) = UnixStream::pair().unwrap();

        let packet = Packet {
            channel_id: 5,
            message_id: CLOSE_CHANNEL_MESSAGE_ID,
            is_reply: false,
            payload: CLOSE_CHANNEL_PAYLOAD.to_vec(),
        };
        write_packet(&mut writer, &packet).unwrap();

        let received = read_packet(&mut reader).unwrap();
        assert_eq!(received.channel_id, 5);
        assert_eq!(received.message_id, CLOSE_CHANNEL_MESSAGE_ID);
        assert!(!received.is_reply);
        assert_eq!(received.payload, CLOSE_CHANNEL_PAYLOAD);
    }

    #[test]
    fn test_cbor_payload_roundtrip() {
        let (mut writer, mut reader) = UnixStream::pair().unwrap();

        let value = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("command".to_string()),
                ciborium::Value::Text("generate".to_string()),
            ),
            (
                ciborium::Value::Text("schema".to_string()),
                ciborium::Value::Map(vec![(
                    ciborium::Value::Text("type".to_string()),
                    ciborium::Value::Text("integer".to_string()),
                )]),
            ),
        ]);

        let mut cbor_bytes = Vec::new();
        ciborium::into_writer(&value, &mut cbor_bytes).unwrap();

        let packet = Packet {
            channel_id: 3,
            message_id: 7,
            is_reply: false,
            payload: cbor_bytes,
        };
        write_packet(&mut writer, &packet).unwrap();

        let received = read_packet(&mut reader).unwrap();
        let decoded: ciborium::Value = ciborium::from_reader(&received.payload[..]).unwrap();
        assert_eq!(decoded, value);
    }

    #[test]
    fn test_connection_closed() {
        let (writer, mut reader) = UnixStream::pair().unwrap();
        drop(writer); // close the write end

        let result = read_packet(&mut reader);
        assert!(result.is_err());
        assert_eq!(
            result.unwrap_err().kind(),
            std::io::ErrorKind::ConnectionAborted
        );
    }

    #[test]
    fn test_invalid_magic() {
        let mut data = Vec::new();
        // Write a header with wrong magic
        data.extend_from_slice(&0xDEADBEEFu32.to_be_bytes()); // wrong magic
        data.extend_from_slice(&0u32.to_be_bytes()); // checksum
        data.extend_from_slice(&0u32.to_be_bytes()); // channel
        data.extend_from_slice(&0u32.to_be_bytes()); // message_id
        data.extend_from_slice(&0u32.to_be_bytes()); // length
        data.push(PACKET_TERMINATOR);

        let result = read_packet(&mut &data[..]);
        assert!(result.is_err());
        let err = result.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(err.to_string().contains("Invalid magic number"));
    }

    #[test]
    fn test_invalid_terminator() {
        // Build a valid header + payload, but replace the terminator byte
        let packet = Packet {
            channel_id: 3,
            message_id: 7,
            is_reply: false,
            payload: b"test-payload".to_vec(),
        };
        let mut buf = Vec::new();
        write_packet(&mut buf, &packet).unwrap();
        // The last byte is the terminator (0x0A). Replace it with 0xFF.
        let last = buf.len() - 1;
        buf[last] = 0xFF;

        let result = read_packet(&mut &buf[..]);
        let err = result.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("Invalid terminator"),
            "expected 'Invalid terminator' error, got: {}",
            err
        );
    }

    #[test]
    fn test_checksum_mismatch() {
        // Build a valid packet, then corrupt a payload byte
        let packet = Packet {
            channel_id: 5,
            message_id: 11,
            is_reply: false,
            payload: b"original-data".to_vec(),
        };
        let mut buf = Vec::new();
        write_packet(&mut buf, &packet).unwrap();
        // Corrupt a byte in the payload area (after the 20-byte header)
        buf[PACKET_HEADER_SIZE] ^= 0x42;

        let result = read_packet(&mut &buf[..]);
        let err = result.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidData);
        assert!(
            err.to_string().contains("Checksum mismatch"),
            "expected 'Checksum mismatch' error, got: {}",
            err
        );
    }

    #[test]
    fn test_read_exact_non_eof_error_passthrough() {
        // A reader that returns a non-EOF error (e.g. PermissionDenied)
        // should pass through as-is (line 76), not be converted to ConnectionClosedError.
        struct FailReader;
        impl Read for FailReader {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "simulated permission error",
                ))
            }
        }

        let mut reader = FailReader;
        let result = read_packet(&mut reader);
        let err = result.unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        assert!(err.to_string().contains("simulated permission error"));
    }

    #[test]
    fn test_multiple_packets() {
        let (mut writer, mut reader) = UnixStream::pair().unwrap();

        for i in 0..5 {
            let packet = Packet {
                channel_id: 0,
                message_id: i,
                is_reply: i % 2 == 0,
                payload: format!("packet {i}").into_bytes(),
            };
            write_packet(&mut writer, &packet).unwrap();
        }

        for i in 0..5 {
            let received = read_packet(&mut reader).unwrap();
            assert_eq!(received.message_id, i);
            assert_eq!(received.is_reply, i % 2 == 0);
            assert_eq!(received.payload, format!("packet {i}").into_bytes());
        }
    }
}
