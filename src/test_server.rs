//! Test server that simulates error conditions for library conformance testing.
//!
//! When HEGEL_PROTOCOL_TEST_MODE is set, the hegel binary runs this simplified server
//! instead of the full ConjectureRunner-based server. Each mode injects a specific
//! error condition to validate that clients handle errors correctly.

use std::time::Duration;

use crate::protocol::channel::{Channel, ChannelError, HandleRequestError};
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
