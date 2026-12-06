//! 入力スキーマ（JSON Schema の部分集合）の作成と検証。
//!
//! 対応: `type`（object / string / integer / boolean）、`properties`、`required`、
//! `additionalProperties: false`、`enum`、`minimum`、`maximum`。

use dm_core::{Error, Result};
use serde_json::{Map, Value, json};

pub struct Prop {
    pub name: &'static str,
    pub schema: Value,
    pub required: bool,
}

pub fn string(name: &'static str, description: &str, required: bool) -> Prop {
    Prop { name, schema: json!({ "type": "string", "description": description }), required }
}

pub fn enumeration(name: &'static str, description: &str, values: &[&str], required: bool) -> Prop {
    Prop { name, schema: json!({ "type": "string", "description": description, "enum": values }), required }
}

pub fn integer(name: &'static str, description: &str, min: i64, max: i64) -> Prop {
    Prop {
        name,
        schema: json!({ "type": "integer", "description": description, "minimum": min, "maximum": max }),
        required: false,
    }
}

pub fn boolean(name: &'static str, description: &str) -> Prop {
    Prop { name, schema: json!({ "type": "boolean", "description": description }), required: false }
}

pub fn project() -> Prop {
    string("project", dm_core::text!("プロジェクト ID", "Project ID").get(), true)
}

pub fn object(props: Vec<Prop>) -> Value {
    let mut properties = Map::new();
    let mut required = Vec::new();
    for p in props {
        if p.required {
            required.push(Value::from(p.name));
        }
        properties.insert(p.name.into(), p.schema);
    }
    json!({ "type": "object", "properties": properties, "required": required, "additionalProperties": false })
}

fn type_name(v: &Value) -> &'static str {
    match v {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(n) if n.is_i64() || n.is_u64() => "integer",
        Value::Number(_) => "number",
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

/// 入力をスキーマで検証する。
pub fn validate(schema: &Value, input: &Value) -> Result<()> {
    let Some(obj) = input.as_object() else {
        return Err(Error::invalid(dm_core::tr!(
            "入力はオブジェクトにしてください（{}）",
            "The input must be an object ({})",
            type_name(input)
        )));
    };
    let props = schema.get("properties").and_then(Value::as_object).cloned().unwrap_or_default();
    for req in schema.get("required").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
        if !obj.contains_key(req) {
            return Err(Error::invalid(dm_core::tr!("{req} を指定してください", "Specify {req}")));
        }
    }
    for (key, value) in obj {
        let Some(p) = props.get(key) else {
            if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
                let known: Vec<&str> = props.keys().map(String::as_str).collect();
                return Err(Error::invalid(dm_core::tr!(
                    "{key} は使えません（使える項目: {}）",
                    "{key} cannot be used (available fields: {})",
                    known.join(", ")
                )));
            }
            continue;
        };
        let want = p.get("type").and_then(Value::as_str).unwrap_or("string");
        let got = type_name(value);
        if want != got {
            return Err(Error::invalid(dm_core::tr!(
                "{key} は {want} で指定してください（{got} が渡されました）",
                "{key} must be a {want} ({got} was given)"
            )));
        }
        if let Some(allowed) = p.get("enum").and_then(Value::as_array)
            && !allowed.contains(value)
        {
            let list: Vec<String> = allowed.iter().filter_map(|v| v.as_str().map(str::to_string)).collect();
            return Err(Error::invalid(dm_core::tr!(
                "{key} は {} のいずれかにしてください",
                "{key} must be one of {}",
                list.join(" / ")
            )));
        }
        if let Some(n) = value.as_i64() {
            if let Some(min) = p.get("minimum").and_then(Value::as_i64)
                && n < min
            {
                return Err(Error::invalid(dm_core::tr!(
                    "{key} は {min} 以上にしてください",
                    "{key} must be at least {min}"
                )));
            }
            if let Some(max) = p.get("maximum").and_then(Value::as_i64)
                && n > max
            {
                return Err(Error::invalid(dm_core::tr!(
                    "{key} は {max} 以下にしてください",
                    "{key} must be at most {max}"
                )));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_inputs() {
        let s = object(vec![
            project(),
            enumeration("view", "v", &["raw", "normalized"], false),
            integer("limit", "n", 1, 100),
            boolean("all", "a"),
        ]);
        assert!(validate(&s, &json!({"project": "p"})).is_ok());
        assert!(validate(&s, &json!({"project": "p", "view": "raw", "limit": 5, "all": true})).is_ok());
        assert!(validate(&s, &json!({})).unwrap_err().message.contains("project"));
        assert!(validate(&s, &json!({"project": 1})).is_err());
        assert!(validate(&s, &json!({"project": "p", "view": "x"})).is_err());
        assert!(validate(&s, &json!({"project": "p", "limit": 0})).is_err());
        assert!(validate(&s, &json!({"project": "p", "limit": 1.5})).is_err());
        assert!(validate(&s, &json!({"project": "p", "extra": 1})).unwrap_err().message.contains("extra"));
        assert!(validate(&s, &json!([])).is_err());
    }
}
