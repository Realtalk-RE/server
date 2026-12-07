use std::path::{Path, PathBuf};

const RULES: &[(&str, &[&str])] = &[
    (
        "domain",
        &[
            "crate::application",
            "crate::integration",
            "crate::storage",
            "sqlx",
            "axum::",
            "reqwest::",
            "tokio::net",
            "aws_sdk",
        ],
    ),
    (
        "application",
        &[
            "crate::integration",
            "crate::storage",
            "super::integration",
            "super::storage",
            "sqlx",
            "axum::",
            "reqwest::",
            "aws_sdk",
            "ClerkOAuthVerifier",
        ],
    ),
    (
        "integration",
        &["crate::storage", "super::storage", "sqlx::"],
    ),
    (
        "storage",
        &[
            "crate::integration",
            "super::integration",
            "axum::",
            "reqwest::",
        ],
    ),
];

fn rust_files(directory: &Path, found: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(directory).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            rust_files(&path, found);
        } else if path.extension().is_some_and(|extension| extension == "rs") {
            found.push(path);
        }
    }
}

fn layer_of(relative: &Path) -> Option<&'static str> {
    let first = relative.components().next()?.as_os_str().to_str()?;
    let name = first.strip_suffix(".rs").unwrap_or(first);
    RULES
        .iter()
        .map(|(layer, _)| *layer)
        .find(|layer| *layer == name)
}

fn is_test_code(relative: &Path) -> bool {
    relative.components().any(|part| {
        let part = part.as_os_str().to_string_lossy();
        part == "tests" || part == "tests.rs" || part == "testing.rs"
    })
}

#[test]
fn every_crate_respects_the_layer_boundaries() {
    let crates = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let mut checked = 0;
    let mut violations = Vec::new();
    for entry in std::fs::read_dir(crates).unwrap() {
        let root = entry.unwrap().path();
        let mut sources = Vec::new();
        for source_root in [root.join("src"), root.join("src/accounts")] {
            if !source_root.is_dir() {
                continue;
            }
            sources.clear();
            rust_files(&source_root, &mut sources);
            for file in &sources {
                let relative = file.strip_prefix(&source_root).unwrap();
                let Some(layer) = layer_of(relative) else {
                    continue;
                };
                if is_test_code(relative) {
                    continue;
                }
                checked += 1;
                let text = std::fs::read_to_string(file).unwrap();
                let production = text.split("#[cfg(test)]\nmod ").next().unwrap_or_default();
                let forbidden = RULES.iter().find(|(name, _)| *name == layer).unwrap().1;
                for needle in forbidden {
                    if production.contains(needle) {
                        violations.push(format!("{}: {layer} uses {needle}", file.display()));
                    }
                }
            }
        }
    }
    assert!(checked > 80, "only {checked} layered files found");
    assert!(violations.is_empty(), "\n{}", violations.join("\n"));
}
