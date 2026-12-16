//! Photoshop action descriptors: the typed key–value trees Adobe files use
//! for settings (brush presets in ABR files, and many other resources).
//! Follows "Descriptor structure" in Adobe's Photoshop File Format
//! Specification. The input is untrusted: every length is checked against
//! the bytes left and nesting is bounded.

use crate::common::Cur;
use engine_core::error::EngineResult;

/// Deepest nesting accepted.
const MAX_DEPTH: usize = 32;

#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Descriptor(Descriptor),
    List(Vec<Value>),
    Double(f64),
    /// A number with a unit: `#Pxl`, `#Prc`, `#Ang`, `#Rsl`, `#Rlt`, `#Nne`.
    UnitFloat {
        unit: String,
        value: f64,
    },
    UnitFloats {
        unit: String,
        values: Vec<f64>,
    },
    Text(String),
    Enum {
        type_id: String,
        value: String,
    },
    Integer(i32),
    LargeInteger(i64),
    Bool(bool),
    Class {
        name: String,
        id: String,
    },
    /// A reference to an object; its parts are not kept.
    Reference,
    Data(Vec<u8>),
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Descriptor {
    /// Class ID, such as `brushPreset` or `Objc` keys like `Brsh`.
    pub class: String,
    pub items: Vec<(String, Value)>,
}

impl Descriptor {
    pub fn get(&self, key: &str) -> Option<&Value> {
        self.items.iter().find(|(k, _)| k == key).map(|(_, v)| v)
    }

    /// A number: double, unit float or integer.
    pub fn number(&self, key: &str) -> Option<f64> {
        match self.get(key)? {
            Value::Double(v) | Value::UnitFloat { value: v, .. } => Some(*v),
            Value::Integer(v) => Some(*v as f64),
            Value::LargeInteger(v) => Some(*v as f64),
            _ => None,
        }
    }

    pub fn bool(&self, key: &str) -> Option<bool> {
        match self.get(key)? {
            Value::Bool(b) => Some(*b),
            _ => None,
        }
    }

    pub fn text(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Text(s) => Some(s),
            _ => None,
        }
    }

    pub fn descriptor(&self, key: &str) -> Option<&Descriptor> {
        match self.get(key)? {
            Value::Descriptor(d) => Some(d),
            _ => None,
        }
    }

    pub fn list(&self, key: &str) -> Option<&[Value]> {
        match self.get(key)? {
            Value::List(l) => Some(l),
            _ => None,
        }
    }

    /// The value of an enumerated item.
    pub fn enumerated(&self, key: &str) -> Option<&str> {
        match self.get(key)? {
            Value::Enum { value, .. } => Some(value),
            _ => None,
        }
    }
}

/// Reads a descriptor (without the version field some resources put
/// before it).
pub(crate) fn read(c: &mut Cur) -> EngineResult<Descriptor> {
    read_descriptor(c, 0)
}

fn unicode(c: &mut Cur) -> EngineResult<String> {
    let n = c.u32()? as usize;
    if n > c.left() / 2 {
        return Err(c.err("a string is longer than the data"));
    }
    let units: Vec<u16> = c
        .take(n * 2)?
        .chunks_exact(2)
        .map(|b| u16::from_be_bytes([b[0], b[1]]))
        .collect();
    let mut s = String::from_utf16_lossy(&units);
    while s.ends_with('\0') {
        s.pop();
    }
    Ok(s)
}

/// A class or key ID: a length-prefixed string, or four characters when
/// the length is zero.
fn id(c: &mut Cur) -> EngineResult<String> {
    let n = c.u32()? as usize;
    let n = if n == 0 { 4 } else { n };
    if n > c.left() {
        return Err(c.err("an identifier is longer than the data"));
    }
    Ok(c.take(n)?.iter().map(|&b| b as char).collect())
}

fn read_descriptor(c: &mut Cur, depth: usize) -> EngineResult<Descriptor> {
    if depth > MAX_DEPTH {
        return Err(c.err("descriptors are nested too deeply"));
    }
    let _name = unicode(c)?;
    let class = id(c)?;
    let count = c.u32()? as usize;
    // Each item takes at least eight bytes.
    if count > c.left() / 8 {
        return Err(c.err("a descriptor has more items than the data holds"));
    }
    let mut items = Vec::with_capacity(count);
    for _ in 0..count {
        let key = id(c)?;
        let value = read_value(c, depth)?;
        items.push((key, value));
    }
    Ok(Descriptor { class, items })
}

fn read_value(c: &mut Cur, depth: usize) -> EngineResult<Value> {
    let ty = c.key()?;
    Ok(match &ty {
        b"Objc" | b"GlbO" => Value::Descriptor(read_descriptor(c, depth + 1)?),
        b"VlLs" => {
            let n = c.u32()? as usize;
            if n > c.left() / 4 {
                return Err(c.err("a list has more items than the data holds"));
            }
            let mut l = Vec::with_capacity(n);
            for _ in 0..n {
                l.push(read_value(c, depth + 1)?);
            }
            Value::List(l)
        }
        b"doub" => Value::Double(c.f64()?),
        b"UntF" => {
            let unit = String::from_utf8_lossy(&c.key()?).into_owned();
            Value::UnitFloat {
                unit,
                value: c.f64()?,
            }
        }
        b"UnFl" => {
            let unit = String::from_utf8_lossy(&c.key()?).into_owned();
            let n = c.u32()? as usize;
            if n > c.left() / 8 {
                return Err(c.err("a number list is longer than the data"));
            }
            let values = (0..n).map(|_| c.f64()).collect::<EngineResult<_>>()?;
            Value::UnitFloats { unit, values }
        }
        b"TEXT" => Value::Text(unicode(c)?),
        b"enum" => Value::Enum {
            type_id: id(c)?,
            value: id(c)?,
        },
        b"long" => Value::Integer(c.i32()?),
        b"comp" => Value::LargeInteger(((c.u32()? as u64) << 32 | c.u32()? as u64) as i64),
        b"bool" => Value::Bool(c.u8()? != 0),
        b"type" | b"GlbC" => Value::Class {
            name: unicode(c)?,
            id: id(c)?,
        },
        b"alis" | b"tdta" => {
            let n = c.u32()? as usize;
            Value::Data(c.take(n)?.to_vec())
        }
        b"obj " => {
            read_reference(c)?;
            Value::Reference
        }
        other => {
            return Err(c.err(format!(
                "unsupported descriptor value type “{}”",
                String::from_utf8_lossy(other)
            )));
        }
    })
}

fn read_reference(c: &mut Cur) -> EngineResult<()> {
    let n = c.u32()? as usize;
    if n > c.left() / 4 {
        return Err(c.err("a reference has more items than the data holds"));
    }
    for _ in 0..n {
        let form = c.key()?;
        match &form {
            b"prop" => {
                unicode(c)?;
                id(c)?;
                id(c)?;
            }
            b"Clss" => {
                unicode(c)?;
                id(c)?;
            }
            b"Enmr" => {
                unicode(c)?;
                id(c)?;
                id(c)?;
                id(c)?;
            }
            b"rele" => {
                unicode(c)?;
                id(c)?;
                c.u32()?;
            }
            b"Idnt" | b"indx" => {
                c.u32()?;
            }
            b"name" => {
                unicode(c)?;
                id(c)?;
                unicode(c)?;
            }
            _ => return Err(c.err("unsupported reference form")),
        }
    }
    Ok(())
}

/// Builds descriptor bytes (artboard blocks of PSD files, and tests).
pub(crate) mod write {
    use super::Value;

    pub fn unicode(out: &mut Vec<u8>, s: &str) {
        let units: Vec<u16> = s.encode_utf16().collect();
        out.extend_from_slice(&(units.len() as u32).to_be_bytes());
        for u in units {
            out.extend_from_slice(&u.to_be_bytes());
        }
    }

    pub fn id(out: &mut Vec<u8>, s: &str) {
        if s.len() == 4 {
            out.extend_from_slice(&0u32.to_be_bytes());
        } else {
            out.extend_from_slice(&(s.len() as u32).to_be_bytes());
        }
        out.extend_from_slice(s.as_bytes());
    }

    pub fn descriptor(out: &mut Vec<u8>, class: &str, items: &[(&str, Value)]) {
        unicode(out, "");
        id(out, class);
        out.extend_from_slice(&(items.len() as u32).to_be_bytes());
        for (k, v) in items {
            id(out, k);
            value(out, v);
        }
    }

    pub fn value(out: &mut Vec<u8>, v: &Value) {
        match v {
            Value::Descriptor(d) => {
                out.extend_from_slice(b"Objc");
                let items: Vec<(&str, Value)> = d
                    .items
                    .iter()
                    .map(|(k, v)| (k.as_str(), v.clone()))
                    .collect();
                descriptor(out, &d.class, &items);
            }
            Value::List(l) => {
                out.extend_from_slice(b"VlLs");
                out.extend_from_slice(&(l.len() as u32).to_be_bytes());
                for v in l {
                    value(out, v);
                }
            }
            Value::Double(d) => {
                out.extend_from_slice(b"doub");
                out.extend_from_slice(&d.to_be_bytes());
            }
            Value::UnitFloat { unit, value } => {
                out.extend_from_slice(b"UntF");
                out.extend_from_slice(unit.as_bytes());
                out.extend_from_slice(&value.to_be_bytes());
            }
            Value::Text(s) => {
                out.extend_from_slice(b"TEXT");
                unicode(out, &format!("{s}\0"));
            }
            Value::Enum { type_id, value } => {
                out.extend_from_slice(b"enum");
                id(out, type_id);
                id(out, value);
            }
            Value::Integer(i) => {
                out.extend_from_slice(b"long");
                out.extend_from_slice(&i.to_be_bytes());
            }
            Value::Bool(b) => {
                out.extend_from_slice(b"bool");
                out.push(*b as u8);
            }
            Value::UnitFloats { unit, values } => {
                out.extend_from_slice(b"UnFl");
                out.extend_from_slice(unit.as_bytes());
                out.extend_from_slice(&(values.len() as u32).to_be_bytes());
                for v in values {
                    out.extend_from_slice(&v.to_be_bytes());
                }
            }
            Value::LargeInteger(i) => {
                out.extend_from_slice(b"comp");
                out.extend_from_slice(&i.to_be_bytes());
            }
            Value::Class { name, id: class } => {
                out.extend_from_slice(b"type");
                unicode(out, name);
                id(out, class);
            }
            // Reference parts are not kept: an empty reference.
            Value::Reference => {
                out.extend_from_slice(b"obj ");
                out.extend_from_slice(&0u32.to_be_bytes());
            }
            Value::Data(d) => {
                out.extend_from_slice(b"tdta");
                out.extend_from_slice(&(d.len() as u32).to_be_bytes());
                out.extend_from_slice(d);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(class: &str, items: Vec<(&str, Value)>) -> Descriptor {
        Descriptor {
            class: class.into(),
            items: items.into_iter().map(|(k, v)| (k.to_string(), v)).collect(),
        }
    }

    #[test]
    fn round_trips_the_value_types() {
        let inner = d(
            "computedBrush",
            vec![
                (
                    "Dmtr",
                    Value::UnitFloat {
                        unit: "#Pxl".into(),
                        value: 30.0,
                    },
                ),
                ("flipX", Value::Bool(true)),
            ],
        );
        let items = vec![
            ("Nm  ", Value::Text("Soft Round".into())),
            ("Brsh", Value::Descriptor(inner.clone())),
            ("Cnt ", Value::Integer(3)),
            ("Opct", Value::Double(0.5)),
            (
                "BlnM",
                Value::Enum {
                    type_id: "BlnM".into(),
                    value: "Mltp".into(),
                },
            ),
            (
                "list",
                Value::List(vec![Value::Integer(1), Value::Bool(false)]),
            ),
        ];
        let mut bytes = Vec::new();
        write::descriptor(&mut bytes, "brushPreset", &items);
        let got = read(&mut Cur::new("test", &bytes)).expect("read");
        assert_eq!(got.class, "brushPreset");
        assert_eq!(got.text("Nm  "), Some("Soft Round"));
        assert_eq!(got.descriptor("Brsh"), Some(&inner));
        assert_eq!(
            got.descriptor("Brsh").and_then(|b| b.number("Dmtr")),
            Some(30.0)
        );
        assert_eq!(got.number("Cnt "), Some(3.0));
        assert_eq!(got.number("Opct"), Some(0.5));
        assert_eq!(got.enumerated("BlnM"), Some("Mltp"));
        assert_eq!(got.list("list").map(|l| l.len()), Some(2));
    }

    #[test]
    fn malformed_descriptors_fail_cleanly() {
        let mut bytes = Vec::new();
        write::descriptor(&mut bytes, "x", &[("Nm  ", Value::Text("name".into()))]);
        for n in 0..bytes.len() {
            assert!(read(&mut Cur::new("test", &bytes[..n])).is_err(), "{n}");
        }
        // A huge item count is refused before allocating.
        let mut huge = Vec::new();
        write::unicode(&mut huge, "");
        write::id(&mut huge, "null");
        huge.extend_from_slice(&u32::MAX.to_be_bytes());
        assert!(read(&mut Cur::new("test", &huge)).is_err());
        // Nesting is bounded.
        let mut deep = Value::Integer(0);
        for _ in 0..40 {
            deep = Value::Descriptor(d("n", vec![("x", deep)]));
        }
        let mut bytes = Vec::new();
        write::descriptor(&mut bytes, "top", &[("x", deep)]);
        assert!(read(&mut Cur::new("test", &bytes)).is_err());
    }
}
