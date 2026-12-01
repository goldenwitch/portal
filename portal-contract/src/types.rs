// SPDX-License-Identifier: BUSL-1.1
//! A contract's types, the values they hold, and the one encoding each value has.

use std::fmt;

use toml::Value as Toml;

use crate::ContractError;

/// The most fields one struct, or variants one enum, holds.
pub const MAX_MEMBERS: usize = 256;

/// A type a contract declares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Type {
    Bool,
    U8,
    U16,
    U32,
    U64,
    I64,
    /// At most `max` bytes.
    Bytes {
        max: u32,
    },
    /// At most `max` bytes of UTF-8.
    String {
        max: u32,
    },
    Optional(Box<Type>),
    /// At most `max` items.
    List {
        item: Box<Type>,
        max: u32,
    },
    Struct(Vec<Field>),
    Enum(Vec<Variant>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub ty: Type,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Variant {
    pub name: String,
    pub ty: Option<Type>,
}

/// A value of some type. A struct's fields and an enum's variant are by position, as the type
/// orders them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Value {
    Bool(bool),
    U8(u8),
    U16(u16),
    U32(u32),
    U64(u64),
    I64(i64),
    Bytes(Vec<u8>),
    String(String),
    Optional(Option<Box<Value>>),
    List(Vec<Value>),
    Struct(Vec<Value>),
    Enum(u16, Option<Box<Value>>),
}

/// Why a value does not encode as its type, or bytes do not decode as one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CodecError {
    /// The value is not of the type.
    Shape,
    /// Bytes, text, or a list longer than its type allows.
    TooLong,
    /// The bytes are not the one encoding of any value of the type.
    Malformed,
}

impl fmt::Display for CodecError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(match self {
            Self::Shape => "the value is not of its type",
            Self::TooLong => "the value is longer than its type allows",
            Self::Malformed => "the bytes are not an encoding of the type",
        })
    }
}

impl Type {
    /// 1 for a scalar, bytes, or text; 1 more than its deepest part otherwise.
    pub fn depth(&self) -> usize {
        1 + match self {
            Self::Optional(inner) | Self::List { item: inner, .. } => inner.depth(),
            Self::Struct(fields) => fields
                .iter()
                .map(|field| field.ty.depth())
                .max()
                .unwrap_or(0),
            Self::Enum(variants) => variants
                .iter()
                .filter_map(|variant| variant.ty.as_ref().map(Type::depth))
                .max()
                .unwrap_or(0),
            _ => 0,
        }
    }

    /// The longest encoding of any value of the type, saturating.
    pub fn max_encoded_bytes(&self) -> u64 {
        match self {
            Self::Bool | Self::U8 => 1,
            Self::U16 => 2,
            Self::U32 => 4,
            Self::U64 | Self::I64 => 8,
            Self::Bytes { max } | Self::String { max } => 4 + u64::from(*max),
            Self::Optional(inner) => 1u64.saturating_add(inner.max_encoded_bytes()),
            Self::List { item, max } => {
                4u64.saturating_add(item.max_encoded_bytes().saturating_mul(u64::from(*max)))
            }
            Self::Struct(fields) => fields.iter().fold(0u64, |sum, field| {
                sum.saturating_add(field.ty.max_encoded_bytes())
            }),
            Self::Enum(variants) => 2u64.saturating_add(
                variants
                    .iter()
                    .filter_map(|variant| variant.ty.as_ref().map(Type::max_encoded_bytes))
                    .max()
                    .unwrap_or(0),
            ),
        }
    }

    /// The type `toml` writes, as a contract document's `Types` table states it.
    pub(crate) fn from_toml(toml: &Toml, at: &str) -> Result<Self, ContractError> {
        let invalid = |detail: &str| ContractError::Document(format!("{at}: {detail}"));
        match toml {
            Toml::String(name) => match name.as_str() {
                "bool" => Ok(Self::Bool),
                "u8" => Ok(Self::U8),
                "u16" => Ok(Self::U16),
                "u32" => Ok(Self::U32),
                "u64" => Ok(Self::U64),
                "i64" => Ok(Self::I64),
                other => Err(invalid(&format!("{other:?} is not a type"))),
            },
            Toml::Table(table) => {
                let kind = ["bytes", "string", "optional", "list", "struct", "enum"]
                    .into_iter()
                    .find(|kind| table.contains_key(*kind))
                    .ok_or_else(|| invalid("a type table names its kind"))?;
                let allowed: &[&str] = if kind == "list" {
                    &["list", "max"]
                } else {
                    &[kind]
                };
                if let Some(key) = table.keys().find(|key| !allowed.contains(&key.as_str())) {
                    return Err(invalid(&format!("{key} is not part of a {kind} type")));
                }
                let max = |value: Option<&Toml>| {
                    value
                        .and_then(Toml::as_integer)
                        .and_then(|max| u32::try_from(max).ok())
                        .ok_or_else(|| invalid(&format!("a {kind} needs a max in 0..2^32")))
                };
                match kind {
                    "bytes" => Ok(Self::Bytes {
                        max: max(table.get("bytes"))?,
                    }),
                    "string" => Ok(Self::String {
                        max: max(table.get("string"))?,
                    }),
                    "optional" => Ok(Self::Optional(Box::new(Self::from_toml(
                        &table["optional"],
                        &format!("{at}.optional"),
                    )?))),
                    "list" => Ok(Self::List {
                        item: Box::new(Self::from_toml(&table["list"], &format!("{at}.list"))?),
                        max: max(table.get("max"))?,
                    }),
                    "struct" => {
                        let members = members(&table["struct"], &format!("{at}.struct"), true)?;
                        Ok(Self::Struct(
                            members
                                .into_iter()
                                .map(|(name, ty)| Field {
                                    name,
                                    ty: ty.expect("a field has a type"),
                                })
                                .collect(),
                        ))
                    }
                    _ => {
                        let members = members(&table["enum"], &format!("{at}.enum"), false)?;
                        Ok(Self::Enum(
                            members
                                .into_iter()
                                .map(|(name, ty)| Variant { name, ty })
                                .collect(),
                        ))
                    }
                }
            }
            _ => Err(invalid("a type is a name or a table")),
        }
    }

    /// `value`'s one encoding, appended to `out`.
    pub fn encode(&self, value: &Value, out: &mut Vec<u8>) -> Result<(), CodecError> {
        let prefixed = |out: &mut Vec<u8>, bytes: &[u8], max: u32| {
            let length = u32::try_from(bytes.len())
                .ok()
                .filter(|length| *length <= max)
                .ok_or(CodecError::TooLong)?;
            out.extend_from_slice(&length.to_be_bytes());
            out.extend_from_slice(bytes);
            Ok(())
        };
        match (self, value) {
            (Self::Bool, Value::Bool(value)) => out.push(u8::from(*value)),
            (Self::U8, Value::U8(value)) => out.push(*value),
            (Self::U16, Value::U16(value)) => out.extend_from_slice(&value.to_be_bytes()),
            (Self::U32, Value::U32(value)) => out.extend_from_slice(&value.to_be_bytes()),
            (Self::U64, Value::U64(value)) => out.extend_from_slice(&value.to_be_bytes()),
            (Self::I64, Value::I64(value)) => out.extend_from_slice(&value.to_be_bytes()),
            (Self::Bytes { max }, Value::Bytes(bytes)) => prefixed(out, bytes, *max)?,
            (Self::String { max }, Value::String(text)) => prefixed(out, text.as_bytes(), *max)?,
            (Self::Optional(_), Value::Optional(None)) => out.push(0),
            (Self::Optional(inner), Value::Optional(Some(value))) => {
                out.push(1);
                inner.encode(value, out)?;
            }
            (Self::List { item, max }, Value::List(items)) => {
                let count = u32::try_from(items.len())
                    .ok()
                    .filter(|count| count <= max)
                    .ok_or(CodecError::TooLong)?;
                out.extend_from_slice(&count.to_be_bytes());
                for value in items {
                    item.encode(value, out)?;
                }
            }
            (Self::Struct(fields), Value::Struct(values)) if fields.len() == values.len() => {
                for (field, value) in fields.iter().zip(values) {
                    field.ty.encode(value, out)?;
                }
            }
            (Self::Enum(variants), Value::Enum(index, value)) => {
                let variant = variants.get(usize::from(*index)).ok_or(CodecError::Shape)?;
                out.extend_from_slice(&index.to_be_bytes());
                match (&variant.ty, value) {
                    (None, None) => {}
                    (Some(ty), Some(value)) => ty.encode(value, out)?,
                    _ => return Err(CodecError::Shape),
                }
            }
            _ => return Err(CodecError::Shape),
        }
        Ok(())
    }

    /// The value `bytes` encodes, which must be all of them.
    pub fn decode(&self, bytes: &[u8]) -> Result<Value, CodecError> {
        let mut reader = Reader(bytes);
        let value = self.read(&mut reader)?;
        if !reader.0.is_empty() {
            return Err(CodecError::Malformed);
        }
        Ok(value)
    }

    fn read(&self, reader: &mut Reader<'_>) -> Result<Value, CodecError> {
        let flag = |reader: &mut Reader<'_>| match reader.array::<1>()?[0] {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(CodecError::Malformed),
        };
        Ok(match self {
            Self::Bool => Value::Bool(flag(reader)?),
            Self::U8 => Value::U8(reader.array::<1>()?[0]),
            Self::U16 => Value::U16(u16::from_be_bytes(reader.array()?)),
            Self::U32 => Value::U32(u32::from_be_bytes(reader.array()?)),
            Self::U64 => Value::U64(u64::from_be_bytes(reader.array()?)),
            Self::I64 => Value::I64(i64::from_be_bytes(reader.array()?)),
            Self::Bytes { max } => Value::Bytes(reader.prefixed(*max)?.to_vec()),
            Self::String { max } => Value::String(
                String::from_utf8(reader.prefixed(*max)?.to_vec())
                    .map_err(|_| CodecError::Malformed)?,
            ),
            Self::Optional(inner) => Value::Optional(match flag(reader)? {
                false => None,
                true => Some(Box::new(inner.read(reader)?)),
            }),
            Self::List { item, max } => {
                let count = u32::from_be_bytes(reader.array()?);
                if count > *max {
                    return Err(CodecError::Malformed);
                }
                // Each item takes at least a byte unless it is an empty struct, which a contract
                // never declares, so the count cannot make this allocate past the input.
                let mut items = Vec::with_capacity((count as usize).min(reader.0.len()));
                for _ in 0..count {
                    items.push(item.read(reader)?);
                }
                Value::List(items)
            }
            Self::Struct(fields) => Value::Struct(
                fields
                    .iter()
                    .map(|field| field.ty.read(reader))
                    .collect::<Result<_, _>>()?,
            ),
            Self::Enum(variants) => {
                let index = u16::from_be_bytes(reader.array()?);
                let variant = variants
                    .get(usize::from(index))
                    .ok_or(CodecError::Malformed)?;
                let value = match &variant.ty {
                    None => None,
                    Some(ty) => Some(Box::new(ty.read(reader)?)),
                };
                Value::Enum(index, value)
            }
        })
    }
}

/// The members of a struct or an enum, each `{ name, type }`, with `type` required when
/// `typed`.
fn members(
    toml: &Toml,
    at: &str,
    typed: bool,
) -> Result<Vec<(String, Option<Type>)>, ContractError> {
    let invalid = |detail: String| ContractError::Document(format!("{at}: {detail}"));
    let entries = toml
        .as_array()
        .filter(|entries| (1..=MAX_MEMBERS).contains(&entries.len()))
        .ok_or_else(|| invalid(format!("1..{MAX_MEMBERS} members")))?;
    let mut members: Vec<(String, Option<Type>)> = Vec::with_capacity(entries.len());
    for (index, entry) in entries.iter().enumerate() {
        let at = format!("{at}[{index}]");
        let table = entry
            .as_table()
            .ok_or_else(|| invalid(format!("[{index}] must be a table")))?;
        if let Some(key) = table
            .keys()
            .find(|key| !matches!(key.as_str(), "name" | "type"))
        {
            return Err(invalid(format!("[{index}]: {key} is not part of a member")));
        }
        let name = table
            .get("name")
            .and_then(Toml::as_str)
            .filter(|name| portal::core::extensions::is_name(name))
            .ok_or_else(|| invalid(format!("[{index}] needs a name of a-z, 0-9, `-`, `_`")))?;
        if members.iter().any(|(other, _)| other == name) {
            return Err(invalid(format!("{name} repeats")));
        }
        let ty = match table.get("type") {
            Some(ty) => Some(Type::from_toml(ty, &format!("{at}.type"))?),
            None if typed => return Err(invalid(format!("[{index}] needs a type"))),
            None => None,
        };
        members.push((name.to_owned(), ty));
    }
    Ok(members)
}

struct Reader<'a>(&'a [u8]);

impl<'a> Reader<'a> {
    fn take(&mut self, length: usize) -> Result<&'a [u8], CodecError> {
        if self.0.len() < length {
            return Err(CodecError::Malformed);
        }
        let (taken, rest) = self.0.split_at(length);
        self.0 = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], CodecError> {
        Ok(self.take(N)?.try_into().expect("N bytes"))
    }

    /// `Prefixed` bytes of at most `max`.
    fn prefixed(&mut self, max: u32) -> Result<&'a [u8], CodecError> {
        let length = u32::from_be_bytes(self.array()?);
        if length > max {
            return Err(CodecError::Malformed);
        }
        self.take(length as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ty(text: &str) -> Type {
        let document: toml::Table = toml::from_str(&format!("t = {text}")).unwrap();
        Type::from_toml(&document["t"], "t").unwrap()
    }

    fn round_trip(ty: &Type, value: Value) -> Vec<u8> {
        let mut bytes = Vec::new();
        ty.encode(&value, &mut bytes).unwrap();
        assert_eq!(ty.decode(&bytes), Ok(value));
        assert!(bytes.len() as u64 <= ty.max_encoded_bytes());
        bytes
    }

    #[test]
    fn every_type_round_trips_within_its_bound() {
        let shape = ty(r#"{ struct = [
            { name = "flag", type = "bool" },
            { name = "count", type = "u16" },
            { name = "delta", type = "i64" },
            { name = "label", type = { string = 8 } },
            { name = "blob", type = { optional = { bytes = 4 } } },
            { name = "items", type = { list = "u8", max = 3 } },
            { name = "pick", type = { enum = [{ name = "none" }, { name = "some", type = "u32" }] } },
        ] }"#);
        let value = Value::Struct(vec![
            Value::Bool(true),
            Value::U16(0x0102),
            Value::I64(-2),
            Value::String("hé".into()),
            Value::Optional(Some(Box::new(Value::Bytes(vec![9, 8])))),
            Value::List(vec![Value::U8(1), Value::U8(2)]),
            Value::Enum(1, Some(Box::new(Value::U32(7)))),
        ]);
        let bytes = round_trip(&shape, value);
        assert_eq!(&bytes[..3], &[1, 1, 2]);
        assert_eq!(shape.depth(), 3);
        // 1 + 2 + 8 + (4 + 8) + (1 + 4 + 4) + (4 + 3) + (2 + 4)
        assert_eq!(shape.max_encoded_bytes(), 45);
        round_trip(&ty("{ enum = [{ name = \"a\" }] }"), Value::Enum(0, None));
        round_trip(&ty("{ optional = \"u64\" }"), Value::Optional(None));
    }

    #[test]
    fn values_past_their_bounds_and_bytes_outside_the_encoding_are_refused() {
        let text = ty("{ string = 2 }");
        let mut out = Vec::new();
        assert_eq!(
            text.encode(&Value::String("abc".into()), &mut out),
            Err(CodecError::TooLong)
        );
        assert_eq!(text.encode(&Value::U8(1), &mut out), Err(CodecError::Shape));
        let list = ty("{ list = \"u8\", max = 1 }");
        assert_eq!(
            list.encode(&Value::List(vec![Value::U8(1), Value::U8(2)]), &mut out),
            Err(CodecError::TooLong)
        );

        for (ty, bytes) in [
            (Type::Bool, &[2][..]),
            (Type::U16, &[1]),
            (Type::U8, &[1, 2]),
            (text.clone(), &[0, 0, 0, 3, b'a', b'b', b'c']),
            (text.clone(), &[0, 0, 0, 2, 0xff, 0xfe]),
            (list.clone(), &[0, 0, 0, 2, 1, 2]),
            (ty("{ optional = \"u8\" }"), &[2, 0]),
            (ty("{ enum = [{ name = \"a\" }] }"), &[0, 1]),
        ] {
            assert!(ty.decode(bytes).is_err(), "{ty:?} {bytes:?}");
        }
    }

    #[test]
    fn type_documents_outside_the_forms_are_refused() {
        for text in [
            "\"u128\"",
            "1",
            "{ bytes = -1 }",
            "{ string = \"8\" }",
            "{ list = \"u8\" }",
            "{ bytes = 1, max = 2 }",
            "{ struct = [] }",
            "{ struct = [{ name = \"a\" }] }",
            "{ struct = [{ name = \"a\", type = \"u8\" }, { name = \"a\", type = \"u8\" }] }",
            "{ struct = [{ name = \"A\", type = \"u8\" }] }",
            "{ enum = [{ name = \"a\", extra = 1 }] }",
            "{ widget = 1 }",
        ] {
            let document: toml::Table = toml::from_str(&format!("t = {text}")).unwrap();
            assert!(Type::from_toml(&document["t"], "t").is_err(), "{text}");
        }
    }
}
