use std::path::PathBuf;

fn main() {
    let directory = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../db/migrations");
    println!("cargo::rerun-if-changed={}", directory.display());
    let mut files: Vec<PathBuf> = std::fs::read_dir(&directory)
        .expect("read migrations directory")
        .map(|entry| entry.expect("read migration entry").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "sql"))
        .collect();
    files.sort();
    let entries: String = files
        .iter()
        .map(|path| {
            let name = path.file_name().and_then(|name| name.to_str()).expect("file name");
            let version: i64 = name
                .split_once('_')
                .and_then(|(prefix, _)| prefix.parse().ok())
                .expect("migration names start with a version number");
            let source = path.canonicalize().expect("canonical migration path");
            format!(
                "    Migration {{ version: {version}, name: {name:?}, source: include_str!({source:?}) }},\n"
            )
        })
        .collect();
    let output = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR")).join("embedded.rs");
    std::fs::write(
        output,
        format!("pub const MIGRATIONS: &[Migration] = &[\n{entries}];\n"),
    )
    .expect("write embedded migrations");
}
