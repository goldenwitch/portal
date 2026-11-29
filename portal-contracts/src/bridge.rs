// SPDX-License-Identifier: BUSL-1.1
//! The bridge between a contract's types and Rust's: how a Rust value goes in and out.

use crate::types::{Type, Value};

/// A Rust type that stands for a contract type.
///
/// `fits` checks the shape alone; bounds such as a string's `max` are checked when a value is
/// encoded, since one Rust type stands for every bound.
pub trait Bridge: Sized {
    /// Whether this Rust type has `ty`'s shape.
    fn fits(ty: &Type) -> bool;
    fn to_value(&self) -> Value;
    /// The Rust value of a value already decoded as a type this fits.
    fn from_value(value: Value) -> Option<Self>;
}

/// A Rust type that is one of a contract's messages, named as the contract names it: a
/// notify's body, or a request's request.
pub trait Message: Bridge {
    const NAME: &'static str;
}

macro_rules! scalar {
    ($($rust:ty => $variant:ident),+ $(,)?) => {$(
        impl Bridge for $rust {
            fn fits(ty: &Type) -> bool {
                matches!(ty, Type::$variant)
            }

            fn to_value(&self) -> Value {
                Value::$variant(*self)
            }

            fn from_value(value: Value) -> Option<Self> {
                match value {
                    Value::$variant(value) => Some(value),
                    _ => None,
                }
            }
        }
    )+};
}

scalar!(bool => Bool, u8 => U8, u16 => U16, u32 => U32, u64 => U64, i64 => I64);

impl Bridge for String {
    fn fits(ty: &Type) -> bool {
        matches!(ty, Type::String { .. })
    }

    fn to_value(&self) -> Value {
        Value::String(self.clone())
    }

    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::String(text) => Some(text),
            _ => None,
        }
    }
}

/// A contract's `bytes`. `Vec<u8>` is a list of `u8`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Bytes(pub Vec<u8>);

impl Bridge for Bytes {
    fn fits(ty: &Type) -> bool {
        matches!(ty, Type::Bytes { .. })
    }

    fn to_value(&self) -> Value {
        Value::Bytes(self.0.clone())
    }

    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::Bytes(bytes) => Some(Self(bytes)),
            _ => None,
        }
    }
}

impl<T: Bridge> Bridge for Option<T> {
    fn fits(ty: &Type) -> bool {
        matches!(ty, Type::Optional(inner) if T::fits(inner))
    }

    fn to_value(&self) -> Value {
        Value::Optional(self.as_ref().map(|value| Box::new(value.to_value())))
    }

    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::Optional(None) => Some(None),
            Value::Optional(Some(value)) => T::from_value(*value).map(Some),
            _ => None,
        }
    }
}

impl<T: Bridge> Bridge for Vec<T> {
    fn fits(ty: &Type) -> bool {
        matches!(ty, Type::List { item, .. } if T::fits(item))
    }

    fn to_value(&self) -> Value {
        Value::List(self.iter().map(Bridge::to_value).collect())
    }

    fn from_value(value: Value) -> Option<Self> {
        match value {
            Value::List(items) => items.into_iter().map(T::from_value).collect(),
            _ => None,
        }
    }
}

/// Declares a struct and its `Bridge` to a contract struct whose fields have the same names, in
/// the same order. With `message = "name"`, the struct is also that contract message.
///
/// ```
/// portal_contracts::bridge! {
///     #[message = "sum"]
///     #[derive(Debug, Clone, PartialEq)]
///     pub struct Sum {
///         pub a: u64,
///         pub b: u64,
///     }
/// }
/// ```
#[macro_export]
macro_rules! bridge {
    (
        #[message = $name:literal]
        $(#[$meta:meta])*
        $vis:vis struct $type:ident { $($field_vis:vis $field:ident : $field_type:ty),+ $(,)? }
    ) => {
        $crate::bridge! {
            $(#[$meta])*
            $vis struct $type { $($field_vis $field : $field_type),+ }
        }

        impl $crate::Message for $type {
            const NAME: &'static str = $name;
        }
    };
    (
        $(#[$meta:meta])*
        $vis:vis struct $type:ident { $($field_vis:vis $field:ident : $field_type:ty),+ $(,)? }
    ) => {
        $(#[$meta])*
        $vis struct $type { $($field_vis $field : $field_type),+ }

        impl $crate::Bridge for $type {
            fn fits(ty: &$crate::Type) -> bool {
                let $crate::Type::Struct(fields) = ty else {
                    return false;
                };
                let names: &[&str] = &[$(stringify!($field)),+];
                let mut fields = fields.iter();
                fields.len() == names.len()
                    $(&& fields.next().is_some_and(|field| {
                        field.name == stringify!($field)
                            && <$field_type as $crate::Bridge>::fits(&field.ty)
                    }))+
            }

            fn to_value(&self) -> $crate::Value {
                $crate::Value::Struct(vec![$($crate::Bridge::to_value(&self.$field)),+])
            }

            fn from_value(value: $crate::Value) -> Option<Self> {
                let $crate::Value::Struct(values) = value else {
                    return None;
                };
                let mut values = values.into_iter();
                let built = Self {
                    $($field: <$field_type as $crate::Bridge>::from_value(values.next()?)?),+
                };
                values.next().is_none().then_some(built)
            }
        }
    };
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::types::Field;

    bridge! {
        #[message = "point"]
        #[derive(Debug, Clone, PartialEq)]
        struct Point {
            x: i64,
            label: Option<String>,
            tags: Vec<u16>,
        }
    }

    fn field(name: &str, ty: Type) -> Field {
        Field {
            name: name.to_owned(),
            ty,
        }
    }

    fn point_type() -> Type {
        Type::Struct(vec![
            field("x", Type::I64),
            field("label", Type::Optional(Box::new(Type::String { max: 8 }))),
            field(
                "tags",
                Type::List {
                    item: Box::new(Type::U16),
                    max: 4,
                },
            ),
        ])
    }

    #[test]
    fn a_bridged_struct_fits_its_contract_type_and_round_trips() {
        assert_eq!(Point::NAME, "point");
        assert!(Point::fits(&point_type()));
        let point = Point {
            x: -1,
            label: Some("here".into()),
            tags: vec![1, 2],
        };
        let mut bytes = Vec::new();
        point_type().encode(&point.to_value(), &mut bytes).unwrap();
        let decoded = point_type().decode(&bytes).unwrap();
        assert_eq!(Point::from_value(decoded), Some(point));
    }

    #[test]
    fn a_bridged_struct_does_not_fit_another_shape() {
        let Type::Struct(fields) = point_type() else {
            unreachable!()
        };
        let renamed = {
            let mut fields = fields.clone();
            fields[0].name = "y".into();
            Type::Struct(fields)
        };
        let retyped = {
            let mut fields = fields.clone();
            fields[0].ty = Type::U64;
            Type::Struct(fields)
        };
        let shorter = Type::Struct(fields[..2].to_vec());
        let reordered = Type::Struct(vec![
            fields[1].clone(),
            fields[0].clone(),
            fields[2].clone(),
        ]);
        for ty in [renamed, retyped, shorter, reordered, Type::I64] {
            assert!(!Point::fits(&ty), "{ty:?}");
        }
        assert!(!Bytes::fits(&Type::List {
            item: Box::new(Type::U8),
            max: 1
        }));
        assert!(Vec::<u8>::fits(&Type::List {
            item: Box::new(Type::U8),
            max: 1
        }));
    }
}
