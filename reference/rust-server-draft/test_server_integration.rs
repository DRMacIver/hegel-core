//! Integration tests for the Hegel server.
//!
//! These tests create socket pairs and exercise the server protocol,
//! covering server.rs and test_server.rs code paths.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::thread;

use hegel_core::protocol::connection::Connection;
use hegel_core::protocol::packet::{read_packet, write_packet, Packet};

/// Create a socket pair with reader/writer boxes.
fn socket_pair() -> (
    Box<dyn Read + Send>,
    Box<dyn Write + Send>,
    Box<dyn Read + Send>,
    Box<dyn Write + Send>,
) {
    let (a, b) = UnixStream::pair().unwrap();
    let a2 = a.try_clone().unwrap();
    let b2 = b.try_clone().unwrap();
    (
        Box::new(a),
        Box::new(a2),
        Box::new(b),
        Box::new(b2),
    )
}

fn cbor_map(entries: Vec<(&str, ciborium::Value)>) -> Vec<u8> {
    let map = ciborium::Value::Map(
        entries
            .into_iter()
            .map(|(k, v)| (ciborium::Value::Text(k.to_string()), v))
            .collect(),
    );
    let mut bytes = Vec::new();
    ciborium::into_writer(&map, &mut bytes).unwrap();
    bytes
}

fn send_handshake(writer: &mut dyn Write, reader: &mut dyn Read) {
    // Send handshake
    write_packet(
        writer,
        &Packet {
            channel_id: 0,
            message_id: 1,
            is_reply: false,
            payload: b"hegel_handshake_start".to_vec(),
        },
    )
    .unwrap();

    // Read handshake reply
    let reply = read_packet(reader).unwrap();
    assert!(reply.is_reply);
    let version = String::from_utf8_lossy(&reply.payload);
    assert!(version.starts_with("Hegel/"), "Got: {version}");
}

#[test]
fn test_server_handshake_and_basic_test() {
    let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

    // Start server in a thread
    let server_thread = thread::spawn(move || {
        let mut conn = Connection::new(server_reader, server_writer, Some("Test".to_string()));
        hegel_core::server::run_server_on_connection(&mut conn);
    });

    // Client: handshake
    send_handshake(&mut *client_writer, &mut *client_reader);

    // Client: send run_test
    let run_test_msg = cbor_map(vec![
        ("command", ciborium::Value::Text("run_test".to_string())),
        ("channel_id", ciborium::Value::Integer(1.into())),
        ("test_cases", ciborium::Value::Integer(5.into())),
    ]);
    write_packet(
        &mut *client_writer,
        &Packet {
            channel_id: 0,
            message_id: 2,
            is_reply: false,
            payload: run_test_msg,
        },
    )
    .unwrap();

    // Read run_test reply
    let reply = read_packet(&mut *client_reader).unwrap();
    assert!(reply.is_reply);

    // Handle 5 test cases
    for _ in 0..5 {
        // Read test_case event
        let event_pkt = read_packet(&mut *client_reader).unwrap();
        let event: ciborium::Value = ciborium::from_reader(&event_pkt.payload[..]).unwrap();

        // Extract channel_id for this test case
        let tc_channel_id = if let ciborium::Value::Map(ref entries) = event {
            entries
                .iter()
                .find(|(k, _)| k == &ciborium::Value::Text("channel_id".to_string()))
                .and_then(|(_, v)| match v {
                    ciborium::Value::Integer(i) => u32::try_from(*i).ok(),
                    _ => None,
                })
                .unwrap()
        } else {
            panic!("Expected map");
        };

        // Reply to test_case event
        let ack = cbor_map(vec![("result", ciborium::Value::Null)]);
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: event_pkt.channel_id,
                message_id: event_pkt.message_id,
                is_reply: true,
                payload: ack,
            },
        )
        .unwrap();

        // Send generate on test case channel
        let gen_msg = cbor_map(vec![
            ("command", ciborium::Value::Text("generate".to_string())),
            (
                "schema",
                ciborium::Value::Map(vec![(
                    ciborium::Value::Text("type".to_string()),
                    ciborium::Value::Text("boolean".to_string()),
                )]),
            ),
        ]);
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: tc_channel_id,
                message_id: 1,
                is_reply: false,
                payload: gen_msg,
            },
        )
        .unwrap();

        // Read generate reply
        let gen_reply = read_packet(&mut *client_reader).unwrap();
        assert!(gen_reply.is_reply);

        // Send mark_complete
        let mc_msg = cbor_map(vec![
            ("command", ciborium::Value::Text("mark_complete".to_string())),
            ("status", ciborium::Value::Text("VALID".to_string())),
        ]);
        write_packet(
            &mut *client_writer,
            &Packet {
                channel_id: tc_channel_id,
                message_id: 2,
                is_reply: false,
                payload: mc_msg,
            },
        )
        .unwrap();

        // Read mark_complete reply
        let mc_reply = read_packet(&mut *client_reader).unwrap();
        assert!(mc_reply.is_reply);
    }

    // Read test_done event
    let done_pkt = read_packet(&mut *client_reader).unwrap();
    let done: ciborium::Value = ciborium::from_reader(&done_pkt.payload[..]).unwrap();

    // Reply to test_done
    let ack = cbor_map(vec![("result", ciborium::Value::Null)]);
    write_packet(
        &mut *client_writer,
        &Packet {
            channel_id: done_pkt.channel_id,
            message_id: done_pkt.message_id,
            is_reply: true,
            payload: ack,
        },
    )
    .unwrap();

    // Close connection
    drop(client_writer);
    drop(client_reader);

    server_thread.join().unwrap();
}

#[test]
fn test_test_server_empty_test() {
    let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

    unsafe { std::env::set_var("HEGEL_PROTOCOL_TEST_MODE", "empty_test") };

    let server_thread = thread::spawn(move || {
        let mut conn = Connection::new(server_reader, server_writer, Some("Test".to_string()));
        hegel_core::test_server::run_test_server(&mut conn, "empty_test");
    });

    // Handshake
    send_handshake(&mut *client_writer, &mut *client_reader);

    // Send run_test
    let run_test_msg = cbor_map(vec![
        ("command", ciborium::Value::Text("run_test".to_string())),
        ("channel_id", ciborium::Value::Integer(1.into())),
        ("test_cases", ciborium::Value::Integer(5.into())),
    ]);
    write_packet(
        &mut *client_writer,
        &Packet {
            channel_id: 0,
            message_id: 2,
            is_reply: false,
            payload: run_test_msg,
        },
    )
    .unwrap();

    // Read run_test reply
    let reply = read_packet(&mut *client_reader).unwrap();
    assert!(reply.is_reply);

    // Read test_done event (empty_test sends it immediately)
    let done_pkt = read_packet(&mut *client_reader).unwrap();
    assert!(!done_pkt.is_reply);

    // Reply to test_done
    let ack = cbor_map(vec![("result", ciborium::Value::Null)]);
    write_packet(
        &mut *client_writer,
        &Packet {
            channel_id: done_pkt.channel_id,
            message_id: done_pkt.message_id,
            is_reply: true,
            payload: ack,
        },
    )
    .unwrap();

    drop(client_writer);
    drop(client_reader);

    server_thread.join().unwrap();
}
