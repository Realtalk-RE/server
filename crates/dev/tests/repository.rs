use std::path::{Path, PathBuf};
use std::process::Command;

#[derive(Clone, Copy)]
enum Syntax {
    Rust,
    Sql,
    Hash,
}

fn repository() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn tracked_files() -> Vec<String> {
    let output = Command::new("git")
        .arg("ls-files")
        .current_dir(repository())
        .output()
        .expect("run git ls-files");
    assert!(output.status.success(), "git ls-files failed");
    String::from_utf8(output.stdout)
        .expect("tracked paths are UTF-8")
        .lines()
        .filter(|path| repository().join(path).is_file())
        .map(str::to_string)
        .collect()
}

fn read(path: &str) -> String {
    std::fs::read_to_string(repository().join(path)).unwrap_or_else(|_| panic!("read {path}"))
}

fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn syntax_of(path: &str) -> Option<Syntax> {
    let name = file_name(path);
    if matches!(
        name,
        "Dockerfile" | ".env.example" | ".gitignore" | ".dockerignore"
    ) {
        return Some(Syntax::Hash);
    }
    match name.rsplit_once('.')?.1 {
        "rs" => Some(Syntax::Rust),
        "sql" => Some(Syntax::Sql),
        "sh" | "toml" | "yml" | "yaml" => Some(Syntax::Hash),
        _ => None,
    }
}

fn is_identifier(character: char) -> bool {
    character.is_alphanumeric() || character == '_'
}

fn raw_string_hashes(chars: &[char], quote: usize) -> Option<usize> {
    let mut start = quote;
    while start > 0 && chars[start - 1] == '#' {
        start -= 1;
    }
    let marked = start > 0 && chars[start - 1] == 'r';
    let standalone = start < 2 || !is_identifier(chars[start - 2]) || chars[start - 2] == 'b';
    (marked && standalone).then_some(quote - start)
}

fn closes_raw_string(chars: &[char], index: usize, hashes: usize) -> bool {
    chars[index] == '"'
        && (1..=hashes).all(|offset| chars.get(index + offset).is_some_and(|next| *next == '#'))
}

fn rust_comment_lines(text: &str) -> Vec<usize> {
    let chars: Vec<char> = text.chars().collect();
    let mut found = Vec::new();
    let mut line = 1;
    let mut index = 0;
    while index < chars.len() {
        let next = chars.get(index + 1).copied();
        match chars[index] {
            '\n' => line += 1,
            '/' if next == Some('/') => {
                found.push(line);
                while index + 1 < chars.len() && chars[index + 1] != '\n' {
                    index += 1;
                }
            }
            '/' if next == Some('*') => found.push(line),
            '"' => {
                let raw = raw_string_hashes(&chars, index);
                index += 1;
                while index < chars.len() {
                    let closed = match raw {
                        Some(hashes) => closes_raw_string(&chars, index, hashes),
                        None => chars[index] == '"',
                    };
                    if closed {
                        break;
                    }
                    if chars[index] == '\n' {
                        line += 1;
                    }
                    if raw.is_none() && chars[index] == '\\' {
                        index += 1;
                        if chars.get(index) == Some(&'\n') {
                            line += 1;
                        }
                    }
                    index += 1;
                }
            }
            '\'' if next == Some('\\') => {
                index += 3;
                while index < chars.len() && chars[index] != '\'' {
                    index += 1;
                }
            }
            '\'' if chars.get(index + 2) == Some(&'\'') => index += 2,
            _ => {}
        }
        index += 1;
    }
    found
}

fn sql_comment_lines(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    let mut in_string = false;
    for (number, line) in text.lines().enumerate() {
        if !in_string && line.trim_start().starts_with("-- +goose ") {
            continue;
        }
        let chars: Vec<char> = line.chars().collect();
        for (index, character) in chars.iter().enumerate() {
            let next = chars.get(index + 1);
            match *character {
                '\'' => in_string = !in_string,
                '-' if !in_string && next == Some(&'-') => {
                    found.push(number + 1);
                    break;
                }
                '/' if !in_string && next == Some(&'*') => {
                    found.push(number + 1);
                    break;
                }
                _ => {}
            }
        }
    }
    found
}

fn hash_comment_lines(text: &str) -> Vec<usize> {
    let mut found = Vec::new();
    for (number, line) in text.lines().enumerate() {
        let trimmed = line.trim_start();
        if (number == 0 && trimmed.starts_with("#!")) || trimmed.starts_with("# syntax=") {
            continue;
        }
        let mut quote = None;
        let mut previous = ' ';
        let mut escaped = false;
        for character in line.chars() {
            if escaped {
                escaped = false;
            } else if character == '\\' && quote == Some('"') {
                escaped = true;
            } else if quote == Some(character) {
                quote = None;
            } else if quote.is_none() && (character == '"' || character == '\'') {
                quote = Some(character);
            } else if quote.is_none() && character == '#' && previous.is_whitespace() {
                found.push(number + 1);
                break;
            }
            previous = character;
        }
    }
    found
}

fn comment_lines(text: &str, syntax: Syntax) -> Vec<usize> {
    match syntax {
        Syntax::Rust => rust_comment_lines(text),
        Syntax::Sql => sql_comment_lines(text),
        Syntax::Hash => hash_comment_lines(text),
    }
}

#[test]
fn the_scanner_tells_comments_from_text() {
    let rust = [
        "let url = \"https://example.test\";",
        "let raw = r#\"a \" // b\"#;",
        "let slash = '/'; let quote = '\"'; let escaped = '\\''; // found",
        "fn borrow<'a>(text: &'a str) -> &'a str { text } /* found */",
        "let lines = \"first \\",
        "    second // still text\";",
        "/// found",
    ]
    .join("\n");
    assert_eq!(rust_comment_lines(&rust), [3, 4, 7]);

    let sql = [
        "-- +goose Up",
        "SELECT '-- text', 'it''s -- text';",
        "SELECT 1; -- found",
        "-- found",
        "SELECT 'two",
        "-- +goose lines of text';",
        "/* found */",
    ]
    .join("\n");
    assert_eq!(sql_comment_lines(&sql), [3, 4, 7]);

    let shell = [
        "#!/usr/bin/env bash",
        "if [ $# -ne 1 ]; then echo \"${#name} # text\"; fi",
        "echo 'a # b' # found",
        "  # found",
        "#! found",
    ]
    .join("\n");
    assert_eq!(hash_comment_lines(&shell), [3, 4, 5]);
    assert!(hash_comment_lines("# syntax=docker/dockerfile:1\nFROM scratch").is_empty());
}

#[test]
fn tracked_sources_have_no_comments() {
    let mut checked = 0;
    let mut violations = Vec::new();
    for path in tracked_files() {
        let Some(syntax) = syntax_of(&path) else {
            continue;
        };
        checked += 1;
        for line in comment_lines(&read(&path), syntax) {
            violations.push(format!("{path}:{line}"));
        }
    }
    assert!(checked > 300, "only {checked} source files found");
    assert!(violations.is_empty(), "\n{}", violations.join("\n"));
}

#[test]
fn migrations_never_name_a_database_role() {
    let migrations: Vec<String> = tracked_files()
        .into_iter()
        .filter(|path| path.starts_with("db/migrations/") && path.ends_with(".sql"))
        .collect();
    assert!(migrations.len() >= 42, "{} migrations", migrations.len());
    for path in migrations {
        let sql = read(&path);
        for role in ["realtalk_app", "realtalk_migrator"] {
            assert!(!sql.contains(role), "{path} names {role}");
        }
    }
}

#[test]
fn bootstrap_stores_no_password() {
    let bootstrap: Vec<String> = tracked_files()
        .into_iter()
        .filter(|path| path.starts_with("db/bootstrap/"))
        .collect();
    assert!(!bootstrap.is_empty());
    for path in bootstrap {
        assert!(!read(&path).to_uppercase().contains("PASSWORD"), "{path}");
    }
}

#[test]
fn queries_list_their_columns() {
    for path in tracked_files() {
        let production = path.ends_with(".rs") && !path.contains("/tests/");
        if production {
            assert!(!read(&path).to_uppercase().contains("SELECT *"), "{path}");
        }
    }
}
