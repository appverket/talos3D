//! Deterministic canonical JSON encoding.
//!
//! The encoding follows RFC 8785 (JSON Canonicalization Scheme) so that a
//! second implementation can reproduce the bytes without reading Talos3D
//! source:
//!
//! * no insignificant whitespace;
//! * object members sorted by the UTF-16 code units of their keys;
//! * strings escape only `"`, `\`, and U+0000..U+001F (`\b \t \n \f \r`, else
//!   lowercase `\u00xx`); every other character is emitted as raw UTF-8;
//! * integers that fit `i64`/`u64` are emitted as exact decimal;
//! * every other number is an IEEE-754 double rendered with the ECMAScript
//!   `Number::toString` algorithm (shortest round-trip digits), so `1.0`, `1`,
//!   and `-0.0` all encode as `1`, `1`, and `0`.
//!
//! The encoder is pure Rust arithmetic and formatting with no platform, locale,
//! or hasher-seed dependence, so output is identical on native and `wasm32`.

use serde_json::{Number, Value};

/// Encode `value` as canonical JSON bytes.
#[must_use]
pub fn to_canonical_bytes(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    write_value(&mut out, value);
    out
}

fn write_value(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Null => out.extend_from_slice(b"null"),
        Value::Bool(true) => out.extend_from_slice(b"true"),
        Value::Bool(false) => out.extend_from_slice(b"false"),
        Value::Number(number) => out.extend_from_slice(format_number(number).as_bytes()),
        Value::String(text) => write_string(out, text),
        Value::Array(items) => {
            out.push(b'[');
            for (index, item) in items.iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write_value(out, item);
            }
            out.push(b']');
        }
        Value::Object(members) => {
            let mut entries: Vec<(&String, &Value)> = members.iter().collect();
            entries.sort_by(|(left, _), (right, _)| left.encode_utf16().cmp(right.encode_utf16()));
            out.push(b'{');
            for (index, (key, member)) in entries.into_iter().enumerate() {
                if index > 0 {
                    out.push(b',');
                }
                write_string(out, key);
                out.push(b':');
                write_value(out, member);
            }
            out.push(b'}');
        }
    }
}

fn write_string(out: &mut Vec<u8>, text: &str) {
    out.push(b'"');
    for ch in text.chars() {
        match ch {
            '"' => out.extend_from_slice(b"\\\""),
            '\\' => out.extend_from_slice(b"\\\\"),
            '\u{08}' => out.extend_from_slice(b"\\b"),
            '\t' => out.extend_from_slice(b"\\t"),
            '\n' => out.extend_from_slice(b"\\n"),
            '\u{0c}' => out.extend_from_slice(b"\\f"),
            '\r' => out.extend_from_slice(b"\\r"),
            '\u{00}'..='\u{1f}' => {
                out.extend_from_slice(format!("\\u{:04x}", ch as u32).as_bytes());
            }
            _ => {
                let mut buffer = [0_u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buffer).as_bytes());
            }
        }
    }
    out.push(b'"');
}

/// Render a JSON number per the canonical rules in the module docs.
#[must_use]
pub fn format_number(number: &Number) -> String {
    if let Some(value) = number.as_i64() {
        return value.to_string();
    }
    if let Some(value) = number.as_u64() {
        return value.to_string();
    }
    // `serde_json::Number` cannot hold NaN or infinity.
    number.as_f64().map_or_else(String::new, format_f64_es6)
}

/// ECMAScript `Number::toString(x)` for a finite double.
#[must_use]
pub fn format_f64_es6(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    let sign = if value < 0.0 { "-" } else { "" };
    // Rust's `{:e}` yields the shortest round-trip digits: `d[.ddd]e<exp>`.
    let scientific = format!("{:e}", value.abs());
    let (mantissa, exponent) = scientific
        .split_once('e')
        .unwrap_or((scientific.as_str(), "0"));
    let digits: String = mantissa.chars().filter(|c| *c != '.').collect();
    let exponent: i32 = exponent.parse().unwrap_or(0);
    let k = digits.len() as i32;
    let n = exponent + 1; // value = 0.DIGITS * 10^n

    let body = if k <= n && n <= 21 {
        format!("{digits}{}", "0".repeat((n - k) as usize))
    } else if 0 < n && n <= 21 {
        let (whole, fraction) = digits.split_at(n as usize);
        format!("{whole}.{fraction}")
    } else if -6 < n && n <= 0 {
        format!("0.{}{digits}", "0".repeat((-n) as usize))
    } else {
        let e = n - 1;
        let exp_sign = if e < 0 { '-' } else { '+' };
        let (first, rest) = digits.split_at(1);
        let fraction = if rest.is_empty() {
            String::new()
        } else {
            format!(".{rest}")
        };
        format!("{first}{fraction}e{exp_sign}{}", e.abs())
    };
    format!("{sign}{body}")
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn enc(value: &Value) -> String {
        String::from_utf8(to_canonical_bytes(value)).expect("canonical JSON is UTF-8")
    }

    #[test]
    fn es6_number_vectors() {
        // Vectors from RFC 8785 section 3.2.2.3 plus boundary cases.
        let cases: &[(f64, &str)] = &[
            (0.0, "0"),
            (-0.0, "0"),
            (1.0, "1"),
            (-1.5, "-1.5"),
            (0.1, "0.1"),
            (1e21, "1e+21"),
            (1e20, "100000000000000000000"),
            (123456789.0, "123456789"),
            (0.000001, "0.000001"),
            (0.0000001, "1e-7"),
            (1.5e-7, "1.5e-7"),
            #[allow(clippy::excessive_precision)]
            (333333333.33333329, "333333333.3333333"),
            (1.7976931348623157e308, "1.7976931348623157e+308"),
            (5e-324, "5e-324"),
            (4.5, "4.5"),
            (9007199254740993.0, "9007199254740992"),
            (2e-6, "0.000002"),
            (1.2345e25, "1.2345e+25"),
        ];
        for (value, expected) in cases {
            assert_eq!(format_f64_es6(*value), *expected, "value {value:e}");
        }
    }

    #[test]
    fn integers_are_exact_and_integral_floats_agree() {
        assert_eq!(
            enc(&json!(18446744073709551615_u64)),
            "18446744073709551615"
        );
        assert_eq!(
            enc(&json!(-9223372036854775808_i64)),
            "-9223372036854775808"
        );
        assert_eq!(enc(&json!(2.0)), enc(&json!(2)));
    }

    #[test]
    fn object_keys_sort_by_utf16_code_units_and_whitespace_is_absent() {
        // U+1F600 (surrogates D83D DE00) sorts before U+FF5E in UTF-16 order
        // but after it in UTF-8 byte order.
        let value =
            json!({"\u{ff5e}": 1, "\u{1f600}": 2, "b": 3, "a": [1, {"z": null, "y": true}]});
        assert_eq!(
            enc(&value),
            "{\"a\":[1,{\"y\":true,\"z\":null}],\"b\":3,\"\u{1f600}\":2,\"\u{ff5e}\":1}"
        );
    }

    #[test]
    fn strings_escape_only_required_characters() {
        let value = json!("a\"b\\c\n\t\u{08}\u{0c}\r\u{01}\u{1f}/é\u{7f}");
        assert_eq!(
            enc(&value),
            "\"a\\\"b\\\\c\\n\\t\\b\\f\\r\\u0001\\u001f/é\u{7f}\""
        );
    }

    #[test]
    fn map_construction_order_does_not_change_bytes() {
        let mut left = serde_json::Map::new();
        left.insert("x".into(), json!(1));
        left.insert("y".into(), json!(2));
        let mut right = serde_json::Map::new();
        right.insert("y".into(), json!(2));
        right.insert("x".into(), json!(1));
        assert_eq!(
            to_canonical_bytes(&Value::Object(left)),
            to_canonical_bytes(&Value::Object(right))
        );
    }
}
