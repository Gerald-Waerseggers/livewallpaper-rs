//! The values in a scene file, and what can change them while the scene runs.

use super::animation::Animation;
use serde::de::{Deserialize, Deserializer, Error, SeqAccess, Visitor};
use serde::ser::{Serialize, Serializer};
use serde_json::Value as Json;

/// Up to four numbers, such as a place or a color.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vector {
    pub parts: [f32; 4],
    pub count: usize,
}

impl Vector {
    pub fn new<const N: usize>(from: [f32; N]) -> Self {
        let mut parts = [0.0; 4];
        parts[..N].copy_from_slice(&from);
        Self { parts, count: N }
    }

    /// Reads "1 0.5 0". Some old files have commas in between.
    pub fn parse(text: &str) -> Option<Self> {
        let mut vector = Self::default();
        for part in text.split([' ', ',', '\t']).filter(|part| !part.is_empty()) {
            *vector.parts.get_mut(vector.count)? = part.parse().ok()?;
            vector.count += 1;
        }
        (vector.count > 0).then_some(vector)
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub enum Value {
    #[default]
    None,
    Bool(bool),
    Number(f64),
    Vector(Vector),
    Text(String),
}

impl Value {
    pub fn from_json(json: &Json) -> Self {
        match json {
            Json::Bool(value) => Self::Bool(*value),
            Json::Number(value) => Self::Number(value.as_f64().unwrap_or_default()),
            Json::String(value) => Self::Text(value.clone()),
            _ => Self::None,
        }
    }

    pub fn vector<const N: usize>(from: [f32; N]) -> Self {
        Self::Vector(Vector::new(from))
    }

    pub fn is_none(&self) -> bool {
        *self == Self::None
    }

    pub fn as_bool(&self) -> bool {
        match self {
            Self::None => false,
            Self::Bool(value) => *value,
            Self::Number(value) => *value != 0.0,
            Self::Vector(vector) => vector.parts.iter().any(|&part| part != 0.0),
            Self::Text(text) => !matches!(text.as_str(), "" | "0" | "false" | "disabled"),
        }
    }

    pub fn as_number(&self) -> f64 {
        match self {
            Self::None => 0.0,
            Self::Bool(value) => f64::from(u8::from(*value)),
            Self::Number(value) => *value,
            Self::Vector(vector) => f64::from(vector.parts[0]),
            Self::Text(text) => {
                text.trim().parse().ok().or_else(|| Some(f64::from(Vector::parse(text)?.parts[0]))).unwrap_or_default()
            }
        }
    }

    /// The value as a number, if that is what it looks like.
    pub fn number(&self) -> Option<f64> {
        match self {
            Self::Bool(_) | Self::Number(_) => Some(self.as_number()),
            Self::Text(text) => text.trim().parse().ok(),
            Self::None | Self::Vector(_) => None,
        }
    }

    pub fn as_f32(&self) -> f32 {
        self.as_number() as f32
    }

    pub fn as_vector(&self) -> Vector {
        match self {
            Self::Vector(vector) => *vector,
            Self::Text(text) => Vector::parse(text).unwrap_or_default(),
            Self::None => Vector::default(),
            Self::Bool(_) | Self::Number(_) => Vector::new([self.as_f32()]),
        }
    }

    /// The first numbers of a vector. A single number counts for all of them.
    pub fn as_floats<const N: usize>(&self) -> [f32; N] {
        let vector = self.as_vector();
        std::array::from_fn(|index| match vector.count {
            1 => vector.parts[0],
            _ => vector.parts.get(index).copied().unwrap_or_default(),
        })
    }

    /// Turns a text such as "1 0.5 0" into numbers, so that scripts get them in this form.
    pub fn unpacked(self) -> Self {
        match &self {
            Self::Text(text) => match Vector::parse(text) {
                Some(vector) if vector.count == 1 => Self::Number(f64::from(vector.parts[0])),
                Some(vector) => Self::Vector(vector),
                None => self,
            },
            _ => self,
        }
    }

    pub fn as_text(&self) -> String {
        match self {
            Self::None => String::new(),
            Self::Bool(value) => value.to_string(),
            Self::Number(value) => value.to_string(),
            Self::Vector(vector) => {
                vector.parts[..vector.count].iter().map(f32::to_string).collect::<Vec<_>>().join(" ")
            }
            Self::Text(text) => text.clone(),
        }
    }
}

impl Serialize for Value {
    fn serialize<S: Serializer>(&self, to: S) -> Result<S::Ok, S::Error> {
        match self {
            Self::None => to.serialize_none(),
            Self::Bool(value) => to.serialize_bool(*value),
            Self::Number(value) if value.fract() == 0.0 && value.abs() < 1e15 => to.serialize_i64(*value as i64),
            Self::Number(value) => to.serialize_f64(*value),
            // As numbers with more digits they would not look like the ones that somebody wrote.
            Self::Vector(vector) => to.collect_seq(
                vector.parts[..vector.count].iter().map(|part| part.to_string().parse::<f64>().unwrap_or_default()),
            ),
            Self::Text(text) => to.serialize_str(text),
        }
    }
}

impl<'de> Deserialize<'de> for Value {
    fn deserialize<D: Deserializer<'de>>(from: D) -> Result<Self, D::Error> {
        struct Reader;
        impl<'de> Visitor<'de> for Reader {
            type Value = Value;

            fn expecting(&self, to: &mut std::fmt::Formatter) -> std::fmt::Result {
                to.write_str("true, false, a number, a text, or a list of up to four numbers")
            }

            fn visit_bool<E: Error>(self, value: bool) -> Result<Value, E> {
                Ok(Value::Bool(value))
            }

            fn visit_i64<E: Error>(self, value: i64) -> Result<Value, E> {
                Ok(Value::Number(value as f64))
            }

            fn visit_u64<E: Error>(self, value: u64) -> Result<Value, E> {
                Ok(Value::Number(value as f64))
            }

            fn visit_f64<E: Error>(self, value: f64) -> Result<Value, E> {
                Ok(Value::Number(value))
            }

            fn visit_str<E: Error>(self, value: &str) -> Result<Value, E> {
                Ok(Value::Text(value.to_owned()))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut list: A) -> Result<Value, A::Error> {
                let mut vector = Vector::default();
                while let Some(part) = list.next_element()? {
                    let place = vector.parts.get_mut(vector.count);
                    *place.ok_or_else(|| A::Error::invalid_length(5, &self))? = part;
                    vector.count += 1;
                }
                Ok(Value::Vector(vector))
            }
        }
        from.deserialize_any(Reader)
    }
}

/// A value in a scene file. Next to the value itself there can be things that change it.
#[derive(Clone, Debug, Default)]
pub struct Setting {
    pub value: Value,
    pub user: Option<Binding>,
    pub script: Option<Script>,
    pub animation: Option<Animation>,
}

/// Follows a property that the user can set.
#[derive(Clone, Debug, PartialEq)]
pub struct Binding {
    pub property: String,
    /// The value is `true` as long as the property has this value, and otherwise `false`.
    pub condition: Option<String>,
}

#[derive(Clone, Debug)]
pub struct Script {
    pub source: String,
    /// The settings of the script itself.
    pub properties: Json,
}

impl Setting {
    pub fn read(json: &Json) -> Self {
        let Some(object) = json.as_object() else {
            return Self { value: Value::from_json(json), ..Self::default() };
        };
        let script = json["script"].as_str().filter(|source| !source.is_empty());
        Self {
            value: Value::from_json(&json["value"]),
            user: Binding::read(&json["user"]),
            script: script
                .map(|source| Script { source: source.to_owned(), properties: json["scriptproperties"].clone() }),
            animation: object.get("animation").and_then(Animation::read),
        }
    }

    pub fn is_fixed(&self) -> bool {
        self.user.is_none() && self.script.is_none() && self.animation.is_none()
    }
}

impl Binding {
    fn read(json: &Json) -> Option<Self> {
        let (property, condition) = match json {
            Json::String(property) => (property.as_str(), None),
            _ => (json["name"].as_str()?, json.get("condition").map(|condition| Value::from_json(condition).as_text())),
        };
        (!property.is_empty()).then(|| Self { property: property.to_owned(), condition })
    }

    /// What the setting becomes when the property has `value`.
    pub fn apply(&self, value: &Value) -> Value {
        match &self.condition {
            Some(condition) => Value::Bool(value.as_text() == *condition),
            None => value.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn converts() {
        let text = Value::Text("0.5 1 -2.25".to_owned());
        assert_eq!(text.as_floats::<3>(), [0.5, 1.0, -2.25]);
        assert_eq!(text.as_vector().count, 3);
        assert_eq!(Value::Number(2.0).as_floats::<3>(), [2.0; 3]);
        assert_eq!(Value::vector([1.0, 2.0]).as_floats::<3>(), [1.0, 2.0, 0.0]);
        assert_eq!(Value::vector([1.0, 2.5]).as_text(), "1 2.5");
        assert_eq!(Value::Text("0.315, 0.135, 0.1125".to_owned()).as_floats::<3>(), [0.315, 0.135, 0.1125]);
        assert_eq!(Value::Text(" 7.5 ".to_owned()).as_number(), 7.5);
        assert!(!Value::Text("false".to_owned()).as_bool() && Value::Bool(true).as_number() == 1.0);
        assert!(Vector::parse("1 2 3 4 5").is_none() && Vector::parse("clock").is_none());
    }

    #[test]
    fn can_be_kept_in_files() {
        let values = std::collections::BTreeMap::from([
            ("a".to_owned(), Value::Bool(true)),
            ("b".to_owned(), Value::Number(3.0)),
            ("c".to_owned(), Value::Number(0.25)),
            ("d".to_owned(), Value::vector([0.92, 0.0, 1.0])),
            ("e".to_owned(), Value::Text("1".to_owned())),
        ]);
        let text = toml::to_string(&values).unwrap();
        assert_eq!(text, "a = true\nb = 3\nc = 0.25\nd = [0.92, 0.0, 1.0]\ne = \"1\"\n");
        assert_eq!(toml::from_str::<std::collections::BTreeMap<String, Value>>(&text).unwrap(), values);
        assert!(toml::from_str::<std::collections::BTreeMap<String, Value>>("a = [1, 2, 3, 4, 5]").is_err());
    }

    #[test]
    fn reads_settings() {
        let plain = Setting::read(&json!("1 2 3"));
        assert!(plain.is_fixed() && plain.value.as_floats::<3>() == [1.0, 2.0, 3.0]);
        let bound = Setting::read(&json!({ "user": { "name": "clock", "condition": "2" }, "value": true }));
        let binding = bound.user.unwrap();
        assert_eq!(binding.apply(&Value::Text("2".to_owned())), Value::Bool(true));
        assert_eq!(binding.apply(&Value::Number(2.0)), Value::Bool(true));
        assert_eq!(binding.apply(&Value::Text("1".to_owned())), Value::Bool(false));
        assert!(Setting::read(&json!({ "user": null, "value": 3 })).is_fixed());
        let scripted = Setting::read(&json!({ "script": "let a;", "scriptproperties": { "b": 1 }, "value": "x" }));
        assert_eq!(scripted.script.unwrap().properties["b"], 1);
    }
}
