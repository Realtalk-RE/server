use std::collections::BTreeMap;

use anyhow::{Context, bail};

pub fn parse(text: &str) -> anyhow::Result<BTreeMap<String, String>> {
    let normalized = text.replace("\r\n", "\n");
    let lines: Vec<&str> = normalized.split('\n').collect();
    let mut values = BTreeMap::new();
    let mut index = 0;
    while index < lines.len() {
        let line = lines[index].trim();
        if line.is_empty() || line.starts_with('#') {
            index += 1;
            continue;
        }
        let line = line.strip_prefix("export ").unwrap_or(line);
        let (key, raw) = line
            .split_once('=')
            .with_context(|| format!("line {} must use KEY=VALUE", index + 1))?;
        let key = key.trim();
        if key.is_empty() {
            bail!("line {} has an empty key", index + 1);
        }
        let (value, end) = parse_value(raw.trim(), &lines, index)?;
        values.insert(key.to_string(), value);
        index = end + 1;
    }
    Ok(values)
}

fn parse_value(value: &str, lines: &[&str], start: usize) -> anyhow::Result<(String, usize)> {
    match value.chars().next() {
        Some('\'') => {
            let (literal, end) = read_quoted(value, lines, start, '\'')?;
            Ok((literal[1..literal.len() - 1].to_string(), end))
        }
        Some('"') => {
            let (literal, end) = read_quoted(value, lines, start, '"')?;
            let unquoted = unescape(&literal[1..literal.len() - 1])
                .with_context(|| format!("line {} has an invalid quoted value", start + 1))?;
            Ok((unquoted, end))
        }
        _ => Ok((value.to_string(), start)),
    }
}

fn read_quoted(
    value: &str,
    lines: &[&str],
    start: usize,
    quote: char,
) -> anyhow::Result<(String, usize)> {
    let mut literal = value.to_string();
    let mut line = start;
    loop {
        if let Some(index) = closing_quote(&literal, quote) {
            let trailing = literal[index + 1..].trim();
            if !trailing.is_empty() && !trailing.starts_with('#') {
                bail!(
                    "line {} has unexpected text after the closing quote",
                    line + 1
                );
            }
            literal.truncate(index + 1);
            return Ok((literal, line));
        }
        line += 1;
        let next = lines
            .get(line)
            .with_context(|| format!("line {} has an unterminated quoted value", start + 1))?;
        literal.push('\n');
        literal.push_str(next);
    }
}

fn closing_quote(value: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    for (index, character) in value.char_indices().skip(1) {
        if escaped {
            escaped = false;
        } else if quote == '"' && character == '\\' {
            escaped = true;
        } else if character == quote {
            return Some(index);
        }
    }
    None
}

fn unescape(value: &str) -> Option<String> {
    let mut result = String::with_capacity(value.len());
    let mut characters = value.chars();
    while let Some(character) = characters.next() {
        if character != '\\' {
            result.push(character);
            continue;
        }
        result.push(match characters.next()? {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            '"' => '"',
            '\\' => '\\',
            _ => return None,
        });
    }
    Some(result)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plain_quoted_and_exported_values() {
        let values = parse(
            "\n# note\nPORT=8080\nBASE_URL=\"https://api.example.test/\"\nexport ROLE='realtalk_app'\n",
        )
        .unwrap();
        assert_eq!(values["PORT"], "8080");
        assert_eq!(values["BASE_URL"], "https://api.example.test/");
        assert_eq!(values["ROLE"], "realtalk_app");
    }

    #[test]
    fn reads_multiline_values_and_what_follows() {
        let values = parse("A='{\n  \"k\": \"v\\n\"\n}'\nB=\"one\ntwo\"\nC=ok\n").unwrap();
        assert_eq!(values["A"], "{\n  \"k\": \"v\\n\"\n}");
        assert_eq!(values["B"], "one\ntwo");
        assert_eq!(values["C"], "ok");
    }

    #[test]
    fn reads_escaped_json_lists() {
        let values = parse(r#"ALLOWED_ORIGINS="[\"http://localhost:5173\"]""#).unwrap();
        assert_eq!(values["ALLOWED_ORIGINS"], r#"["http://localhost:5173"]"#);
    }

    #[test]
    fn rejects_malformed_lines() {
        assert!(parse("DATABASE_URL").is_err());
        assert!(parse("=x").is_err());
        assert!(parse("A='never closed\n").is_err());
        assert!(parse("A='x' y").is_err());
    }
}
