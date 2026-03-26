//! Test server that simulates error conditions for library conformance testing.
//!
//! When HEGEL_PROTOCOL_TEST_MODE is set, the hegel binary runs this simplified server
//! instead of the full ConjectureRunner-based server. Each mode injects a specific
//! error condition to validate that clients handle errors correctly.

use std::time::Duration;

use crate::protocol::channel::{Channel, ChannelError};
use crate::protocol::connection::Connection;

/// Run a test server in the specified error simulation mode.
pub fn run_test_server(connection: &mut Connection, mode: &str) {
    let control = connection
        .receive_handshake()
        .expect("Handshake failed");

    let result = match mode {
        "stop_test_on_generate" => mode_stop_test_on_generate(connection, &control),
        "stop_test_on_mark_complete" => mode_stop_test_on_mark_complete(connection, &control),
        "stop_test_on_collection_more" => mode_stop_test_on_collection_more(connection, &control),
        "stop_test_on_new_collection" => mode_stop_test_on_new_collection(connection, &control),
        "error_response" => mode_error_response(connection, &control),
        "empty_test" => mode_empty_test(connection, &control),
        _ => panic!("Unknown test mode: {mode:?}"),
    };

    if let Err(e) = result {
        match e {
            ChannelError::ConnectionClosed | ChannelError::Io(_) => {}
            other => eprintln!("Test server error: {other}"),
        }
    }

    connection.close();
}

fn wait_for_run_test(connection: &mut Connection, control: &Channel) -> Result<Channel, ChannelError> {
    let packet = control.read_request(None)?;
    let message: ciborium::Value =
        ciborium::from_reader(&packet.payload[..]).map_err(|e| {
            ChannelError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        })?;

    let command = cbor_get_str(&message, "command");
    assert_eq!(command, Some("run_test"), "Expected run_test command");

    let channel_id = cbor_get_u32(&message, "channel_id").expect("Missing channel_id");
    let test_channel =
        connection.register_client_channel(channel_id, Some("Test channel".to_string()));

    control.write_reply(packet.message_id, &ciborium::Value::Bool(true))?;

    Ok(test_channel)
}

fn send_test_case(
    connection: &Connection,
    test_channel: &Channel,
    is_final: bool,
) -> Result<Channel, ChannelError> {
    let data_channel = connection.new_channel(Some("Data".to_string()));
    let event = ciborium::Value::Map(vec![
        (
            ciborium::Value::Text("event".to_string()),
            ciborium::Value::Text("test_case".to_string()),
        ),
        (
            ciborium::Value::Text("channel_id".to_string()),
            ciborium::Value::Integer(data_channel.channel_id().into()),
        ),
        (
            ciborium::Value::Text("is_final".to_string()),
            ciborium::Value::Bool(is_final),
        ),
    ]);
    test_channel.send_request(&event)?.get()?;
    Ok(data_channel)
}

fn read_cbor_request(channel: &Channel, timeout: Option<Duration>) -> Result<(u32, ciborium::Value), ChannelError> {
    let packet = channel.read_request(timeout)?;
    let message: ciborium::Value =
        ciborium::from_reader(&packet.payload[..]).map_err(|e| {
            ChannelError::Io(std::io::Error::new(std::io::ErrorKind::InvalidData, e))
        })?;
    Ok((packet.message_id, message))
}

fn handle_normal_generate(data_channel: &Channel) -> Result<(), ChannelError> {
    let (msg_id, message) = read_cbor_request(data_channel, None)?;
    assert_eq!(cbor_get_str(&message, "command"), Some("generate"));
    data_channel.write_reply(msg_id, &ciborium::Value::Bool(true))
}

fn wait_for_mark_complete(data_channel: &Channel) -> Result<(u32, ciborium::Value), ChannelError> {
    let (msg_id, message) = read_cbor_request(data_channel, None)?;
    assert_eq!(cbor_get_str(&message, "command"), Some("mark_complete"));
    Ok((msg_id, message))
}

fn send_test_done(test_channel: &Channel, passed: bool) -> Result<(), ChannelError> {
    let results = ciborium::Value::Map(vec![
        (
            ciborium::Value::Text("passed".to_string()),
            ciborium::Value::Bool(passed),
        ),
        (
            ciborium::Value::Text("examples_run".to_string()),
            ciborium::Value::Integer(0.into()),
        ),
        (
            ciborium::Value::Text("valid_test_cases".to_string()),
            ciborium::Value::Integer(0.into()),
        ),
        (
            ciborium::Value::Text("invalid_test_cases".to_string()),
            ciborium::Value::Integer(0.into()),
        ),
        (
            ciborium::Value::Text("interesting_test_cases".to_string()),
            ciborium::Value::Integer(0.into()),
        ),
    ]);
    let event = ciborium::Value::Map(vec![
        (
            ciborium::Value::Text("event".to_string()),
            ciborium::Value::Text("test_done".to_string()),
        ),
        (
            ciborium::Value::Text("results".to_string()),
            results,
        ),
    ]);
    test_channel.send_request(&event)?.get()?;
    Ok(())
}

// --- Test modes ---

fn mode_stop_test_on_generate(connection: &mut Connection, control: &Channel) -> Result<(), ChannelError> {
    let test_channel = wait_for_run_test(connection, control)?;

    // First test case: handle normally
    let data_channel_1 = send_test_case(connection, &test_channel, false)?;
    handle_normal_generate(&data_channel_1)?;
    let (mc_id, _) = wait_for_mark_complete(&data_channel_1)?;
    data_channel_1.write_reply(mc_id, &ciborium::Value::Null)?;
    data_channel_1.close();

    // Second test case: StopTest on generate
    let data_channel_2 = send_test_case(connection, &test_channel, false)?;
    let (msg_id, message) = read_cbor_request(&data_channel_2, None)?;
    assert_eq!(cbor_get_str(&message, "command"), Some("generate"));
    data_channel_2.write_reply_error(msg_id, "StopTest", "StopTest")?;

    std::thread::sleep(Duration::from_millis(100));
    data_channel_2.close();

    send_test_done(&test_channel, true)
}

fn mode_stop_test_on_mark_complete(connection: &mut Connection, control: &Channel) -> Result<(), ChannelError> {
    let test_channel = wait_for_run_test(connection, control)?;

    let data_channel = send_test_case(connection, &test_channel, false)?;
    handle_normal_generate(&data_channel)?;

    let (mc_id, _) = wait_for_mark_complete(&data_channel)?;
    data_channel.write_reply_error(mc_id, "StopTest", "StopTest")?;

    std::thread::sleep(Duration::from_millis(100));
    data_channel.close();

    send_test_done(&test_channel, true)
}

fn handle_commands_until(data_channel: &Channel, stop_on: &str) -> Result<u32, ChannelError> {
    let mut collection_counter = 0u32;
    loop {
        let (msg_id, message) = read_cbor_request(data_channel, None)?;
        let command = cbor_get_str(&message, "command").unwrap_or("");

        if command == stop_on {
            return Ok(msg_id);
        }

        if command == "new_collection" {
            let name = format!("collection_{collection_counter}");
            collection_counter += 1;
            data_channel.write_reply(msg_id, &ciborium::Value::Text(name))?;
        } else {
            data_channel.write_reply(msg_id, &ciborium::Value::Null)?;
        }
    }
}

fn mode_stop_test_on_collection_more(connection: &mut Connection, control: &Channel) -> Result<(), ChannelError> {
    let test_channel = wait_for_run_test(connection, control)?;

    let data_channel = send_test_case(connection, &test_channel, false)?;
    let msg_id = handle_commands_until(&data_channel, "collection_more")?;
    data_channel.write_reply_error(msg_id, "StopTest", "StopTest")?;

    std::thread::sleep(Duration::from_millis(100));
    data_channel.close();

    send_test_done(&test_channel, true)
}

fn mode_stop_test_on_new_collection(connection: &mut Connection, control: &Channel) -> Result<(), ChannelError> {
    let test_channel = wait_for_run_test(connection, control)?;

    let data_channel = send_test_case(connection, &test_channel, false)?;
    let msg_id = handle_commands_until(&data_channel, "new_collection")?;
    data_channel.write_reply_error(msg_id, "StopTest", "StopTest")?;

    std::thread::sleep(Duration::from_millis(100));
    data_channel.close();

    send_test_done(&test_channel, true)
}

fn mode_error_response(connection: &mut Connection, control: &Channel) -> Result<(), ChannelError> {
    let test_channel = wait_for_run_test(connection, control)?;

    let data_channel = send_test_case(connection, &test_channel, false)?;
    let (msg_id, message) = read_cbor_request(&data_channel, None)?;
    assert_eq!(cbor_get_str(&message, "command"), Some("generate"));
    data_channel.write_reply_error(msg_id, "Simulated error for testing", "RequestError")?;

    // Client should send mark_complete with INTERESTING status after the error
    match read_cbor_request(&data_channel, Some(Duration::from_secs(2))) {
        Ok((mc_id, _)) => {
            let _ = data_channel.write_reply(mc_id, &ciborium::Value::Null);
        }
        Err(ChannelError::Timeout(_) | ChannelError::ConnectionClosed) => {}
        Err(e) => return Err(e),
    }

    data_channel.close();
    send_test_done(&test_channel, true)
}

fn mode_empty_test(connection: &mut Connection, control: &Channel) -> Result<(), ChannelError> {
    let test_channel = wait_for_run_test(connection, control)?;
    send_test_done(&test_channel, true)
}

// --- CBOR helpers ---

fn cbor_get_str<'a>(value: &'a ciborium::Value, key: &str) -> Option<&'a str> {
    if let ciborium::Value::Map(entries) = value {
        for (k, v) in entries {
            if k == &ciborium::Value::Text(key.to_string()) {
                if let ciborium::Value::Text(s) = v {
                    return Some(s.as_str());
                }
            }
        }
    }
    None
}

fn cbor_get_u32(value: &ciborium::Value, key: &str) -> Option<u32> {
    if let ciborium::Value::Map(entries) = value {
        for (k, v) in entries {
            if k == &ciborium::Value::Text(key.to_string()) {
                if let ciborium::Value::Integer(i) = v {
                    return Some(u32::try_from(*i).ok()?);
                }
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixStream;
    use std::io::{Read as _, Write as _};
    use crate::protocol::packet::{read_packet, write_packet, Packet};

    const HANDSHAKE_STRING: &[u8] = b"hegel_handshake_start";

    // ---- CBOR helper unit tests ----

    #[test]
    fn test_cbor_get_str_present() {
        let map = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("command".to_string()),
                ciborium::Value::Text("generate".to_string()),
            ),
        ]);
        assert_eq!(cbor_get_str(&map, "command"), Some("generate"));
    }

    #[test]
    fn test_cbor_get_str_missing_key() {
        let map = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("command".to_string()),
                ciborium::Value::Text("generate".to_string()),
            ),
        ]);
        assert_eq!(cbor_get_str(&map, "nonexistent"), None);
    }

    #[test]
    fn test_cbor_get_str_wrong_value_type() {
        let map = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("count".to_string()),
                ciborium::Value::Integer(42.into()),
            ),
        ]);
        assert_eq!(cbor_get_str(&map, "count"), None);
    }

    #[test]
    fn test_cbor_get_str_not_a_map() {
        let value = ciborium::Value::Text("just-a-string".to_string());
        assert_eq!(cbor_get_str(&value, "anything"), None);
    }

    #[test]
    fn test_cbor_get_u32_present() {
        let map = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("channel_id".to_string()),
                ciborium::Value::Integer(42.into()),
            ),
        ]);
        assert_eq!(cbor_get_u32(&map, "channel_id"), Some(42));
    }

    #[test]
    fn test_cbor_get_u32_missing_key() {
        let map = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("channel_id".to_string()),
                ciborium::Value::Integer(7.into()),
            ),
        ]);
        assert_eq!(cbor_get_u32(&map, "other_key"), None);
    }

    #[test]
    fn test_cbor_get_u32_wrong_value_type() {
        let map = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("channel_id".to_string()),
                ciborium::Value::Text("not-a-number".to_string()),
            ),
        ]);
        assert_eq!(cbor_get_u32(&map, "channel_id"), None);
    }

    #[test]
    fn test_cbor_get_u32_not_a_map() {
        let value = ciborium::Value::Integer(99.into());
        assert_eq!(cbor_get_u32(&value, "anything"), None);
    }

    // ---- Integration tests for test_server modes ----

    fn socket_pair() -> (Box<dyn std::io::Read + Send>, Box<dyn std::io::Write + Send>,
                         Box<dyn std::io::Read + Send>, Box<dyn std::io::Write + Send>) {
        let (a, b) = UnixStream::pair().unwrap();
        let a_clone = a.try_clone().unwrap();
        let b_clone = b.try_clone().unwrap();
        (
            Box::new(a) as Box<dyn std::io::Read + Send>,
            Box::new(a_clone) as Box<dyn std::io::Write + Send>,
            Box::new(b) as Box<dyn std::io::Read + Send>,
            Box::new(b_clone) as Box<dyn std::io::Write + Send>,
        )
    }

    fn do_client_handshake(
        client_writer: &mut dyn std::io::Write,
        client_reader: &mut dyn std::io::Read,
    ) {
        write_packet(
            client_writer,
            &Packet {
                channel_id: 0,
                message_id: 1,
                is_reply: false,
                payload: HANDSHAKE_STRING.to_vec(),
            },
        ).unwrap();

        let reply = read_packet(client_reader).unwrap();
        assert!(reply.is_reply);
        assert!(String::from_utf8_lossy(&reply.payload).starts_with("Hegel/"));
    }

    fn read_cbor_from_server(client_reader: &mut dyn std::io::Read) -> (Packet, ciborium::Value) {
        let packet = read_packet(client_reader).unwrap();
        let value: ciborium::Value = ciborium::from_reader(&packet.payload[..]).unwrap();
        (packet, value)
    }

    fn send_cbor_reply(
        client_writer: &mut dyn std::io::Write,
        channel_id: u32,
        message_id: u32,
        value: &ciborium::Value,
    ) {
        let mut bytes = Vec::new();
        ciborium::into_writer(value, &mut bytes).unwrap();
        write_packet(
            client_writer,
            &Packet {
                channel_id,
                message_id,
                is_reply: true,
                payload: bytes,
            },
        ).unwrap();
    }

    fn send_cbor_request(
        client_writer: &mut dyn std::io::Write,
        channel_id: u32,
        message_id: u32,
        value: &ciborium::Value,
    ) {
        let mut bytes = Vec::new();
        ciborium::into_writer(value, &mut bytes).unwrap();
        write_packet(
            client_writer,
            &Packet {
                channel_id,
                message_id,
                is_reply: false,
                payload: bytes,
            },
        ).unwrap();
    }

    /// Perform the client side of run_test: send run_test command on control channel,
    /// get back the test channel id.
    fn client_run_test(
        client_writer: &mut dyn std::io::Write,
        client_reader: &mut dyn std::io::Read,
        test_channel_id: u32,
    ) {
        // Server sends run_test event on control channel - wait for it
        // Actually, server reads run_test from control. Client must SEND run_test.
        let cmd = ciborium::Value::Map(vec![
            (
                ciborium::Value::Text("command".to_string()),
                ciborium::Value::Text("run_test".to_string()),
            ),
            (
                ciborium::Value::Text("channel_id".to_string()),
                ciborium::Value::Integer(test_channel_id.into()),
            ),
        ]);
        send_cbor_request(client_writer, 0, 2, &cmd);

        // Read the reply
        let reply = read_packet(client_reader).unwrap();
        assert!(reply.is_reply);
    }

    /// Read test_case event from server on the test channel
    fn client_read_test_case(client_reader: &mut dyn std::io::Read) -> (u32, u32) {
        let (packet, value) = read_cbor_from_server(client_reader);
        let event = cbor_get_str(&value, "event").unwrap();
        assert_eq!(event, "test_case");
        let data_channel_id = cbor_get_u32(&value, "channel_id").unwrap();
        // Reply to the test_case event
        (packet.channel_id, data_channel_id)
    }

    fn reply_to_test_case(
        client_writer: &mut dyn std::io::Write,
        test_channel_id: u32,
        message_id: u32,
    ) {
        let result = ciborium::Value::Map(vec![
            (ciborium::Value::Text("result".to_string()), ciborium::Value::Null),
        ]);
        send_cbor_reply(client_writer, test_channel_id, message_id, &result);
    }

    #[test]
    fn test_mode_empty_test() {
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

        let handle = std::thread::spawn(move || {
            let mut conn = Connection::new(server_reader, server_writer, Some("TestServer".to_string()));
            run_test_server(&mut conn, "empty_test");
        });

        do_client_handshake(&mut *client_writer, &mut *client_reader);

        // Send run_test command
        client_run_test(&mut *client_writer, &mut *client_reader, 1);

        // Server should send test_done
        let (packet, value) = read_cbor_from_server(&mut *client_reader);
        assert_eq!(cbor_get_str(&value, "event"), Some("test_done"));
        // Reply to test_done
        reply_to_test_case(&mut *client_writer, packet.channel_id, packet.message_id);

        // Drop client side to let server close
        drop(client_writer);
        drop(client_reader);
        handle.join().unwrap();
    }

    #[test]
    fn test_mode_stop_test_on_generate() {
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

        let handle = std::thread::spawn(move || {
            let mut conn = Connection::new(server_reader, server_writer, Some("TestServer".to_string()));
            run_test_server(&mut conn, "stop_test_on_generate");
        });

        do_client_handshake(&mut *client_writer, &mut *client_reader);
        client_run_test(&mut *client_writer, &mut *client_reader, 1);

        // First test_case event
        let (tc_packet, _tc_value) = read_cbor_from_server(&mut *client_reader);
        let test_ch = tc_packet.channel_id;
        let data_ch_1 = cbor_get_u32(&_tc_value, "channel_id").unwrap();
        reply_to_test_case(&mut *client_writer, test_ch, tc_packet.message_id);

        // Server sends generate on data_channel_1 - client replies with generate command
        let generate_cmd = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("generate".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch_1, 1, &generate_cmd);

        // Server replies to generate
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);

        // Client sends mark_complete
        let mc_cmd = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("mark_complete".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch_1, 2, &mc_cmd);

        // Server replies to mark_complete
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);

        // Server closes data_channel_1 (close packet)
        let _close = read_packet(&mut *client_reader).unwrap();

        // Second test_case event
        let (tc_packet2, tc_value2) = read_cbor_from_server(&mut *client_reader);
        let data_ch_2 = cbor_get_u32(&tc_value2, "channel_id").unwrap();
        reply_to_test_case(&mut *client_writer, tc_packet2.channel_id, tc_packet2.message_id);

        // Client sends generate on data_channel_2
        let generate_cmd2 = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("generate".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch_2, 1, &generate_cmd2);

        // Server replies with StopTest error
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);
        let reply_value: ciborium::Value = ciborium::from_reader(&reply.payload[..]).unwrap();
        assert_eq!(cbor_get_str(&reply_value, "error"), Some("StopTest"));

        // Server closes data_channel_2
        let _close2 = read_packet(&mut *client_reader).unwrap();

        // Server sends test_done
        let (td_packet, td_value) = read_cbor_from_server(&mut *client_reader);
        assert_eq!(cbor_get_str(&td_value, "event"), Some("test_done"));
        reply_to_test_case(&mut *client_writer, td_packet.channel_id, td_packet.message_id);

        drop(client_writer);
        drop(client_reader);
        handle.join().unwrap();
    }

    #[test]
    fn test_mode_stop_test_on_mark_complete() {
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

        let handle = std::thread::spawn(move || {
            let mut conn = Connection::new(server_reader, server_writer, Some("TestServer".to_string()));
            run_test_server(&mut conn, "stop_test_on_mark_complete");
        });

        do_client_handshake(&mut *client_writer, &mut *client_reader);
        client_run_test(&mut *client_writer, &mut *client_reader, 1);

        // test_case event
        let (tc_packet, tc_value) = read_cbor_from_server(&mut *client_reader);
        let test_ch = tc_packet.channel_id;
        let data_ch = cbor_get_u32(&tc_value, "channel_id").unwrap();
        reply_to_test_case(&mut *client_writer, test_ch, tc_packet.message_id);

        // Client sends generate
        let gen_cmd = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("generate".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch, 1, &gen_cmd);

        // Server replies to generate
        let _reply = read_packet(&mut *client_reader).unwrap();

        // Client sends mark_complete
        let mc = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("mark_complete".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch, 2, &mc);

        // Server replies with StopTest error
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);
        let reply_value: ciborium::Value = ciborium::from_reader(&reply.payload[..]).unwrap();
        assert_eq!(cbor_get_str(&reply_value, "error"), Some("StopTest"));

        // Server closes data channel
        let _close = read_packet(&mut *client_reader).unwrap();

        // Server sends test_done
        let (td_packet, td_value) = read_cbor_from_server(&mut *client_reader);
        assert_eq!(cbor_get_str(&td_value, "event"), Some("test_done"));
        reply_to_test_case(&mut *client_writer, td_packet.channel_id, td_packet.message_id);

        drop(client_writer);
        drop(client_reader);
        handle.join().unwrap();
    }

    #[test]
    fn test_mode_stop_test_on_collection_more() {
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

        let handle = std::thread::spawn(move || {
            let mut conn = Connection::new(server_reader, server_writer, Some("TestServer".to_string()));
            run_test_server(&mut conn, "stop_test_on_collection_more");
        });

        do_client_handshake(&mut *client_writer, &mut *client_reader);
        client_run_test(&mut *client_writer, &mut *client_reader, 1);

        // test_case event
        let (tc_packet, tc_value) = read_cbor_from_server(&mut *client_reader);
        let test_ch = tc_packet.channel_id;
        let data_ch = cbor_get_u32(&tc_value, "channel_id").unwrap();
        reply_to_test_case(&mut *client_writer, test_ch, tc_packet.message_id);

        // Client sends new_collection first (to test the non-stop branch)
        let new_coll = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("new_collection".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch, 1, &new_coll);

        // Server replies with collection name
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);

        // Client sends generate (also a non-stop command)
        let gen_cmd = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("generate".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch, 2, &gen_cmd);

        // Server replies with null
        let _reply = read_packet(&mut *client_reader).unwrap();

        // Client sends collection_more - this should trigger stop
        let more = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("collection_more".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch, 3, &more);

        // Server replies with StopTest error
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);
        let reply_value: ciborium::Value = ciborium::from_reader(&reply.payload[..]).unwrap();
        assert_eq!(cbor_get_str(&reply_value, "error"), Some("StopTest"));

        // Server closes data channel
        let _close = read_packet(&mut *client_reader).unwrap();

        // Server sends test_done
        let (td_packet, td_value) = read_cbor_from_server(&mut *client_reader);
        assert_eq!(cbor_get_str(&td_value, "event"), Some("test_done"));
        reply_to_test_case(&mut *client_writer, td_packet.channel_id, td_packet.message_id);

        drop(client_writer);
        drop(client_reader);
        handle.join().unwrap();
    }

    #[test]
    fn test_mode_stop_test_on_new_collection() {
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

        let handle = std::thread::spawn(move || {
            let mut conn = Connection::new(server_reader, server_writer, Some("TestServer".to_string()));
            run_test_server(&mut conn, "stop_test_on_new_collection");
        });

        do_client_handshake(&mut *client_writer, &mut *client_reader);
        client_run_test(&mut *client_writer, &mut *client_reader, 1);

        // test_case event
        let (tc_packet, tc_value) = read_cbor_from_server(&mut *client_reader);
        let test_ch = tc_packet.channel_id;
        let data_ch = cbor_get_u32(&tc_value, "channel_id").unwrap();
        reply_to_test_case(&mut *client_writer, test_ch, tc_packet.message_id);

        // Client sends new_collection (this is the stop trigger)
        let new_coll = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("new_collection".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch, 1, &new_coll);

        // Server replies with StopTest error
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);
        let reply_value: ciborium::Value = ciborium::from_reader(&reply.payload[..]).unwrap();
        assert_eq!(cbor_get_str(&reply_value, "error"), Some("StopTest"));

        // Server closes data channel
        let _close = read_packet(&mut *client_reader).unwrap();

        // Server sends test_done
        let (td_packet, td_value) = read_cbor_from_server(&mut *client_reader);
        assert_eq!(cbor_get_str(&td_value, "event"), Some("test_done"));
        reply_to_test_case(&mut *client_writer, td_packet.channel_id, td_packet.message_id);

        drop(client_writer);
        drop(client_reader);
        handle.join().unwrap();
    }

    #[test]
    fn test_mode_error_response() {
        let (server_reader, server_writer, mut client_reader, mut client_writer) = socket_pair();

        let handle = std::thread::spawn(move || {
            let mut conn = Connection::new(server_reader, server_writer, Some("TestServer".to_string()));
            run_test_server(&mut conn, "error_response");
        });

        do_client_handshake(&mut *client_writer, &mut *client_reader);
        client_run_test(&mut *client_writer, &mut *client_reader, 1);

        // test_case event
        let (tc_packet, tc_value) = read_cbor_from_server(&mut *client_reader);
        let test_ch = tc_packet.channel_id;
        let data_ch = cbor_get_u32(&tc_value, "channel_id").unwrap();
        reply_to_test_case(&mut *client_writer, test_ch, tc_packet.message_id);

        // Client sends generate
        let gen_cmd = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("generate".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch, 1, &gen_cmd);

        // Server replies with error
        let reply = read_packet(&mut *client_reader).unwrap();
        assert!(reply.is_reply);
        let reply_value: ciborium::Value = ciborium::from_reader(&reply.payload[..]).unwrap();
        assert_eq!(cbor_get_str(&reply_value, "error"), Some("Simulated error for testing"));

        // Client sends mark_complete after receiving error
        let mc = ciborium::Value::Map(vec![
            (ciborium::Value::Text("command".to_string()), ciborium::Value::Text("mark_complete".to_string())),
        ]);
        send_cbor_request(&mut *client_writer, data_ch, 2, &mc);

        // Server replies to mark_complete
        let _reply = read_packet(&mut *client_reader).unwrap();

        // Server closes data channel
        let _close = read_packet(&mut *client_reader).unwrap();

        // Server sends test_done
        let (td_packet, td_value) = read_cbor_from_server(&mut *client_reader);
        assert_eq!(cbor_get_str(&td_value, "event"), Some("test_done"));
        reply_to_test_case(&mut *client_writer, td_packet.channel_id, td_packet.message_id);

        drop(client_writer);
        drop(client_reader);
        handle.join().unwrap();
    }

    #[test]
    #[should_panic(expected = "Unknown test mode")]
    fn test_unknown_mode_panics() {
        let (server_reader, server_writer, _client_reader, _client_writer) = socket_pair();
        let mut conn = Connection::new(server_reader, server_writer, Some("TestServer".to_string()));

        // Handshake will fail, but unknown mode should panic first
        // We need to do handshake so run_test_server can get the control channel
        // Actually, run_test_server calls receive_handshake which will block...
        // Let's test via a thread that sends a handshake
        drop(_client_reader);
        drop(_client_writer);

        // This will fail on handshake, but let's just test the mode dispatch directly
        // We need a different approach: test the mode match directly
        // Since run_test_server blocks on handshake, we can't easily test this.
        // Instead, we'll construct a minimal handshake scenario.
        let (server_reader2, server_writer2, mut cr, mut cw) = socket_pair();
        let mut conn2 = Connection::new(server_reader2, server_writer2, Some("Test".to_string()));

        // Client does handshake
        write_packet(
            &mut *cw,
            &Packet {
                channel_id: 0,
                message_id: 1,
                is_reply: false,
                payload: HANDSHAKE_STRING.to_vec(),
            },
        ).unwrap();

        let _reply = read_packet(&mut *cr).unwrap();

        // Now run with unknown mode - should panic
        run_test_server(&mut conn2, "nonexistent_mode");
    }
}
