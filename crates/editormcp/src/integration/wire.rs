use serde_json::Value;

fn escape_html(encoded: String) -> String {
    encoded
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
        .replace('&', "\\u0026")
}

pub fn plain(text: &str) -> String {
    Value::from(text)
        .to_string()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

pub fn quoted(text: &str) -> String {
    escape_html(plain(text))
}

pub fn object(fields: &[(&str, String)]) -> String {
    let members: Vec<String> = fields
        .iter()
        .map(|(name, value)| format!("{}:{value}", quoted(name)))
        .collect();
    format!("{{{}}}", members.join(","))
}

pub fn array(items: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", items.into_iter().collect::<Vec<_>>().join(","))
}

pub fn sorted(value: &Value) -> String {
    match value {
        Value::Object(members) => {
            let mut names: Vec<&String> = members.keys().collect();
            names.sort();
            let fields: Vec<(&str, String)> = names
                .into_iter()
                .map(|name| (name.as_str(), sorted(&members[name])))
                .collect();
            object(&fields)
        }
        Value::Array(items) => array(items.iter().map(sorted)),
        Value::String(text) => quoted(text),
        other => other.to_string(),
    }
}
