//! Compact big-endian NBT reader and writer. It covers tags 0-12, enough for
//! `level.dat` and `servers.dat`, and keeps compound entry order.

use std::collections::BTreeMap;
use std::io::{Cursor, Read, Write};

use flate2::read::GzDecoder;
use flate2::write::GzEncoder;
use flate2::Compression;

#[derive(Debug, Clone, PartialEq)]
pub enum Value {
    Byte(i8),
    Short(i16),
    Int(i32),
    Long(i64),
    Float(f32),
    Double(f64),
    ByteArray(Vec<i8>),
    String(String),
    List { tag: u8, items: Vec<Value> },
    Compound(Vec<(String, Value)>),
    IntArray(Vec<i32>),
    LongArray(Vec<i64>),
}

impl Value {
    pub fn tag(&self) -> u8 {
        match self {
            Self::Byte(_) => 1,
            Self::Short(_) => 2,
            Self::Int(_) => 3,
            Self::Long(_) => 4,
            Self::Float(_) => 5,
            Self::Double(_) => 6,
            Self::ByteArray(_) => 7,
            Self::String(_) => 8,
            Self::List { .. } => 9,
            Self::Compound(_) => 10,
            Self::IntArray(_) => 11,
            Self::LongArray(_) => 12,
        }
    }

    pub fn compound(&self) -> Option<&[(String, Value)]> {
        match self {
            Self::Compound(entries) => Some(entries),
            _ => None,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Value> {
        self.compound()?.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    pub fn get_mut(&mut self, key: &str) -> Option<&mut Value> {
        match self {
            Self::Compound(entries) => entries.iter_mut().find(|(k, _)| k == key).map(|(_, v)| v),
            _ => None,
        }
    }

    pub fn set(&mut self, key: &str, value: Value) {
        if let Self::Compound(entries) = self {
            if let Some((_, old)) = entries.iter_mut().find(|(k, _)| k == key) {
                *old = value;
            } else {
                entries.push((key.into(), value));
            }
        }
    }

    pub fn as_i32(&self) -> Option<i32> {
        match self {
            Self::Int(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_i64(&self) -> Option<i64> {
        match self {
            Self::Long(v) => Some(*v),
            _ => None,
        }
    }

    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(v) => Some(v),
            _ => None,
        }
    }
}

struct Reader<'a> {
    cur: Cursor<&'a [u8]>,
}

impl<'a> Reader<'a> {
    fn take(&mut self, n: usize) -> Result<&'a [u8], String> {
        let pos = self.cur.position() as usize;
        let end = pos.checked_add(n).ok_or("the NBT data is truncated")?;
        let bytes = self.cur.get_ref().get(pos..end).ok_or("the NBT data is truncated")?;
        self.cur.set_position(end as u64);
        Ok(bytes)
    }
    fn u8(&mut self) -> Result<u8, String> {
        Ok(self.take(1)?[0])
    }
    fn i8(&mut self) -> Result<i8, String> {
        Ok(self.u8()? as i8)
    }
    fn u16(&mut self) -> Result<u16, String> {
        let mut b = [0; 2];
        b.copy_from_slice(self.take(2)?);
        Ok(u16::from_be_bytes(b))
    }
    fn i16(&mut self) -> Result<i16, String> {
        Ok(self.u16()? as i16)
    }
    fn i32(&mut self) -> Result<i32, String> {
        let mut b = [0; 4];
        b.copy_from_slice(self.take(4)?);
        Ok(i32::from_be_bytes(b))
    }
    fn i64(&mut self) -> Result<i64, String> {
        let mut b = [0; 8];
        b.copy_from_slice(self.take(8)?);
        Ok(i64::from_be_bytes(b))
    }
    fn f32(&mut self) -> Result<f32, String> {
        Ok(f32::from_bits(self.i32()? as u32))
    }
    fn f64(&mut self) -> Result<f64, String> {
        Ok(f64::from_bits(self.i64()? as u64))
    }
    fn string(&mut self) -> Result<String, String> {
        let len = self.u16()? as usize;
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| "the NBT string is not UTF-8".into())
    }
    fn len(&mut self) -> Result<usize, String> {
        let n = self.i32()?;
        if !(0..=64_000_000).contains(&n) {
            return Err("the NBT collection length is not valid".into());
        }
        Ok(n as usize)
    }
    fn value(&mut self, tag: u8) -> Result<Value, String> {
        Ok(match tag {
            1 => Value::Byte(self.i8()?),
            2 => Value::Short(self.i16()?),
            3 => Value::Int(self.i32()?),
            4 => Value::Long(self.i64()?),
            5 => Value::Float(self.f32()?),
            6 => Value::Double(self.f64()?),
            7 => {
                let len = self.len()?;
                Value::ByteArray(self.take(len)?.iter().map(|b| *b as i8).collect())
            }
            8 => Value::String(self.string()?),
            9 => {
                let child = self.u8()?;
                let len = self.len()?;
                let mut items = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    items.push(self.value(child)?);
                }
                Value::List { tag: child, items }
            }
            10 => {
                let mut entries = Vec::new();
                loop {
                    let child = self.u8()?;
                    if child == 0 {
                        break;
                    }
                    let name = self.string()?;
                    let value = self.value(child)?;
                    entries.push((name, value));
                }
                Value::Compound(entries)
            }
            11 => {
                let len = self.len()?;
                let mut out = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    out.push(self.i32()?);
                }
                Value::IntArray(out)
            }
            12 => {
                let len = self.len()?;
                let mut out = Vec::with_capacity(len.min(4096));
                for _ in 0..len {
                    out.push(self.i64()?);
                }
                Value::LongArray(out)
            }
            _ => return Err(format!("unknown NBT tag {tag}")),
        })
    }
}

/// Reads one unnamed root compound, the shape of `level.dat` and `servers.dat`.
pub fn read(bytes: &[u8]) -> Result<Value, String> {
    let mut r = Reader { cur: Cursor::new(bytes) };
    let tag = r.u8()?;
    if tag != 10 {
        return Err("the NBT root is not a compound".into());
    }
    let _name = r.string()?;
    r.value(10)
}

fn write_string(out: &mut Vec<u8>, value: &str) {
    out.extend_from_slice(&(value.len() as u16).to_be_bytes());
    out.extend_from_slice(value.as_bytes());
}

fn write_value(out: &mut Vec<u8>, value: &Value) {
    match value {
        Value::Byte(v) => out.push(*v as u8),
        Value::Short(v) => out.extend_from_slice(&v.to_be_bytes()),
        Value::Int(v) => out.extend_from_slice(&v.to_be_bytes()),
        Value::Long(v) => out.extend_from_slice(&v.to_be_bytes()),
        Value::Float(v) => out.extend_from_slice(&v.to_bits().to_be_bytes()),
        Value::Double(v) => out.extend_from_slice(&v.to_bits().to_be_bytes()),
        Value::ByteArray(values) => {
            out.extend_from_slice(&(values.len() as i32).to_be_bytes());
            out.extend(values.iter().map(|v| *v as u8));
        }
        Value::String(v) => write_string(out, v),
        Value::List { tag, items } => {
            out.push(*tag);
            out.extend_from_slice(&(items.len() as i32).to_be_bytes());
            for item in items {
                write_value(out, item);
            }
        }
        Value::Compound(entries) => {
            for (name, value) in entries {
                out.push(value.tag());
                write_string(out, name);
                write_value(out, value);
            }
            out.push(0);
        }
        Value::IntArray(values) => {
            out.extend_from_slice(&(values.len() as i32).to_be_bytes());
            for value in values {
                out.extend_from_slice(&value.to_be_bytes());
            }
        }
        Value::LongArray(values) => {
            out.extend_from_slice(&(values.len() as i32).to_be_bytes());
            for value in values {
                out.extend_from_slice(&value.to_be_bytes());
            }
        }
    }
}

/// Writes one unnamed root compound.
pub fn write(root: &Value) -> Result<Vec<u8>, String> {
    if root.compound().is_none() {
        return Err("the NBT root is not a compound".into());
    }
    let mut out = vec![10, 0, 0];
    write_value(&mut out, root);
    Ok(out)
}

pub fn read_gz(bytes: &[u8]) -> Result<Value, String> {
    let mut raw = Vec::new();
    GzDecoder::new(bytes).read_to_end(&mut raw).map_err(|e| format!("the gzip NBT data is corrupt: {e}"))?;
    read(&raw)
}

pub fn write_gz(root: &Value) -> Result<Vec<u8>, String> {
    let raw = write(root)?;
    let mut gz = GzEncoder::new(Vec::new(), Compression::default());
    gz.write_all(&raw).map_err(|e| e.to_string())?;
    gz.finish().map_err(|e| e.to_string())
}

/// A flat copy of a compound, useful in tests and small merge operations.
pub fn entries(value: &Value) -> BTreeMap<String, Value> {
    value.compound().unwrap_or_default().iter().cloned().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_tag_round_trips() {
        let root = Value::Compound(vec![
            ("byte".into(), Value::Byte(-2)),
            ("short".into(), Value::Short(-300)),
            ("int".into(), Value::Int(70000)),
            ("long".into(), Value::Long(-9_000_000_000)),
            ("float".into(), Value::Float(1.5)),
            ("double".into(), Value::Double(-2.25)),
            ("bytes".into(), Value::ByteArray(vec![-1, 0, 2])),
            ("string".into(), Value::String("héllo".into())),
            ("list".into(), Value::List { tag: 8, items: vec![Value::String("a".into()), Value::String("b".into())] }),
            ("compound".into(), Value::Compound(vec![("x".into(), Value::Int(1))])),
            ("ints".into(), Value::IntArray(vec![1, -2])),
            ("longs".into(), Value::LongArray(vec![3, -4])),
        ]);
        assert_eq!(read(&write(&root).unwrap()).unwrap(), root);
    }

    #[test]
    fn gzip_round_trips() {
        let root = Value::Compound(vec![("Data".into(), Value::Compound(vec![("LevelName".into(), Value::String("World".into()))]))]);
        assert_eq!(read_gz(&write_gz(&root).unwrap()).unwrap(), root);
    }
}
