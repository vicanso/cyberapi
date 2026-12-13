//! Zero-DOM streaming JSON validation and 4-space pretty formatting (PERF-3).

use crate::format::JSON_INDENT;
use serde::Serialize;
use serde::de::{self, DeserializeSeed, Deserializer as _, IgnoredAny, MapAccess, SeqAccess, Visitor};
use serde_json::ser::{Formatter, PrettyFormatter};
use std::fmt;

/// Returns `true` when `trimmed` is a single complete valid JSON value without
/// allocating a `serde_json::Value` DOM tree.
pub(crate) fn is_valid_json_str(trimmed: &str) -> bool {
    serde_json::from_str::<IgnoredAny>(trimmed).is_ok()
}

struct PrettyOut {
    buf: Vec<u8>,
    max_bytes: usize,
    max_lines: usize,
    lines: usize,
    capped: bool,
}

impl PrettyOut {
    fn unlimited(buf: Vec<u8>) -> Self {
        Self {
            buf,
            max_bytes: usize::MAX,
            max_lines: usize::MAX,
            lines: 0,
            capped: false,
        }
    }
}

impl std::io::Write for PrettyOut {
    fn write(&mut self, slice: &[u8]) -> std::io::Result<usize> {
        if !self.capped {
            self.buf.extend_from_slice(slice);
            if self.max_lines != usize::MAX {
                self.lines = self.lines.saturating_add(slice.iter().filter(|&&b| b == b'\n').count());
            }
            if self.buf.len() > self.max_bytes || self.lines >= self.max_lines {
                self.capped = true;
            }
        }
        Ok(slice.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// Formats a single complete JSON document from `bytes` with [`JSON_INDENT`]
/// indentation, returning `None` if `bytes` is not valid JSON or has trailing
/// non-whitespace bytes (such as NDJSON).
pub(crate) fn format_bytes(bytes: &[u8]) -> Option<String> {
    format_bytes_capped(bytes, usize::MAX, usize::MAX)
}

/// Like [`format_bytes`], stopping output emission once `max_bytes` bytes or
/// `max_lines` newlines have been formatted while still validating the entire
/// JSON document through EOF.
pub(crate) fn format_bytes_capped(bytes: &[u8], max_bytes: usize, max_lines: usize) -> Option<String> {
    let cap = (bytes.len().saturating_mul(7) / 2)
        .saturating_add(64)
        .min(max_bytes.saturating_add(4096));
    let mut out = PrettyOut {
        buf: Vec::with_capacity(cap),
        max_bytes,
        max_lines,
        lines: 0,
        capped: false,
    };
    let mut de = serde_json::Deserializer::from_slice(bytes);
    let indent = [b' '; JSON_INDENT];
    let mut fmt = PrettyFormatter::with_indent(&indent);
    if de
        .deserialize_any(PrettySeed {
            out: &mut out,
            fmt: &mut fmt,
        })
        .is_err()
        || de.end().is_err()
    {
        return None;
    }
    if out.capped {
        out.buf.extend_from_slice(b"\n...");
    }
    String::from_utf8(out.buf).ok()
}

/// Appends a single complete formatted JSON value from `text` into `out`,
/// returning `false` without preserving partial output on invalid JSON or
/// trailing tokens.
pub(crate) fn format_str_into(text: &str, out: &mut Vec<u8>) -> bool {
    let start = out.len();
    let mut wrapped = PrettyOut::unlimited(std::mem::take(out));
    let mut de = serde_json::Deserializer::from_str(text);
    let indent = [b' '; JSON_INDENT];
    let mut fmt = PrettyFormatter::with_indent(&indent);
    let ok = de
        .deserialize_any(PrettySeed {
            out: &mut wrapped,
            fmt: &mut fmt,
        })
        .is_ok()
        && de.end().is_ok();
    *out = wrapped.buf;
    if !ok {
        out.truncate(start);
    }
    ok
}

struct PrettySeed<'a, 'f> {
    out: &'a mut PrettyOut,
    fmt: &'a mut PrettyFormatter<'f>,
}

fn ser_err<E: de::Error>(err: impl fmt::Display) -> E {
    de::Error::custom(err)
}

fn write_scalar<E: de::Error, T: Serialize + ?Sized>(out: &mut PrettyOut, value: &T) -> Result<(), E> {
    if out.capped {
        return Ok(());
    }
    value.serialize(&mut serde_json::Serializer::new(out)).map_err(ser_err)
}

fn write_json_str<E: de::Error>(out: &mut PrettyOut, v: &str) -> Result<(), E> {
    if out.capped {
        return Ok(());
    }
    let (text, hit_cap) =
        if out.max_bytes != usize::MAX && out.buf.len().saturating_add(v.len()).saturating_add(2) > out.max_bytes {
            let mut end = out
                .max_bytes
                .saturating_sub(out.buf.len())
                .saturating_add(8)
                .min(v.len());
            while !v.is_char_boundary(end) {
                end -= 1;
            }
            (&v[..end], true)
        } else {
            (v, false)
        };
    if !text.bytes().any(|b| b < 0x20 || b == b'"' || b == b'\\') {
        out.buf.reserve(text.len() + 2);
        out.buf.push(b'"');
        out.buf.extend_from_slice(text.as_bytes());
        out.buf.push(b'"');
        if hit_cap || out.buf.len() > out.max_bytes {
            out.capped = true;
        }
        Ok(())
    } else {
        write_scalar(out, text)?;
        if hit_cap {
            out.capped = true;
        }
        Ok(())
    }
}

impl<'de> DeserializeSeed<'de> for PrettySeed<'_, '_> {
    type Value = ();

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }
}

impl<'de> Visitor<'de> for PrettySeed<'_, '_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("any valid JSON value")
    }

    fn visit_bool<E: de::Error>(self, v: bool) -> Result<(), E> {
        self.fmt.write_bool(self.out, v).map_err(ser_err)
    }

    fn visit_i64<E: de::Error>(self, v: i64) -> Result<(), E> {
        self.fmt.write_i64(self.out, v).map_err(ser_err)
    }

    fn visit_u64<E: de::Error>(self, v: u64) -> Result<(), E> {
        self.fmt.write_u64(self.out, v).map_err(ser_err)
    }

    fn visit_i128<E: de::Error>(self, v: i128) -> Result<(), E> {
        write_scalar(self.out, &v)
    }

    fn visit_u128<E: de::Error>(self, v: u128) -> Result<(), E> {
        write_scalar(self.out, &v)
    }

    fn visit_f64<E: de::Error>(self, v: f64) -> Result<(), E> {
        if v.is_finite() {
            self.fmt.write_f64(self.out, v).map_err(ser_err)
        } else {
            self.fmt.write_null(self.out).map_err(ser_err)
        }
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<(), E> {
        write_json_str(self.out, v)
    }

    fn visit_unit<E: de::Error>(self) -> Result<(), E> {
        self.fmt.write_null(self.out).map_err(ser_err)
    }

    fn visit_none<E: de::Error>(self) -> Result<(), E> {
        self.fmt.write_null(self.out).map_err(ser_err)
    }

    fn visit_some<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        deserializer.deserialize_any(self)
    }

    fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<(), A::Error> {
        self.fmt.begin_array(self.out).map_err(ser_err)?;
        let mut first = true;
        loop {
            if self.out.capped {
                while seq.next_element::<IgnoredAny>()?.is_some() {}
                return Ok(());
            }
            if first {
                let mut hit = false;
                let probe = FirstElemSeed {
                    out: self.out,
                    fmt: self.fmt,
                    hit: &mut hit,
                };
                if seq.next_element_seed(probe)?.is_none() {
                    break;
                }
                if hit {
                    self.fmt.end_array_value(self.out).map_err(ser_err)?;
                }
                first = false;
            } else {
                let Some(()) = ({
                    let seed = NextElemSeed {
                        out: self.out,
                        fmt: self.fmt,
                    };
                    seq.next_element_seed(seed)?
                }) else {
                    break;
                };
                self.fmt.end_array_value(self.out).map_err(ser_err)?;
            }
        }
        self.fmt.end_array(self.out).map_err(ser_err)
    }

    fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(), A::Error> {
        self.fmt.begin_object(self.out).map_err(ser_err)?;
        if self.out.capped {
            while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
            return Ok(());
        }
        let mut first = true;
        while let Some(()) = map.next_key_seed(KeySeed {
            out: self.out,
            fmt: self.fmt,
            first,
        })? {
            self.fmt.end_object_key(self.out).map_err(ser_err)?;
            self.fmt.begin_object_value(self.out).map_err(ser_err)?;
            map.next_value_seed(PrettySeed {
                out: self.out,
                fmt: self.fmt,
            })?;
            self.fmt.end_object_value(self.out).map_err(ser_err)?;
            first = false;
            if self.out.capped {
                while map.next_entry::<IgnoredAny, IgnoredAny>()?.is_some() {}
                return Ok(());
            }
        }
        self.fmt.end_object(self.out).map_err(ser_err)
    }
}

struct FirstElemSeed<'a, 'f> {
    out: &'a mut PrettyOut,
    fmt: &'a mut PrettyFormatter<'f>,
    hit: &'a mut bool,
}

impl<'de> DeserializeSeed<'de> for FirstElemSeed<'_, '_> {
    type Value = ();

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        *self.hit = true;
        self.fmt.begin_array_value(self.out, true).map_err(ser_err)?;
        deserializer.deserialize_any(PrettySeed {
            out: self.out,
            fmt: self.fmt,
        })
    }
}

struct NextElemSeed<'a, 'f> {
    out: &'a mut PrettyOut,
    fmt: &'a mut PrettyFormatter<'f>,
}

impl<'de> DeserializeSeed<'de> for NextElemSeed<'_, '_> {
    type Value = ();

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        self.fmt.begin_array_value(self.out, false).map_err(ser_err)?;
        deserializer.deserialize_any(PrettySeed {
            out: self.out,
            fmt: self.fmt,
        })
    }
}

struct KeySeed<'a, 'f> {
    out: &'a mut PrettyOut,
    fmt: &'a mut PrettyFormatter<'f>,
    first: bool,
}

impl<'de> DeserializeSeed<'de> for KeySeed<'_, '_> {
    type Value = ();

    fn deserialize<D: de::Deserializer<'de>>(self, deserializer: D) -> Result<(), D::Error> {
        self.fmt.begin_object_key(self.out, self.first).map_err(ser_err)?;
        deserializer.deserialize_str(KeyVisitor { out: self.out })
    }
}

struct KeyVisitor<'a> {
    out: &'a mut PrettyOut,
}

impl<'de> Visitor<'de> for KeyVisitor<'_> {
    type Value = ();

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a JSON object key string")
    }

    fn visit_str<E: de::Error>(self, v: &str) -> Result<(), E> {
        write_json_str(self.out, v)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::format;
    use pretty_assertions::assert_eq;

    #[test]
    fn streaming_formatter_matches_value_pretty_output() {
        let samples = [
            b"{}".as_slice(),
            b"[]",
            b"[[],[],{\"a\":{},\"b\":[]}]",
            br#"{"id":1,"neg":-42,"f":1.5,"ok":true,"nil":null,"msg":"a\n\"b\"\u4e2d","arr":[1,[],{}]}"#,
            b"null",
            b"\"hello\"",
        ];
        for raw in samples {
            let value: serde_json::Value = serde_json::from_slice(raw).expect("valid sample");
            assert_eq!(format_bytes(raw), Some(format::json(&value)));
        }
    }

    #[test]
    fn rejects_invalid_and_trailing_tokens() {
        assert_eq!(format_bytes(b""), None);
        assert_eq!(format_bytes(b"   "), None);
        assert_eq!(format_bytes(b"{\"a\":1}\n{\"b\":2}"), None);
        assert_eq!(format_bytes(b"{\"a\":1} trailing"), None);
        assert_eq!(format_bytes(b"{\"a\":"), None);
    }
}
