//! A serde deserializer over the positioned YAML tree.
//!
//! Every error carries the mark of the node that caused it: an unknown field is reported on the
//! line of its key, a value of the wrong type on the line of the value, and a missing field on
//! the line where its mapping starts (`I20`). Plain scalars keep their YAML 1.2 core-schema type,
//! so `name: 12` is a number and a text field refuses it instead of guessing.

use std::fmt;

use serde::de::{
    self, DeserializeSeed, EnumAccess, IntoDeserializer, MapAccess, SeqAccess, VariantAccess,
    Visitor,
};

use super::libyaml::Mark;
use super::tree::{Entry, Node, NodeValue, Resolved, child_key};

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct DeError {
    pub(crate) message: String,
    pub(crate) mark: Option<Mark>,
    pub(crate) path: Option<String>,
}

impl DeError {
    /// Attaches the innermost position only: an error already placed keeps its node.
    fn at(mut self, mark: Mark, path: &str) -> Self {
        if self.mark.is_none() {
            self.mark = Some(mark);
            self.path = Some(path.to_owned());
        }
        self
    }
}

impl fmt::Display for DeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(&self.message)
    }
}

impl std::error::Error for DeError {}

impl de::Error for DeError {
    fn custom<T: fmt::Display>(message: T) -> Self {
        Self {
            message: message.to_string(),
            mark: None,
            path: None,
        }
    }
}

pub(crate) struct NodeDe<'de> {
    node: &'de Node,
    path: String,
}

impl<'de> NodeDe<'de> {
    pub(crate) fn root(node: &'de Node) -> Self {
        Self {
            node,
            path: String::new(),
        }
    }
}

fn is_null(node: &Node) -> bool {
    matches!(&node.value, NodeValue::Scalar(scalar) if scalar.resolve() == Resolved::Null)
}

impl<'de> de::Deserializer<'de> for NodeDe<'de> {
    type Error = DeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        let NodeDe { node, path } = self;
        let result = match &node.value {
            NodeValue::Scalar(scalar) => match scalar.resolve() {
                Resolved::Null => visitor.visit_unit(),
                Resolved::Bool(value) => visitor.visit_bool(value),
                Resolved::Int(value) => visitor.visit_i64(value),
                Resolved::UInt(value) => visitor.visit_u64(value),
                Resolved::Float(value) => visitor.visit_f64(value),
                Resolved::Text => visitor.visit_borrowed_str(&scalar.text),
            },
            NodeValue::Sequence(items) => {
                let mut access = SeqDe {
                    items: items.iter(),
                    index: 0,
                    path: &path,
                };
                visitor
                    .visit_seq(&mut access)
                    .and_then(|value| access.finish().map(|()| value))
            }
            NodeValue::Mapping(entries) => visitor.visit_map(MapDe {
                entries: entries.iter(),
                pending: None,
                path: &path,
            }),
        };
        result.map_err(|error| error.at(node.mark, &path))
    }

    fn deserialize_option<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        let (mark, path) = (self.node.mark, self.path.clone());
        let result = if is_null(self.node) {
            visitor.visit_none()
        } else {
            visitor.visit_some(self)
        };
        result.map_err(|error| error.at(mark, &path))
    }

    fn deserialize_newtype_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        visitor: V,
    ) -> Result<V::Value, DeError> {
        let (mark, path) = (self.node.mark, self.path.clone());
        visitor
            .visit_newtype_struct(self)
            .map_err(|error| error.at(mark, &path))
    }

    fn deserialize_enum<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _variants: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DeError> {
        let NodeDe { node, path } = self;
        let result = match &node.value {
            NodeValue::Scalar(scalar) if scalar.resolve() != Resolved::Null => {
                visitor.visit_enum(scalar.text.as_str().into_deserializer())
            }
            NodeValue::Mapping(entries) if entries.len() == 1 => visitor.visit_enum(EnumDe {
                entry: &entries[0],
                path: child_key(&path, &entries[0].key),
            }),
            _ => Err(de::Error::custom(
                "expected a variant name or a mapping with one variant",
            )),
        };
        result.map_err(|error| error.at(node.mark, &path))
    }

    fn deserialize_ignored_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        visitor.visit_unit()
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        unit unit_struct seq tuple tuple_struct map struct identifier
    }
}

struct SeqDe<'de, 'p> {
    items: std::slice::Iter<'de, Node>,
    index: usize,
    path: &'p str,
}

impl SeqDe<'_, '_> {
    fn finish(&self) -> Result<(), DeError> {
        if self.items.len() == 0 {
            Ok(())
        } else {
            Err(de::Error::custom(format!(
                "invalid length: {} more items than expected",
                self.items.len()
            )))
        }
    }
}

impl<'de> SeqAccess<'de> for SeqDe<'de, '_> {
    type Error = DeError;

    fn next_element_seed<T: DeserializeSeed<'de>>(
        &mut self,
        seed: T,
    ) -> Result<Option<T::Value>, DeError> {
        let Some(node) = self.items.next() else {
            return Ok(None);
        };
        let path = format!("{}[{}]", self.path, self.index);
        self.index += 1;
        seed.deserialize(NodeDe { node, path }).map(Some)
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.items.len())
    }
}

struct MapDe<'de, 'p> {
    entries: std::slice::Iter<'de, Entry>,
    pending: Option<&'de Entry>,
    path: &'p str,
}

impl<'de> MapAccess<'de> for MapDe<'de, '_> {
    type Error = DeError;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, DeError> {
        let Some(entry) = self.entries.next() else {
            return Ok(None);
        };
        self.pending = Some(entry);
        seed.deserialize(KeyDe {
            key: &entry.key,
            mark: entry.key_mark,
            path: child_key(self.path, &entry.key),
        })
        .map(Some)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(&mut self, seed: V) -> Result<V::Value, DeError> {
        let entry = self
            .pending
            .take()
            .ok_or_else(|| <DeError as de::Error>::custom("a value was read before its key"))?;
        seed.deserialize(NodeDe {
            node: &entry.value,
            path: child_key(self.path, &entry.key),
        })
    }

    fn size_hint(&self) -> Option<usize> {
        Some(self.entries.len())
    }
}

/// A mapping key: always text, placed on the key's own line.
struct KeyDe<'de> {
    key: &'de str,
    mark: Mark,
    path: String,
}

impl<'de> de::Deserializer<'de> for KeyDe<'de> {
    type Error = DeError;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, DeError> {
        visitor
            .visit_borrowed_str::<DeError>(self.key)
            .map_err(|error| error.at(self.mark, &self.path))
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string bytes byte_buf
        option unit unit_struct newtype_struct seq tuple tuple_struct map struct enum identifier
        ignored_any
    }
}

/// An externally tagged variant written as a one-key mapping: `variant: value`.
struct EnumDe<'de> {
    entry: &'de Entry,
    path: String,
}

impl<'de> EnumAccess<'de> for EnumDe<'de> {
    type Error = DeError;
    type Variant = NodeDe<'de>;

    fn variant_seed<V: DeserializeSeed<'de>>(
        self,
        seed: V,
    ) -> Result<(V::Value, Self::Variant), DeError> {
        let variant = seed.deserialize(KeyDe {
            key: &self.entry.key,
            mark: self.entry.key_mark,
            path: self.path.clone(),
        })?;
        Ok((
            variant,
            NodeDe {
                node: &self.entry.value,
                path: self.path,
            },
        ))
    }
}

impl<'de> VariantAccess<'de> for NodeDe<'de> {
    type Error = DeError;

    fn unit_variant(self) -> Result<(), DeError> {
        if is_null(self.node) {
            Ok(())
        } else {
            Err(
                <DeError as de::Error>::custom("a unit variant takes no value")
                    .at(self.node.mark, &self.path),
            )
        }
    }

    fn newtype_variant_seed<T: DeserializeSeed<'de>>(self, seed: T) -> Result<T::Value, DeError> {
        seed.deserialize(self)
    }

    fn tuple_variant<V: Visitor<'de>>(self, _len: usize, visitor: V) -> Result<V::Value, DeError> {
        de::Deserializer::deserialize_any(self, visitor)
    }

    fn struct_variant<V: Visitor<'de>>(
        self,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, DeError> {
        de::Deserializer::deserialize_any(self, visitor)
    }
}
