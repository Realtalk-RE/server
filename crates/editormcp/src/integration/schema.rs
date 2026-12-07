use serde_json::Value;

fn type_of(value: &Value) -> &'static str {
    match value {
        Value::Null => "null",
        Value::Bool(_) => "boolean",
        Value::Number(number) => {
            if number.as_f64().is_some_and(|float| float.fract() == 0.0) {
                "integer"
            } else {
                "number"
            }
        }
        Value::String(_) => "string",
        Value::Array(_) => "array",
        Value::Object(_) => "object",
    }
}

fn display(value: &Value) -> String {
    match value {
        Value::Null => "<invalid reflect.Value>".to_string(),
        Value::String(text) => text.clone(),
        Value::Array(items) => format!(
            "[{}]",
            items.iter().map(display).collect::<Vec<_>>().join(" ")
        ),
        Value::Object(members) => {
            let mut names: Vec<&String> = members.keys().collect();
            names.sort();
            let entries: Vec<String> = names
                .into_iter()
                .map(|name| format!("{name}:{}", display(&members[name])))
                .collect();
            format!("map[{}]", entries.join(" "))
        }
        Value::Number(number) => number
            .as_f64()
            .map_or_else(|| number.to_string(), |float| float.to_string()),
        Value::Bool(flag) => flag.to_string(),
    }
}

fn check_type(schema: &Value, value: &Value) -> Result<(), String> {
    let actual = type_of(value);
    let matches = |wanted: &str| wanted == actual || (wanted == "number" && actual == "integer");
    match &schema["type"] {
        Value::String(wanted) if !matches(wanted) => Err(format!(
            "type: {} has type {actual:?}, want {wanted:?}",
            display(value)
        )),
        Value::Array(wanted) => {
            let wanted: Vec<&str> = wanted.iter().filter_map(Value::as_str).collect();
            if wanted.iter().any(|name| matches(name)) {
                return Ok(());
            }
            Err(format!(
                "type: {} has type {actual:?}, want one of {:?}",
                display(value),
                wanted.join(", ")
            ))
        }
        _ => Ok(()),
    }
}

fn check(schema: &Value, value: &Value, path: &str) -> Result<(), String> {
    check_type(schema, value)?;
    let nested = |child_schema: &Value, child: &Value, child_path: String| {
        check(child_schema, child, &child_path)
            .map_err(|error| format!("validating {child_path}: {error}"))
    };
    if let (Value::Array(items), Some(item_schema)) = (value, schema.get("items")) {
        for item in items {
            nested(item_schema, item, format!("{path}/items"))?;
        }
    }
    let Value::Object(members) = value else {
        return Ok(());
    };
    let properties = schema.get("properties").and_then(Value::as_object);
    if let Some(properties) = properties {
        for (name, property_schema) in properties {
            if let Some(member) = members.get(name) {
                nested(property_schema, member, format!("{path}/properties/{name}"))?;
            }
        }
    }
    if schema.get("additionalProperties") == Some(&Value::Bool(false)) {
        let extra: Vec<String> = members
            .keys()
            .filter(|name| !properties.is_some_and(|known| known.contains_key(*name)))
            .map(|name| format!("{name:?}"))
            .collect();
        if !extra.is_empty() {
            return Err(format!(
                "unexpected additional properties [{}]",
                extra.join(" ")
            ));
        }
    }
    let missing: Vec<String> = schema
        .get("required")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .filter(|name| !members.contains_key(*name))
        .map(|name| format!("{name:?}"))
        .collect();
    if !missing.is_empty() {
        return Err(format!(
            "required: missing properties: [{}]",
            missing.join(" ")
        ));
    }
    Ok(())
}

pub fn validate_arguments(schema: &Value, arguments: &Value) -> Result<(), String> {
    check(schema, arguments, "")
        .map_err(|error| format!("validating \"arguments\": validating root: {error}"))
}
