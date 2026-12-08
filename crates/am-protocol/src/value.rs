//! Values passed between scripts and across the network, in every script
//! language's terms: nil, booleans, integers, floats, strings, byte
//! strings, lists and maps.
//!
//! A hand-written codec instead of serde, so that nesting depth is checked
//! while decoding: input from a peer can never recurse deeper than
//! [`crate::limits::VALUE_DEPTH`].

use crate::{Error, Result, limits};

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Nil,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    Bytes(Vec<u8>),
    List(Vec<Value>),
    Map(Vec<(Value, Value)>),
}

const NIL: u8 = 0;
const FALSE: u8 = 1;
const TRUE: u8 = 2;
const INT: u8 = 3;
const FLOAT: u8 = 4;
const STR: u8 = 5;
const BYTES: u8 = 6;
const LIST: u8 = 7;
const MAP: u8 = 8;

fn put_uvar(out: &mut Vec<u8>, mut v: u64) {
    loop {
        let b = (v & 0x7f) as u8;
        v >>= 7;
        if v == 0 {
            out.push(b);
            return;
        }
        out.push(b | 0x80);
    }
}

impl Value {
    pub fn encode_into(&self, out: &mut Vec<u8>) {
        match self {
            Value::Nil => out.push(NIL),
            Value::Bool(false) => out.push(FALSE),
            Value::Bool(true) => out.push(TRUE),
            Value::Int(i) => {
                out.push(INT);
                put_uvar(out, ((i << 1) ^ (i >> 63)) as u64);
            }
            Value::Float(f) => {
                out.push(FLOAT);
                out.extend_from_slice(&f.to_le_bytes());
            }
            Value::Str(s) => {
                out.push(STR);
                put_uvar(out, s.len() as u64);
                out.extend_from_slice(s.as_bytes());
            }
            Value::Bytes(b) => {
                out.push(BYTES);
                put_uvar(out, b.len() as u64);
                out.extend_from_slice(b);
            }
            Value::List(l) => {
                out.push(LIST);
                put_uvar(out, l.len() as u64);
                l.iter().for_each(|v| v.encode_into(out));
            }
            Value::Map(m) => {
                out.push(MAP);
                put_uvar(out, m.len() as u64);
                for (k, v) in m {
                    k.encode_into(out);
                    v.encode_into(out);
                }
            }
        }
    }
}

pub fn encode_list(values: &[Value]) -> Vec<u8> {
    let mut out = Vec::new();
    put_uvar(&mut out, values.len() as u64);
    values.iter().for_each(|v| v.encode_into(&mut out));
    out
}

/// Decodes what [`encode_list`] wrote. Rejects input over
/// `EVENT_ARGS_MAX`, nesting past `VALUE_DEPTH`, and trailing bytes.
pub fn decode_list(bytes: &[u8]) -> Result<Vec<Value>> {
    if bytes.len() > limits::EVENT_ARGS_MAX {
        return Err(Error::TooLarge(bytes.len()));
    }
    let mut r = Reader { b: bytes, at: 0 };
    let n = r.len()?;
    let mut out = Vec::with_capacity(n.min(64));
    for _ in 0..n {
        out.push(r.value(0)?);
    }
    if r.at != bytes.len() {
        return Err(Error::Decode("trailing bytes".into()));
    }
    Ok(out)
}

struct Reader<'a> {
    b: &'a [u8],
    at: usize,
}

impl Reader<'_> {
    fn byte(&mut self) -> Result<u8> {
        let v = *self
            .b
            .get(self.at)
            .ok_or_else(|| Error::Decode("truncated".into()))?;
        self.at += 1;
        Ok(v)
    }
    fn uvar(&mut self) -> Result<u64> {
        let mut v = 0u64;
        for shift in (0..64).step_by(7) {
            let b = self.byte()?;
            v |= u64::from(b & 0x7f) << shift;
            if b & 0x80 == 0 {
                return Ok(v);
            }
        }
        Err(Error::Decode("varint too long".into()))
    }
    /// A count or length, which can never exceed the bytes left (every
    /// element takes at least one), so it cannot make us over-allocate.
    fn len(&mut self) -> Result<usize> {
        let n = self.uvar()?;
        if n > (self.b.len() - self.at) as u64 {
            return Err(Error::Decode("length past end".into()));
        }
        Ok(n as usize)
    }
    fn take(&mut self, n: usize) -> Result<&[u8]> {
        let s = self
            .b
            .get(self.at..self.at + n)
            .ok_or_else(|| Error::Decode("truncated".into()))?;
        self.at += n;
        Ok(s)
    }
    fn value(&mut self, depth: usize) -> Result<Value> {
        if depth >= limits::VALUE_DEPTH {
            return Err(Error::Invalid("value nesting too deep"));
        }
        Ok(match self.byte()? {
            NIL => Value::Nil,
            FALSE => Value::Bool(false),
            TRUE => Value::Bool(true),
            INT => {
                let z = self.uvar()?;
                Value::Int(((z >> 1) as i64) ^ -((z & 1) as i64))
            }
            FLOAT => Value::Float(f64::from_le_bytes(self.take(8)?.try_into().unwrap())),
            STR => {
                let n = self.len()?;
                let s = std::str::from_utf8(self.take(n)?)
                    .map_err(|_| Error::Decode("bad utf-8".into()))?;
                Value::Str(s.to_owned())
            }
            BYTES => {
                let n = self.len()?;
                Value::Bytes(self.take(n)?.to_vec())
            }
            LIST => {
                let n = self.len()?;
                let mut l = Vec::with_capacity(n.min(64));
                for _ in 0..n {
                    l.push(self.value(depth + 1)?);
                }
                Value::List(l)
            }
            MAP => {
                let n = self.len()?;
                let mut m = Vec::with_capacity(n.min(64));
                for _ in 0..n {
                    let k = self.value(depth + 1)?;
                    let v = self.value(depth + 1)?;
                    m.push((k, v));
                }
                Value::Map(m)
            }
            t => return Err(Error::Decode(format!("unknown tag {t}"))),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip() {
        let v = vec![
            Value::Nil,
            Value::Bool(true),
            Value::Int(-123456789),
            Value::Int(i64::MIN),
            Value::Float(1.5),
            Value::Str("héllo".into()),
            Value::Bytes(vec![0, 1, 2]),
            Value::List(vec![Value::Int(1), Value::List(vec![])]),
            Value::Map(vec![(Value::Str("k".into()), Value::Bool(false))]),
        ];
        assert_eq!(decode_list(&encode_list(&v)).unwrap(), v);
    }

    #[test]
    fn deep_nesting_is_refused_without_recursing_far() {
        // 5k nested lists (10 KB, under the size cap): deep enough to overflow
        // a naive recursive decoder on a small thread stack.
        let mut bytes = vec![1u8];
        for _ in 0..5_000 {
            bytes.extend_from_slice(&[LIST, 1]);
        }
        bytes.push(NIL);
        assert_eq!(
            decode_list(&bytes),
            Err(Error::Invalid("value nesting too deep"))
        );
    }

    #[test]
    fn lying_lengths_and_trailing_bytes_are_refused() {
        assert!(decode_list(&[1, STR, 100, b'a']).is_err());
        assert!(decode_list(&[0xff, 0xff, 0xff, 0xff, 0x0f]).is_err());
        assert!(decode_list(&[0, 0]).is_err());
        assert!(decode_list(&[1, 99]).is_err());
    }
}
