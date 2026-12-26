/* ***
 *
 * kastalia
 *
 * SPDX-License-Identifier: Apache-2.0
 *
 * ***
 */

// A transit-JSON decoder, enough to read the values a Logseq database stores. Written from the
// transit format's public description: `~`-prefixed scalars, `["^ ", ...]` maps, `["~#tag", value]`
// tagged values, and a per-message cache that `^` codes refer back to.

/* === Modules === */

/* === Re-Exports === */

/* === Imports === */

// Standard Library Imports

// Third Party Imports

// Local Imports
use crate::error::{Error, Result};

/* === Constants === */

/// Cache codes are one or two characters counted from `0`, in base 44, so the cache holds 44 x 44
/// entries before it starts over.
const CACHE_FIRST: u32 = '0' as u32;
const CACHE_DIGITS: usize = 44;
const CACHE_SIZE: usize = CACHE_DIGITS * CACHE_DIGITS;

/// Strings shorter than this are never cached.
const CACHE_MIN: usize = 4;

/* === Macros === */

/* === Type Aliases === */

/* === Structs === */

/// Decodes one transit message; the cache lives for one message.
struct Decoder {
    cache: Vec<String>,
}

/* === Enums === */

/// A decoded transit value.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    String(String),
    /// A keyword such as `:block/title`, without its colon.
    Keyword(String),
    Uuid(u128),
    Array(Vec<Value>),
    Map(Vec<(Value, Value)>),
    Tagged(String, Box<Value>),
}

/* === Traits === */

/* === Implementations === */

impl Value {
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Self::String(text) => Some(text),
            _ => None,
        }
    }

    pub fn as_keyword(&self) -> Option<&str> {
        match self {
            Self::Keyword(name) => Some(name),
            _ => None,
        }
    }

    pub fn as_int(&self) -> Option<i64> {
        match self {
            Self::Int(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_bool(&self) -> Option<bool> {
        match self {
            Self::Bool(value) => Some(*value),
            _ => None,
        }
    }

    pub fn as_array(&self) -> Option<&[Value]> {
        match self {
            Self::Array(items) => Some(items),
            _ => None,
        }
    }

    /// The value under the keyword `key` in a map.
    pub fn get(&self, key: &str) -> Option<&Value> {
        let Self::Map(entries) = self else { return None };
        entries.iter().find(|(name, _)| name.as_keyword() == Some(key)).map(|(_, value)| value)
    }
}

impl Decoder {
    fn value(&mut self, json: &serde_json::Value, key: bool) -> Result<Value> {
        Ok(match json {
            serde_json::Value::Null => Value::Null,
            serde_json::Value::Bool(value) => Value::Bool(*value),
            serde_json::Value::Number(number) => match number.as_i64() {
                Some(value) => Value::Int(value),
                None => Value::Float(number.as_f64().unwrap_or_default()),
            },
            serde_json::Value::String(text) => scalar(self.raw(text, key)?),
            serde_json::Value::Array(items) => self.array(items)?,
            serde_json::Value::Object(entries) => {
                let mut map = Vec::with_capacity(entries.len());
                for (name, value) in entries {
                    map.push((scalar(self.raw(name, true)?), self.value(value, false)?));
                }
                Value::Map(map)
            }
        })
    }

    fn array(&mut self, items: &[serde_json::Value]) -> Result<Value> {
        if items.first().and_then(serde_json::Value::as_str) == Some("^ ") {
            let mut map = Vec::with_capacity(items.len() / 2);
            for pair in items[1..].chunks(2) {
                let [name, value] = pair else { return Err(Error::Transit("a map has a key without a value".into())) };
                map.push((self.value(name, true)?, self.value(value, false)?));
            }
            return Ok(Value::Map(map));
        }
        if let [serde_json::Value::String(first), value] = items {
            let raw = self.raw(first, false)?;
            if let Some(tag) = raw.strip_prefix("~#") {
                return Ok(Value::Tagged(tag.to_owned(), Box::new(self.value(value, false)?)));
            }
            return Ok(Value::Array(vec![scalar(raw), self.value(value, false)?]));
        }
        items.iter().map(|item| self.value(item, false)).collect::<Result<_>>().map(Value::Array)
    }

    /// The written form of a string: a cache code resolved, or the string itself, cached when the
    /// format says it is.
    fn raw(&mut self, text: &str, key: bool) -> Result<String> {
        if let Some(code) = text.strip_prefix('^').filter(|code| !code.is_empty() && *code != " ") {
            let index = code.chars().try_fold(0_usize, |index, digit| {
                let digit = (digit as u32).checked_sub(CACHE_FIRST).filter(|digit| (*digit as usize) < CACHE_DIGITS)?;
                Some(index * CACHE_DIGITS + digit as usize)
            });
            return index
                .and_then(|index| self.cache.get(index).cloned())
                .ok_or_else(|| Error::Transit(format!("unknown cache code {text:?}")));
        }
        let cacheable = text.len() >= CACHE_MIN && (key || ["~:", "~$", "~#"].iter().any(|prefix| text.starts_with(prefix)));
        if cacheable {
            if self.cache.len() == CACHE_SIZE {
                self.cache.clear();
            }
            self.cache.push(text.to_owned());
        }
        Ok(text.to_owned())
    }
}

/* === Public Functions === */

/// Decodes one transit-JSON message.
pub fn decode(text: &str) -> Result<Value> {
    let json: serde_json::Value = serde_json::from_str(text)?;
    Decoder { cache: Vec::new() }.value(&json, false)
}

/* === Private Functions === */

/// The value a written string stands for: `~`-prefixed scalars decoded, escapes removed.
fn scalar(raw: String) -> Value {
    let mut chars = raw.chars();
    if chars.next() != Some('~') {
        return Value::String(raw);
    }
    let Some(kind) = chars.next() else { return Value::String(raw) };
    let rest = chars.as_str();
    match kind {
        ':' => Value::Keyword(rest.to_owned()),
        'u' => u128::from_str_radix(&rest.replace('-', ""), 16).map_or_else(|_| Value::String(raw.clone()), Value::Uuid),
        'i' | 'm' => rest.parse().map_or_else(|_| Value::String(rest.to_owned()), Value::Int),
        'd' => rest.parse().map_or_else(|_| Value::String(rest.to_owned()), Value::Float),
        '?' => Value::Bool(rest == "t"),
        '_' => Value::Null,
        '~' | '^' | '`' => Value::String(raw[1..].to_owned()),
        _ => Value::String(rest.to_owned()),
    }
}

/* === Tests === */

#[cfg(test)]
mod tests {
    use super::*;

    fn keyword(name: &str) -> Value {
        Value::Keyword(name.to_owned())
    }

    #[test]
    fn maps_scalars_and_cache_codes() {
        let value = decode(r#"["^ ","~:block/title","~~tilde","~:block/uuid","~u00000001-0000-0000-0000-00000000000f","~:n","~i42","list",["~:block/title","^0","^1"]]"#).unwrap();
        assert_eq!(value.get("block/title"), Some(&Value::String("~tilde".into())));
        assert_eq!(value.get("block/uuid"), Some(&Value::Uuid(0x0000_0001_0000_0000_0000_0000_0000_000f)));
        assert_eq!(value.get("n"), Some(&Value::Int(42)), "short keys are never cached");
        let Some(Value::Array(list)) = value.get("list").cloned().or_else(|| {
            let Value::Map(entries) = &value else { return None };
            entries.iter().find(|(name, _)| name.as_str() == Some("list")).map(|(_, value)| value.clone())
        }) else {
            panic!("list")
        };
        assert_eq!(
            list,
            vec![keyword("block/title"), keyword("block/title"), keyword("block/uuid")],
            "codes name the cached strings in order"
        );
    }

    #[test]
    fn tagged_values_and_escapes() {
        assert_eq!(
            decode(r#"["~#set",[1,2]]"#).unwrap(),
            Value::Tagged("set".into(), Box::new(Value::Array(vec![Value::Int(1), Value::Int(2)])))
        );
        assert_eq!(decode(r#""~^caret""#).unwrap(), Value::String("^caret".into()));
        assert!(decode(r#""^9""#).is_err(), "an unknown cache code is an error");
    }
}
