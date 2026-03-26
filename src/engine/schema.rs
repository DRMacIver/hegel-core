//! JSON schema to value generation.
//!
//! Maps protocol schema descriptions (like {"type": "integer", "min_value": 0})
//! to generated values using the provider's draw methods.

use std::collections::HashMap;

use crate::engine::intervalsets::IntervalSet;
use crate::engine::providers::HypothesisProvider;

/// Generate a value from a CBOR schema using the given provider.
///
/// The schema is a CBOR map with a "type" field and type-specific parameters.
/// Returns a CBOR value suitable for sending back over the protocol.
pub fn generate_from_schema(
    schema: &ciborium::Value,
    provider: &mut HypothesisProvider,
) -> Result<ciborium::Value, SchemaError> {
    let map = as_map(schema).ok_or(SchemaError::InvalidSchema("expected map".into()))?;

    // Check for const
    if let Some(v) = map_get(map, "const") {
        return Ok(v.clone());
    }

    // Check for sampled_from
    if let Some(v) = map_get(map, "sampled_from") {
        let arr = as_array(v).ok_or(SchemaError::InvalidSchema("sampled_from must be array".into()))?;
        if arr.is_empty() {
            return Err(SchemaError::InvalidSchema("sampled_from is empty".into()));
        }
        let idx = provider.draw_integer(Some(0), Some(arr.len() as i128 - 1)) as usize;
        return Ok(arr[idx].clone());
    }

    // Check for one_of
    if let Some(v) = map_get(map, "one_of") {
        let arr = as_array(v).ok_or(SchemaError::InvalidSchema("one_of must be array".into()))?;
        if arr.is_empty() {
            return Err(SchemaError::InvalidSchema("one_of is empty".into()));
        }
        let idx = provider.draw_integer(Some(0), Some(arr.len() as i128 - 1)) as usize;
        return generate_from_schema(&arr[idx], provider);
    }

    let schema_type = map_get_str(map, "type")
        .ok_or(SchemaError::InvalidSchema("missing 'type' field".into()))?;

    match schema_type {
        "null" => Ok(ciborium::Value::Null),

        "boolean" => {
            let p = map_get_f64(map, "p").unwrap_or(0.5);
            Ok(ciborium::Value::Bool(provider.draw_boolean(p)))
        }

        "integer" => {
            let min = map_get_i128(map, "min_value");
            let max = map_get_i128(map, "max_value");
            let v = provider.draw_integer(min, max);
            Ok(ciborium::Value::Integer(
                ciborium::value::Integer::try_from(v as i64)
                    .unwrap_or_else(|_| ciborium::value::Integer::try_from(v as i128).unwrap()),
            ))
        }

        "float" => {
            let min = map_get_f64(map, "min_value").unwrap_or(f64::NEG_INFINITY);
            let max = map_get_f64(map, "max_value").unwrap_or(f64::INFINITY);
            let allow_nan = map_get_bool(map, "allow_nan").unwrap_or(true);
            let smallest = map_get_f64(map, "smallest_nonzero_magnitude").unwrap_or(0.0);
            let v = provider.draw_float(min, max, allow_nan, smallest);
            Ok(ciborium::Value::Float(v))
        }

        "string" => {
            let min_size = map_get_usize(map, "min_size").unwrap_or(0);
            let max_size = map_get_usize(map, "max_size").unwrap_or(10_000);
            // Default: all printable chars except null and surrogates
            let intervals = default_string_intervals();
            let v = provider.draw_string(&intervals, min_size, max_size);
            Ok(ciborium::Value::Text(v))
        }

        "binary" => {
            let min_size = map_get_usize(map, "min_size").unwrap_or(0);
            let max_size = map_get_usize(map, "max_size").unwrap_or(10_000);
            let v = provider.draw_bytes(min_size, max_size);
            Ok(ciborium::Value::Bytes(v))
        }

        "list" => {
            let min_size = map_get_usize(map, "min_size").unwrap_or(0);
            let max_size = map_get_usize(map, "max_size").unwrap_or(10_000);
            let elements_schema = map_get(map, "elements")
                .ok_or(SchemaError::InvalidSchema("list missing 'elements'".into()))?;

            let average_size = ((min_size * 2).max(min_size + 5) as f64)
                .min(0.5 * (min_size + max_size) as f64);
            let p_continue = crate::engine::utils::calc_p_continue(
                average_size - min_size as f64,
                (max_size - min_size) as f64,
            );

            let mut result = Vec::new();
            let mut count = 0;
            loop {
                let should_continue = if count < min_size {
                    true
                } else if count >= max_size {
                    false
                } else {
                    provider.draw_boolean(p_continue)
                };
                if !should_continue {
                    break;
                }
                result.push(generate_from_schema(elements_schema, provider)?);
                count += 1;
            }
            Ok(ciborium::Value::Array(result))
        }

        "tuple" => {
            let elements = map_get(map, "elements")
                .and_then(as_array)
                .ok_or(SchemaError::InvalidSchema("tuple missing 'elements' array".into()))?;
            let mut result = Vec::new();
            for elem_schema in elements {
                result.push(generate_from_schema(elem_schema, provider)?);
            }
            Ok(ciborium::Value::Array(result))
        }

        "dict" => {
            let keys_schema = map_get(map, "keys")
                .ok_or(SchemaError::InvalidSchema("dict missing 'keys'".into()))?;
            let values_schema = map_get(map, "values")
                .ok_or(SchemaError::InvalidSchema("dict missing 'values'".into()))?;
            let min_size = map_get_usize(map, "min_size").unwrap_or(0);
            let max_size = map_get_usize(map, "max_size").unwrap_or(10_000);

            let average_size = ((min_size * 2).max(min_size + 5) as f64)
                .min(0.5 * (min_size + max_size) as f64);
            let p_continue = crate::engine::utils::calc_p_continue(
                average_size - min_size as f64,
                (max_size - min_size) as f64,
            );

            let mut result = Vec::new();
            let mut count = 0;
            loop {
                let should_continue = if count < min_size {
                    true
                } else if count >= max_size {
                    false
                } else {
                    provider.draw_boolean(p_continue)
                };
                if !should_continue {
                    break;
                }
                let k = generate_from_schema(keys_schema, provider)?;
                let v = generate_from_schema(values_schema, provider)?;
                result.push(ciborium::Value::Array(vec![k, v]));
                count += 1;
            }
            // Return as list of [key, value] pairs (matching Python behavior)
            Ok(ciborium::Value::Array(result))
        }

        "email" | "url" | "domain" | "ipv4" | "ipv6" | "date" | "time" | "datetime" | "regex" => {
            // These complex types are harder to generate in pure Rust.
            // For now, generate placeholder values. They'll be properly
            // implemented when we have the full strategy framework.
            // TODO: implement these properly
            Err(SchemaError::UnsupportedType(schema_type.to_string()))
        }

        other => Err(SchemaError::UnsupportedType(other.to_string())),
    }
}

/// Default string intervals: all valid Unicode except null and surrogates.
fn default_string_intervals() -> IntervalSet {
    IntervalSet::new(vec![
        (1, 0xD7FF),     // Before surrogates
        (0xE000, 0x10FFFF), // After surrogates
    ])
}

/// Errors from schema generation.
#[derive(Debug)]
pub enum SchemaError {
    InvalidSchema(String),
    UnsupportedType(String),
}

impl std::fmt::Display for SchemaError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SchemaError::InvalidSchema(msg) => write!(f, "Invalid schema: {msg}"),
            SchemaError::UnsupportedType(t) => write!(f, "Unsupported schema type: {t}"),
        }
    }
}

impl std::error::Error for SchemaError {}

// --- CBOR helpers ---

fn as_map(v: &ciborium::Value) -> Option<&Vec<(ciborium::Value, ciborium::Value)>> {
    match v {
        ciborium::Value::Map(m) => Some(m),
        _ => None,
    }
}

fn as_array(v: &ciborium::Value) -> Option<&Vec<ciborium::Value>> {
    match v {
        ciborium::Value::Array(a) => Some(a),
        _ => None,
    }
}

fn map_get<'a>(
    map: &'a [(ciborium::Value, ciborium::Value)],
    key: &str,
) -> Option<&'a ciborium::Value> {
    map.iter()
        .find(|(k, _)| k == &ciborium::Value::Text(key.to_string()))
        .map(|(_, v)| v)
}

fn map_get_str<'a>(
    map: &'a [(ciborium::Value, ciborium::Value)],
    key: &str,
) -> Option<&'a str> {
    map_get(map, key).and_then(|v| match v {
        ciborium::Value::Text(s) => Some(s.as_str()),
        _ => None,
    })
}

fn map_get_f64(
    map: &[(ciborium::Value, ciborium::Value)],
    key: &str,
) -> Option<f64> {
    map_get(map, key).and_then(|v| match v {
        ciborium::Value::Float(f) => Some(*f),
        ciborium::Value::Integer(i) => {
            let n: i128 = (*i).into();
            Some(n as f64)
        }
        _ => None,
    })
}

fn map_get_i128(
    map: &[(ciborium::Value, ciborium::Value)],
    key: &str,
) -> Option<i128> {
    map_get(map, key).and_then(|v| match v {
        ciborium::Value::Integer(i) => Some((*i).into()),
        ciborium::Value::Null => None,
        _ => None,
    })
}

fn map_get_usize(
    map: &[(ciborium::Value, ciborium::Value)],
    key: &str,
) -> Option<usize> {
    map_get(map, key).and_then(|v| match v {
        ciborium::Value::Integer(i) => {
            let n: i128 = (*i).into();
            Some(n as usize)
        }
        ciborium::Value::Null => None,
        _ => None,
    })
}

fn map_get_bool(
    map: &[(ciborium::Value, ciborium::Value)],
    key: &str,
) -> Option<bool> {
    map_get(map, key).and_then(|v| match v {
        ciborium::Value::Bool(b) => Some(*b),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn schema(entries: Vec<(&str, ciborium::Value)>) -> ciborium::Value {
        ciborium::Value::Map(
            entries
                .into_iter()
                .map(|(k, v)| (ciborium::Value::Text(k.to_string()), v))
                .collect(),
        )
    }

    #[test]
    fn test_null() {
        let s = schema(vec![("type", ciborium::Value::Text("null".into()))]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        assert_eq!(result, ciborium::Value::Null);
    }

    #[test]
    fn test_boolean() {
        let s = schema(vec![("type", ciborium::Value::Text("boolean".into()))]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        assert!(matches!(result, ciborium::Value::Bool(_)));
    }

    #[test]
    fn test_integer_bounded() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("integer".into())),
            ("min_value", ciborium::Value::Integer(0.into())),
            ("max_value", ciborium::Value::Integer(100.into())),
        ]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        if let ciborium::Value::Integer(i) = result {
            let v: i128 = i.into();
            assert!((0..=100).contains(&v));
        } else {
            panic!("expected integer");
        }
    }

    #[test]
    fn test_float() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("float".into())),
            ("min_value", ciborium::Value::Float(0.0)),
            ("max_value", ciborium::Value::Float(1.0)),
        ]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        if let ciborium::Value::Float(f) = result {
            assert!(f >= 0.0 && f <= 1.0, "got {f}");
        } else {
            panic!("expected float");
        }
    }

    #[test]
    fn test_string() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("string".into())),
            ("min_size", ciborium::Value::Integer(1.into())),
            ("max_size", ciborium::Value::Integer(10.into())),
        ]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        if let ciborium::Value::Text(t) = result {
            assert!(!t.is_empty());
            assert!(t.len() <= 10);
        } else {
            panic!("expected text");
        }
    }

    #[test]
    fn test_const() {
        let s = schema(vec![("const", ciborium::Value::Integer(42.into()))]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        assert_eq!(result, ciborium::Value::Integer(42.into()));
    }

    #[test]
    fn test_sampled_from() {
        let s = schema(vec![(
            "sampled_from",
            ciborium::Value::Array(vec![
                ciborium::Value::Integer(1.into()),
                ciborium::Value::Integer(2.into()),
                ciborium::Value::Integer(3.into()),
            ]),
        )]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        assert!(matches!(result, ciborium::Value::Integer(_)));
    }

    #[test]
    fn test_list() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("list".into())),
            (
                "elements",
                schema(vec![("type", ciborium::Value::Text("boolean".into()))]),
            ),
            ("min_size", ciborium::Value::Integer(2.into())),
            ("max_size", ciborium::Value::Integer(5.into())),
        ]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        if let ciborium::Value::Array(arr) = result {
            assert!(arr.len() >= 2 && arr.len() <= 5);
        } else {
            panic!("expected array");
        }
    }

    #[test]
    fn test_binary() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("binary".into())),
            ("min_size", ciborium::Value::Integer(5.into())),
            ("max_size", ciborium::Value::Integer(10.into())),
        ]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        if let ciborium::Value::Bytes(b) = result {
            assert!(b.len() >= 5 && b.len() <= 10);
        } else {
            panic!("expected bytes");
        }
    }

    // --- sampled_from empty ---

    #[test]
    fn test_sampled_from_empty_is_error() {
        let s = schema(vec![(
            "sampled_from",
            ciborium::Value::Array(vec![]),
        )]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::InvalidSchema(_)));
        assert!(err.to_string().contains("sampled_from is empty"));
    }

    // --- one_of ---

    #[test]
    fn test_one_of() {
        let s = schema(vec![(
            "one_of",
            ciborium::Value::Array(vec![
                schema(vec![("type", ciborium::Value::Text("null".into()))]),
                schema(vec![("type", ciborium::Value::Text("boolean".into()))]),
            ]),
        )]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        assert!(matches!(
            result,
            ciborium::Value::Null | ciborium::Value::Bool(_)
        ));
    }

    #[test]
    fn test_one_of_empty_is_error() {
        let s = schema(vec![(
            "one_of",
            ciborium::Value::Array(vec![]),
        )]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::InvalidSchema(_)));
        assert!(err.to_string().contains("one_of is empty"));
    }

    // --- list hitting max_size cap ---

    #[test]
    fn test_list_max_size_cap() {
        // min_size == max_size forces exactly max_size elements
        let s = schema(vec![
            ("type", ciborium::Value::Text("list".into())),
            (
                "elements",
                schema(vec![("type", ciborium::Value::Text("null".into()))]),
            ),
            ("min_size", ciborium::Value::Integer(3.into())),
            ("max_size", ciborium::Value::Integer(3.into())),
        ]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        if let ciborium::Value::Array(arr) = result {
            assert_eq!(arr.len(), 3);
        } else {
            panic!("expected array");
        }
    }

    // --- list missing elements ---

    #[test]
    fn test_list_missing_elements_is_error() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("list".into())),
        ]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::InvalidSchema(_)));
        assert!(err.to_string().contains("list missing 'elements'"));
    }

    // --- tuple ---

    #[test]
    fn test_tuple() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("tuple".into())),
            (
                "elements",
                ciborium::Value::Array(vec![
                    schema(vec![("type", ciborium::Value::Text("null".into()))]),
                    schema(vec![("type", ciborium::Value::Text("boolean".into()))]),
                ]),
            ),
        ]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        if let ciborium::Value::Array(arr) = result {
            assert_eq!(arr.len(), 2);
            assert_eq!(arr[0], ciborium::Value::Null);
        } else {
            panic!("expected array");
        }
    }

    #[test]
    fn test_tuple_missing_elements_is_error() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("tuple".into())),
        ]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::InvalidSchema(_)));
        assert!(err.to_string().contains("tuple missing 'elements' array"));
    }

    // --- dict ---

    #[test]
    fn test_dict() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("dict".into())),
            (
                "keys",
                schema(vec![("type", ciborium::Value::Text("null".into()))]),
            ),
            (
                "values",
                schema(vec![("type", ciborium::Value::Text("boolean".into()))]),
            ),
            ("min_size", ciborium::Value::Integer(1.into())),
            ("max_size", ciborium::Value::Integer(3.into())),
        ]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        if let ciborium::Value::Array(pairs) = result {
            assert!(!pairs.is_empty());
            for pair in &pairs {
                if let ciborium::Value::Array(kv) = pair {
                    assert_eq!(kv.len(), 2);
                    assert_eq!(kv[0], ciborium::Value::Null);
                } else {
                    panic!("expected key-value pair array");
                }
            }
        } else {
            panic!("expected array of pairs");
        }
    }

    #[test]
    fn test_dict_max_size_cap() {
        // min_size == max_size forces exactly max_size entries
        let s = schema(vec![
            ("type", ciborium::Value::Text("dict".into())),
            (
                "keys",
                schema(vec![("type", ciborium::Value::Text("null".into()))]),
            ),
            (
                "values",
                schema(vec![("type", ciborium::Value::Text("null".into()))]),
            ),
            ("min_size", ciborium::Value::Integer(2.into())),
            ("max_size", ciborium::Value::Integer(2.into())),
        ]);
        let mut p = HypothesisProvider::new(42);
        let result = generate_from_schema(&s, &mut p).unwrap();
        if let ciborium::Value::Array(pairs) = result {
            assert_eq!(pairs.len(), 2);
        } else {
            panic!("expected array");
        }
    }

    #[test]
    fn test_dict_missing_keys_is_error() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("dict".into())),
            (
                "values",
                schema(vec![("type", ciborium::Value::Text("null".into()))]),
            ),
        ]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::InvalidSchema(_)));
        assert!(err.to_string().contains("dict missing 'keys'"));
    }

    #[test]
    fn test_dict_missing_values_is_error() {
        let s = schema(vec![
            ("type", ciborium::Value::Text("dict".into())),
            (
                "keys",
                schema(vec![("type", ciborium::Value::Text("null".into()))]),
            ),
        ]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::InvalidSchema(_)));
        assert!(err.to_string().contains("dict missing 'values'"));
    }

    // --- unsupported named types ---

    #[test]
    fn test_email_unsupported() {
        let s = schema(vec![("type", ciborium::Value::Text("email".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(_)));
    }

    #[test]
    fn test_url_unsupported() {
        let s = schema(vec![("type", ciborium::Value::Text("url".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(_)));
    }

    #[test]
    fn test_domain_unsupported() {
        let s = schema(vec![("type", ciborium::Value::Text("domain".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(_)));
    }

    #[test]
    fn test_ipv4_unsupported() {
        let s = schema(vec![("type", ciborium::Value::Text("ipv4".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(_)));
    }

    #[test]
    fn test_ipv6_unsupported() {
        let s = schema(vec![("type", ciborium::Value::Text("ipv6".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(_)));
    }

    #[test]
    fn test_date_unsupported() {
        let s = schema(vec![("type", ciborium::Value::Text("date".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(_)));
    }

    #[test]
    fn test_time_unsupported() {
        let s = schema(vec![("type", ciborium::Value::Text("time".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(_)));
    }

    #[test]
    fn test_datetime_unsupported() {
        let s = schema(vec![("type", ciborium::Value::Text("datetime".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(_)));
    }

    #[test]
    fn test_regex_unsupported() {
        let s = schema(vec![("type", ciborium::Value::Text("regex".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(_)));
    }

    // --- unknown type ---

    #[test]
    fn test_unknown_type_is_error() {
        let s = schema(vec![("type", ciborium::Value::Text("frombulator".into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::UnsupportedType(ref t) if t == "frombulator"));
        assert!(err.to_string().contains("frombulator"));
    }

    // --- SchemaError Display ---

    #[test]
    fn test_schema_error_display_invalid_schema() {
        let e = SchemaError::InvalidSchema("bad stuff".into());
        assert_eq!(e.to_string(), "Invalid schema: bad stuff");
    }

    #[test]
    fn test_schema_error_display_unsupported_type() {
        let e = SchemaError::UnsupportedType("frobnitz".into());
        assert_eq!(e.to_string(), "Unsupported schema type: frobnitz");
    }

    // --- top-level not-a-map ---

    #[test]
    fn test_generate_from_non_map_is_error() {
        let not_a_map = ciborium::Value::Integer(42.into());
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&not_a_map, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::InvalidSchema(_)));
        assert!(err.to_string().contains("expected map"));
    }

    // --- missing 'type' field ---

    #[test]
    fn test_missing_type_field_is_error() {
        let s = schema(vec![("foo", ciborium::Value::Integer(1.into()))]);
        let mut p = HypothesisProvider::new(42);
        let err = generate_from_schema(&s, &mut p).unwrap_err();
        assert!(matches!(err, SchemaError::InvalidSchema(_)));
        assert!(err.to_string().contains("missing 'type' field"));
    }

    // --- helper function branches ---

    #[test]
    fn test_as_map_non_map_returns_none() {
        let v = ciborium::Value::Integer(1.into());
        assert!(as_map(&v).is_none());
    }

    #[test]
    fn test_as_array_non_array_returns_none() {
        let v = ciborium::Value::Integer(1.into());
        assert!(as_array(&v).is_none());
    }

    #[test]
    fn test_map_get_str_non_text_returns_none() {
        // key exists but value is not a Text
        let map = vec![(
            ciborium::Value::Text("k".into()),
            ciborium::Value::Integer(1.into()),
        )];
        assert!(map_get_str(&map, "k").is_none());
    }

    #[test]
    fn test_map_get_f64_from_integer() {
        let map = vec![(
            ciborium::Value::Text("k".into()),
            ciborium::Value::Integer(7.into()),
        )];
        assert_eq!(map_get_f64(&map, "k"), Some(7.0_f64));
    }

    #[test]
    fn test_map_get_f64_non_numeric_returns_none() {
        let map = vec![(
            ciborium::Value::Text("k".into()),
            ciborium::Value::Text("hello".into()),
        )];
        assert!(map_get_f64(&map, "k").is_none());
    }

    #[test]
    fn test_map_get_i128_null_returns_none() {
        let map = vec![(
            ciborium::Value::Text("k".into()),
            ciborium::Value::Null,
        )];
        assert!(map_get_i128(&map, "k").is_none());
    }

    #[test]
    fn test_map_get_i128_non_integer_returns_none() {
        let map = vec![(
            ciborium::Value::Text("k".into()),
            ciborium::Value::Text("x".into()),
        )];
        assert!(map_get_i128(&map, "k").is_none());
    }

    #[test]
    fn test_map_get_usize_null_returns_none() {
        let map = vec![(
            ciborium::Value::Text("k".into()),
            ciborium::Value::Null,
        )];
        assert!(map_get_usize(&map, "k").is_none());
    }

    #[test]
    fn test_map_get_usize_non_integer_returns_none() {
        let map = vec![(
            ciborium::Value::Text("k".into()),
            ciborium::Value::Text("x".into()),
        )];
        assert!(map_get_usize(&map, "k").is_none());
    }

    #[test]
    fn test_map_get_bool_non_bool_returns_none() {
        let map = vec![(
            ciborium::Value::Text("k".into()),
            ciborium::Value::Integer(1.into()),
        )];
        assert!(map_get_bool(&map, "k").is_none());
    }

    // Exercise line 289: map_get_bool with an actual Bool value.
    #[test]
    fn test_map_get_bool_returns_some() {
        let map = vec![(
            ciborium::Value::Text("flag".into()),
            ciborium::Value::Bool(true),
        )];
        assert_eq!(map_get_bool(&map, "flag"), Some(true));

        let map2 = vec![(
            ciborium::Value::Text("flag".into()),
            ciborium::Value::Bool(false),
        )];
        assert_eq!(map_get_bool(&map2, "flag"), Some(false));
    }
}
