//! Values on their way between Rust and JavaScript.

use crate::scene::value::{Value, Vector};
use rquickjs::{Ctx, FromJs, IntoJs, Type};

/// Vectors become arrays, which `host.js` turns into its own classes.
#[derive(Default)]
pub struct Js(pub Value);

impl<'js> IntoJs<'js> for Js {
    fn into_js(self, ctx: &Ctx<'js>) -> rquickjs::Result<rquickjs::Value<'js>> {
        match self.0 {
            Value::None => Ok(rquickjs::Value::new_undefined(ctx.clone())),
            Value::Bool(value) => value.into_js(ctx),
            Value::Number(value) => value.into_js(ctx),
            Value::Vector(Vector { parts, count: 1 }) => parts[0].into_js(ctx),
            Value::Vector(Vector { parts, count }) => parts[..count].to_vec().into_js(ctx),
            Value::Text(value) => value.into_js(ctx),
        }
    }
}

impl<'js> FromJs<'js> for Js {
    fn from_js(_: &Ctx<'js>, value: rquickjs::Value<'js>) -> rquickjs::Result<Self> {
        let number = |value: &rquickjs::Value| value.as_number().map(|number| number as f32);
        Ok(Self(match value.type_of() {
            Type::Bool => Value::Bool(value.as_bool().unwrap_or_default()),
            Type::Int | Type::Float => Value::Number(value.as_number().unwrap_or_default()),
            Type::String => Value::Text(value.get()?),
            Type::Array | Type::Object | Type::Proxy => {
                let Some(object) = value.as_object() else { return Ok(Self(Value::None)) };
                let mut vector = Vector::default();
                let array = object.as_array();
                for (index, name) in ["x", "y", "z", "w"].into_iter().enumerate() {
                    let part = match array {
                        Some(array) if index < array.len() => number(&array.get(index)?),
                        Some(_) => None,
                        None => number(&object.get(name)?),
                    };
                    let Some(part) = part else { break };
                    vector.parts[index] = part;
                    vector.count += 1;
                }
                if vector.count > 0 { Value::Vector(vector) } else { Value::None }
            }
            _ => Value::None,
        }))
    }
}
