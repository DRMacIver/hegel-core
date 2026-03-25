//! The main Hegel server logic.
//!
//! Handles the run_test command, generating values from schemas
//! and communicating with the client over the protocol.

use std::collections::HashMap;
use std::time::Duration;

use crate::engine::data::Status;
use crate::engine::providers::HypothesisProvider;
use crate::engine::schema::{generate_from_schema, SchemaError};
use crate::engine::utils::calc_p_continue;
use crate::protocol::channel::{Channel, ChannelError};
use crate::protocol::connection::{Connection, ConnectionHandle};

/// Run the full server on a connection.
pub fn run_server_on_connection(connection: &mut Connection) {
    let control = connection
        .receive_handshake()
        .expect("Handshake failed");

    let mut pending_threads = Vec::new();

    loop {
        let packet = match control.read_request(None) {
            Ok(p) => p,
            Err(ChannelError::ConnectionClosed) | Err(ChannelError::Io(_)) => break,
            Err(_) => break,
        };

        let message: ciborium::Value = match ciborium::from_reader(&packet.payload[..]) {
            Ok(v) => v,
            Err(_) => break,
        };

        let command = cbor_get_str(&message, "command").unwrap_or("");
        if command == "run_test" {
            let channel_id = cbor_get_u32(&message, "channel_id").expect("missing channel_id");
            let test_cases = cbor_get_usize(&message, "test_cases").unwrap_or(100);
            let seed = cbor_get_u64(&message, "seed");

            let test_channel = connection.register_client_channel(
                channel_id,
                Some("Test channel".to_string()),
            );

            control
                .write_reply(packet.message_id, &ciborium::Value::Bool(true))
                .expect("Failed to reply to run_test");

            let conn = connection.clone_for_thread();
            let seed = seed.unwrap_or(rand::random());

            let handle = std::thread::spawn(move || {
                run_single_test(&conn, test_channel, test_cases, seed);
            });
            pending_threads.push(handle);
        } else {
            break;
        }
    }

    for handle in pending_threads {
        let _ = handle.join();
    }

    connection.close();
}

/// Run a single test: generate test cases, send test_done, do final replay.
fn run_single_test(
    conn: &ConnectionHandle,
    test_channel: Channel,
    test_cases: usize,
    seed: u64,
) {
    let (result, interesting_replays) = run_test(conn, &test_channel, test_cases, seed);

    // Send test_done
    if let Ok(mut pending) = test_channel.send_request(&cbor_map(vec![
        ("event", ciborium::Value::Text("test_done".to_string())),
        ("results", result_to_cbor(&result)),
    ])) {
        let _ = pending.get();
    }

    // Final replay of interesting examples
    for replay_values in &interesting_replays {
        let replay_ch = conn.new_channel(Some("Replay".to_string()));
        let rc_id = replay_ch.channel_id();

        if let Ok(mut pending) = test_channel.send_request(&cbor_map(vec![
            ("event", ciborium::Value::Text("test_case".to_string())),
            ("channel_id", ciborium::Value::Integer((rc_id as i64).into())),
            ("is_final", ciborium::Value::Bool(true)),
        ])) {
            let _ = pending.get();
        }

        let mut replay_idx = 0usize;
        let mut replay_done = false;
        while !replay_done {
            let pkt = match replay_ch.read_request(Some(Duration::from_secs(30))) {
                Ok(p) => p,
                Err(_) => break,
            };
            let msg: ciborium::Value = match ciborium::from_reader(&pkt.payload[..]) {
                Ok(v) => v,
                Err(_) => break,
            };
            let cmd = cbor_get_str(&msg, "command").unwrap_or("");
            match cmd {
                "generate" => {
                    let val = if replay_idx < replay_values.len() {
                        &replay_values[replay_idx]
                    } else {
                        &ciborium::Value::Null
                    };
                    replay_idx += 1;
                    let _ = replay_ch.write_reply(pkt.message_id, val);
                }
                "start_span" | "stop_span" | "target" => {
                    let _ = replay_ch.write_reply(pkt.message_id, &ciborium::Value::Null);
                }
                "mark_complete" => {
                    replay_done = true;
                    let _ = replay_ch.write_reply(pkt.message_id, &ciborium::Value::Null);
                }
                _ => {
                    let _ = replay_ch.write_reply(pkt.message_id, &ciborium::Value::Null);
                }
            }
        }
    }
}

struct TestResult {
    passed: bool,
    test_cases: usize,
    valid_test_cases: usize,
    invalid_test_cases: usize,
    interesting_test_cases: usize,
    seed: u64,
}

fn result_to_cbor(r: &TestResult) -> ciborium::Value {
    ciborium::Value::Map(vec![
        (s("passed"), ciborium::Value::Bool(r.passed)),
        (s("test_cases"), int(r.test_cases)),
        (s("valid_test_cases"), int(r.valid_test_cases)),
        (s("invalid_test_cases"), int(r.invalid_test_cases)),
        (s("interesting_test_cases"), int(r.interesting_test_cases)),
        (s("seed"), ciborium::Value::Text(r.seed.to_string())),
    ])
}

fn run_test(
    conn: &ConnectionHandle,
    channel: &Channel,
    test_cases: usize,
    seed: u64,
) -> (TestResult, Vec<Vec<ciborium::Value>>) {
    let mut provider = HypothesisProvider::new(seed);
    let mut valid = 0usize;
    let mut invalid = 0usize;
    let mut interesting = 0usize;
    let mut total = 0usize;
    let mut interesting_replays: Vec<Vec<ciborium::Value>> = Vec::new();

    for _ in 0..test_cases {
        let tc_channel = conn.new_channel(Some("Test Case".to_string()));
        let tc_id = tc_channel.channel_id();

        let event = cbor_map(vec![
            ("event", ciborium::Value::Text("test_case".to_string())),
            ("channel_id", ciborium::Value::Integer((tc_id as i64).into())),
            ("is_final", ciborium::Value::Bool(false)),
        ]);
        match channel.send_request(&event) {
            Ok(mut pending) => {
                if pending.get().is_err() {
                    break;
                }
            }
            Err(_) => break,
        }

        let mut done = false;
        let mut status = Status::Valid;
        let mut collections: HashMap<String, CollectionState> = HashMap::new();
        let mut collection_counter: HashMap<String, usize> = HashMap::new();
        let mut tc_generated_values: Vec<ciborium::Value> = Vec::new();

        while !done {
            let packet = match tc_channel.read_request(Some(Duration::from_secs(30))) {
                Ok(p) => p,
                Err(_) => {
                    done = true;
                    continue;
                }
            };

            let message: ciborium::Value = match ciborium::from_reader(&packet.payload[..]) {
                Ok(v) => v,
                Err(_) => {
                    done = true;
                    continue;
                }
            };

            let command = cbor_get_str(&message, "command").unwrap_or("");
            let reply_value = match command {
                "generate" => {
                    let schema = cbor_get(&message, "schema");
                    match schema {
                        Some(s) => match generate_from_schema(s, &mut provider) {
                            Ok(v) => {
                                tc_generated_values.push(v.clone());
                                v
                            }
                            Err(SchemaError::UnsupportedType(t)) => {
                                tc_channel
                                    .write_reply_error(
                                        packet.message_id,
                                        &format!("Unsupported schema type: {t}"),
                                        "ValueError",
                                    )
                                    .ok();
                                continue;
                            }
                            Err(e) => {
                                tc_channel
                                    .write_reply_error(
                                        packet.message_id,
                                        &e.to_string(),
                                        "ValueError",
                                    )
                                    .ok();
                                continue;
                            }
                        },
                        None => ciborium::Value::Null,
                    }
                }
                "start_span" => ciborium::Value::Null,
                "stop_span" => ciborium::Value::Null,
                "target" => ciborium::Value::Null,
                "mark_complete" => {
                    done = true;
                    let status_str = cbor_get_str(&message, "status").unwrap_or("VALID");
                    status = Status::from_str(status_str).unwrap_or(Status::Valid);
                    ciborium::Value::Null
                }
                "new_collection" => {
                    let base_name = cbor_get_str(&message, "name").unwrap_or("collection");
                    let count = collection_counter.entry(base_name.to_string()).or_insert(0);
                    let name = format!("{base_name}_{count}");
                    *count += 1;
                    let min_size = cbor_get_usize(&message, "min_size").unwrap_or(0);
                    let max_size = cbor_get_usize(&message, "max_size").unwrap_or(usize::MAX);
                    let average_size = ((min_size * 2).max(min_size + 5) as f64)
                        .min(0.5 * (min_size + max_size) as f64);
                    let p_continue = calc_p_continue(
                        average_size - min_size as f64,
                        (max_size - min_size) as f64,
                    );
                    collections.insert(name.clone(), CollectionState {
                        min_size, max_size, p_continue,
                        count: 0, rejections: 0, force_stop: false,
                    });
                    ciborium::Value::Text(name)
                }
                "collection_more" => {
                    let coll_name = cbor_get_str(&message, "collection").unwrap_or("");
                    if let Some(coll) = collections.get_mut(coll_name) {
                        let cont = if coll.min_size == coll.max_size {
                            coll.count < coll.min_size
                        } else if coll.force_stop || coll.count >= coll.max_size {
                            false
                        } else if coll.count < coll.min_size {
                            true
                        } else {
                            provider.draw_boolean(coll.p_continue)
                        };
                        if cont { coll.count += 1; }
                        ciborium::Value::Bool(cont)
                    } else {
                        ciborium::Value::Bool(false)
                    }
                }
                "collection_reject" => {
                    let coll_name = cbor_get_str(&message, "collection").unwrap_or("");
                    if let Some(coll) = collections.get_mut(coll_name) {
                        coll.count = coll.count.saturating_sub(1);
                        coll.rejections += 1;
                        if coll.rejections > 3usize.max(2 * coll.count) {
                            if coll.count < coll.min_size {
                                status = Status::Invalid;
                                done = true;
                            } else {
                                coll.force_stop = true;
                            }
                        }
                    }
                    ciborium::Value::Null
                }
                "new_pool" => ciborium::Value::Integer(0.into()),
                "pool_add" | "pool_consume" | "pool_generate" => {
                    ciborium::Value::Integer(1.into())
                }
                _ => {
                    tc_channel.write_reply_error(
                        packet.message_id,
                        &format!("Unknown command: {command}"),
                        "ValueError",
                    ).ok();
                    continue;
                }
            };

            let _ = tc_channel.write_reply(packet.message_id, &reply_value);
        }

        total += 1;
        match status {
            Status::Valid => valid += 1,
            Status::Invalid => invalid += 1,
            Status::Interesting => {
                interesting += 1;
                interesting_replays.push(tc_generated_values.clone());
                break;
            }
            Status::Overrun => {}
        }
    }

    (
        TestResult {
            passed: interesting == 0,
            test_cases: total,
            valid_test_cases: valid,
            invalid_test_cases: invalid,
            interesting_test_cases: interesting,
            seed,
        },
        interesting_replays,
    )
}

struct CollectionState {
    min_size: usize,
    max_size: usize,
    p_continue: f64,
    count: usize,
    rejections: usize,
    force_stop: bool,
}

// --- Helpers ---

fn s(key: &str) -> ciborium::Value {
    ciborium::Value::Text(key.to_string())
}

fn int(n: usize) -> ciborium::Value {
    ciborium::Value::Integer((n as i64).into())
}

fn cbor_map(entries: Vec<(&str, ciborium::Value)>) -> ciborium::Value {
    ciborium::Value::Map(
        entries.into_iter().map(|(k, v)| (s(k), v)).collect(),
    )
}

fn cbor_get<'a>(value: &'a ciborium::Value, key: &str) -> Option<&'a ciborium::Value> {
    if let ciborium::Value::Map(entries) = value {
        entries.iter().find(|(k, _)| k == &s(key)).map(|(_, v)| v)
    } else {
        None
    }
}

fn cbor_get_str<'a>(value: &'a ciborium::Value, key: &str) -> Option<&'a str> {
    cbor_get(value, key).and_then(|v| match v {
        ciborium::Value::Text(s) => Some(s.as_str()),
        _ => None,
    })
}

fn cbor_get_u32(value: &ciborium::Value, key: &str) -> Option<u32> {
    cbor_get(value, key).and_then(|v| match v {
        ciborium::Value::Integer(i) => u32::try_from(*i).ok(),
        _ => None,
    })
}

fn cbor_get_u64(value: &ciborium::Value, key: &str) -> Option<u64> {
    cbor_get(value, key).and_then(|v| match v {
        ciborium::Value::Integer(i) => {
            let n: i128 = (*i).into();
            u64::try_from(n).ok()
        }
        _ => None,
    })
}

fn cbor_get_usize(value: &ciborium::Value, key: &str) -> Option<usize> {
    cbor_get(value, key).and_then(|v| match v {
        ciborium::Value::Integer(i) => {
            let n: i128 = (*i).into();
            usize::try_from(n).ok()
        }
        _ => None,
    })
}
