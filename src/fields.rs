//! Reading JSON objects strictly: every name must be known, and every problem
//! says where it is. Used for the settings file and for requests.

use std::collections::BTreeSet;

use serde_json::{Map, Value};

/// What is wrong, and with which field.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Problem {
    /// For example `formats[0].players.min`.
    pub name: String,
    pub reason: String,
}

impl Problem {
    pub fn new(name: impl Into<String>, reason: impl std::fmt::Display) -> Self {
        Self {
            name: name.into(),
            reason: reason.to_string(),
        }
    }
}

impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.name.is_empty() {
            write!(f, "{}", self.reason)
        } else {
            write!(f, "{}: {}", self.name, self.reason)
        }
    }
}

/// The fields of one object. Take the known ones, then call [`Fields::end`].
#[derive(Debug)]
pub struct Fields {
    path: String,
    map: Map<String, Value>,
}

impl Fields {
    /// `path` is the name of the object itself, empty for the outermost.
    pub fn new(value: Value, path: &str) -> Result<Self, Problem> {
        match value {
            Value::Object(map) => Ok(Self {
                path: path.to_string(),
                map,
            }),
            _ => Err(Problem::new(path, "must be an object")),
        }
    }

    /// The full name of a field.
    pub fn name(&self, field: &str) -> String {
        if self.path.is_empty() {
            field.to_string()
        } else {
            format!("{}.{field}", self.path)
        }
    }

    pub fn optional(&mut self, field: &str) -> Option<Value> {
        self.map.remove(field)
    }

    pub fn required(&mut self, field: &str) -> Result<Value, Problem> {
        self.optional(field)
            .ok_or_else(|| Problem::new(self.name(field), "is missing"))
    }

    pub fn text(&mut self, field: &str) -> Result<String, Problem> {
        let value = self.required(field)?;
        text(value, &self.name(field))
    }

    /// A whole number from `min` to `max`.
    pub fn number(&mut self, field: &str, min: u64, max: u64) -> Result<u64, Problem> {
        let value = self.required(field)?;
        number(&value, &self.name(field), min, max)
    }

    /// The same, or `default` when the field is not there.
    pub fn number_or(
        &mut self,
        field: &str,
        default: u64,
        min: u64,
        max: u64,
    ) -> Result<u64, Problem> {
        match self.optional(field) {
            None => Ok(default),
            Some(value) => number(&value, &self.name(field), min, max),
        }
    }

    /// Refuse whatever has not been taken.
    pub fn end(self) -> Result<(), Problem> {
        match self.map.keys().next() {
            None => Ok(()),
            Some(field) => {
                let short: String = field.chars().take(64).collect();
                Err(Problem::new(self.name(&short), "is not a known field"))
            }
        }
    }
}

pub fn text(value: Value, name: &str) -> Result<String, Problem> {
    match value {
        Value::String(text) => Ok(text),
        _ => Err(Problem::new(name, "must be a string")),
    }
}

pub fn number(value: &Value, name: &str, min: u64, max: u64) -> Result<u64, Problem> {
    value
        .as_u64()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| {
            let range = match (min, max) {
                (0, u64::MAX) => "must be a whole number, zero or more".to_string(),
                (_, u64::MAX) => format!("must be a whole number, {min} or more"),
                _ => format!("must be a whole number from {min} to {max}"),
            };
            Problem::new(name, range)
        })
}

pub fn rating(value: &Value, name: &str) -> Result<i32, Problem> {
    value
        .as_i64()
        .and_then(|n| i32::try_from(n).ok())
        .ok_or_else(|| Problem::new(name, "must be a whole number that fits in 32 bits"))
}

/// A number that may have a fraction.
pub fn decimal(value: &Value, name: &str, min: f64, max: f64) -> Result<f64, Problem> {
    value
        .as_f64()
        .filter(|n| (min..=max).contains(n))
        .ok_or_else(|| Problem::new(name, format!("must be a number from {min} to {max}")))
}

pub fn flag(value: &Value, name: &str) -> Result<bool, Problem> {
    value
        .as_bool()
        .ok_or_else(|| Problem::new(name, "must be true or false"))
}

pub fn list(value: Value, name: &str) -> Result<Vec<Value>, Problem> {
    match value {
        Value::Array(items) => Ok(items),
        _ => Err(Problem::new(name, "must be a list")),
    }
}

/// A list of a client. Longer ones are refused before anything is made of them.
pub fn short_list(value: Value, name: &str, max: usize) -> Result<Vec<Value>, Problem> {
    let items = list(value, name)?;
    if items.len() > max {
        let text = format!("must have at most {max} entries");
        return Err(Problem::new(name, text));
    }
    Ok(items)
}

/// Read JSON, and refuse an object that has the same name twice. The parser
/// would quietly use the last one.
pub fn read_json(text: &str) -> Result<Value, Result<Problem, serde_json::Error>> {
    let value = serde_json::from_str(text).map_err(Err)?;
    match repeated_name(text) {
        None => Ok(value),
        Some(name) => {
            let short: String = name.chars().take(64).collect();
            Err(Ok(Problem::new(short, "appears twice in one object")))
        }
    }
}

/// The first name that is twice in the same object. `text` must be valid JSON.
fn repeated_name(text: &str) -> Option<String> {
    let bytes = text.as_bytes();
    // The names of the objects around the current place.
    let mut open: Vec<BTreeSet<String>> = Vec::new();
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'{' => open.push(BTreeSet::new()),
            b'}' => {
                open.pop();
            }
            b'"' => {
                let start = at;
                at += 1;
                while at < bytes.len() && bytes[at] != b'"' {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                let after = bytes.get(at + 1..).unwrap_or_default();
                let is_name = after.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b':');
                if is_name && let Some(names) = open.last_mut() {
                    // Two spellings of one name are the same name.
                    let name: String = serde_json::from_str(text.get(start..=at)?).ok()?;
                    if names.contains(&name) {
                        return Some(name);
                    }
                    names.insert(name);
                }
            }
            _ => {}
        }
        at += 1;
    }
    None
}

/// The rule of the engine for ids and names.
pub fn is_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && !id.chars().any(char::is_control)
}

/// An id or name of the settings file.
pub fn id(value: Value, name: &str) -> Result<String, Problem> {
    let id = text(value, name)?;
    if is_id(&id) {
        Ok(id)
    } else {
        Err(Problem::new(
            name,
            "must be 1 to 64 bytes without control characters",
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn c5_a_name_that_is_twice_in_one_object_is_found() {
        for (text, name) in [
            (r#"{"a":1,"a":1}"#, "a"),
            (r#"{"a":1,"\u0061" : 2}"#, "a"),
            (r#"[{"b":{}},{"x":[{"y":1,"z":"}","y":2}]}]"#, "y"),
            (r#"{"\"":{"c":1},"\"":1}"#, "\""),
            (r#"{"":1,"":2}"#, ""),
        ] {
            assert_eq!(repeated_name(text).as_deref(), Some(name), "{text}");
        }
        for text in [
            r#"{"a":{"a":{"a":"a"}},"b":["a","a"]}"#,
            r#"[{"a":1},{"a":1}]"#,
            r#"{"a":"\"a\":","b":"\\","c":"{\"b\":1"}"#,
            r#""a""#,
            "1",
        ] {
            assert_eq!(repeated_name(text), None, "{text}");
        }
    }
}
