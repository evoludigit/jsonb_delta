//! Guards the coherence between the crate version, the extension control
//! file, and the shipped SQL script. Issue #14 was the crate advancing to
//! 0.2.0 while the control file kept installing 0.1.0.
//!
//! Also guards the versions of Rust, pgrx and `PostgreSQL` that the
//! documentation names: `Cargo.toml` decides them.

use std::path::{Path, PathBuf};

/// Parse `default_version` out of an extension control file.
fn control_default_version(control: &str) -> Option<String> {
    control.lines().find_map(|line| {
        let (key, value) = line.split_once('=')?;
        if key.trim() != "default_version" {
            return None;
        }
        Some(value.trim().trim_matches('\'').to_string())
    })
}

fn control_file() -> String {
    read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("jsonb_delta.control"))
}

#[test]
fn control_default_version_matches_crate_version() {
    let control = control_file();
    let default_version =
        control_default_version(&control).expect("jsonb_delta.control has no default_version line");
    assert_eq!(
        default_version,
        env!("CARGO_PKG_VERSION"),
        "jsonb_delta.control default_version ({default_version}) disagrees with \
         Cargo.toml version ({}) — users would install an extension labelled \
         with the wrong version",
        env!("CARGO_PKG_VERSION"),
    );
}

#[test]
fn sql_script_for_crate_version_is_shipped() {
    let script = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("sql")
        .join(format!("jsonb_delta--{}.sql", env!("CARGO_PKG_VERSION")));
    assert!(
        script.is_file(),
        "{} is missing — regenerate with `just schema`",
        script.display(),
    );
}

#[test]
fn parses_quoted_default_version() {
    assert_eq!(
        control_default_version("comment = 'x'\ndefault_version = '0.9.9'\n"),
        Some("0.9.9".to_string()),
    );
    assert_eq!(control_default_version("comment = 'x'\n"), None);
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_else(|e| panic!("cannot read {}: {e}", path.display()))
}

/// The pages that describe the current version.
fn pages() -> Vec<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut pages: Vec<_> = ["README.md", "CONTRIBUTING.md", "SECURITY.md", "TESTING.md"]
        .map(|name| root.join(name))
        .into();
    for directory in ["docs", "docs/security"] {
        let entries = std::fs::read_dir(root.join(directory)).expect("the directory exists");
        pages.extend(
            entries
                .map(|entry| entry.expect("a directory entry").path())
                .filter(|path| path.extension().is_some_and(|extension| extension == "md")),
        );
    }
    pages
}

/// The versions that follow `prefix` in `text`, such as `1.2.3` or `15–19`.
/// A range may be written with any dash, once or, as in badges, twice.
fn versions_after(text: &str, prefix: &str) -> Vec<String> {
    text.split(prefix)
        .skip(1)
        .filter(|rest| rest.starts_with(|c: char| c.is_ascii_digit()))
        .map(|rest| {
            let end = rest
                .find(|c: char| !(c.is_ascii_digit() || ".-–".contains(c)))
                .unwrap_or(rest.len());
            rest[..end]
                .replace('–', "-")
                .replace("--", "-")
                .trim_end_matches(['.', '-'])
                .to_string()
        })
        .collect()
}

/// Every version after one of the prefixes must be the expected one, on every
/// page, and there must be some.
fn assert_pages_say(prefixes: &[&str], expected: &str, is_relevant: impl Fn(&str) -> bool) {
    let mut count = 0;
    for page in pages() {
        let text = read(&page);
        for version in prefixes
            .iter()
            .flat_map(|prefix| versions_after(&text, prefix))
            .filter(|version| is_relevant(version))
        {
            assert_eq!(
                version,
                expected,
                "in {}, after {prefixes:?}",
                page.display()
            );
            count += 1;
        }
    }
    assert!(count > 0, "no page has a version after {prefixes:?}");
}

/// The text between quotes on the line of `Cargo.toml` that starts with `key`.
fn manifest_value(key: &str) -> String {
    let manifest = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"));
    let line = manifest
        .lines()
        .find(|line| line.split('=').next().is_some_and(|k| k.trim() == key))
        .unwrap_or_else(|| panic!("Cargo.toml has no {key}"));
    line.split('"').nth(1).expect("a quoted value").to_string()
}

#[test]
fn pages_name_the_oldest_supported_rust() {
    let expected = manifest_value("rust-version");
    assert_pages_say(&["Rust ", "Rust-"], &expected, |_| true);
}

#[test]
fn pages_name_the_pgrx_version() {
    let expected = manifest_value("pgrx");
    assert_pages_say(
        &["cargo-pgrx --version ", "cargo-pgrx ", "pgrx "],
        expected.trim_start_matches('='),
        |version| version.matches('.').count() == 2,
    );
}

#[test]
fn pages_name_the_supported_postgresql_versions() {
    let manifest = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"));
    let majors: Vec<u32> = manifest
        .lines()
        .filter_map(|line| line.strip_prefix("pg")?.split_once(' ')?.0.parse().ok())
        .collect();
    let (oldest, newest) = (
        majors.iter().min().expect("a pgNN feature"),
        majors.iter().max().expect("a pgNN feature"),
    );
    assert_pages_say(
        &["PostgreSQL ", "PostgreSQL-", "PostgreSQL versions ("],
        &format!("{oldest}-{newest}"),
        |version| version.contains('-'),
    );

    let form = Path::new(env!("CARGO_MANIFEST_DIR")).join(".github/ISSUE_TEMPLATE/bug_report.yml");
    let mut offered: Vec<u32> = versions_after(&read(&form), "- PostgreSQL ")
        .iter()
        .map(|version| version.parse().expect("a major version"))
        .collect();
    offered.sort_unstable();
    assert_eq!(offered, majors, "in {}", form.display());
}

#[test]
fn readme_does_not_name_a_release() {
    let readme = read(&Path::new(env!("CARGO_MANIFEST_DIR")).join("README.md"));
    assert!(
        !readme.contains(env!("CARGO_PKG_VERSION")) && !readme.contains("Latest"),
        "README.md names a release, which goes out of date; the badge shows it",
    );
}

#[test]
fn finds_versions() {
    let text = "Rust 1.70+, Rust code, PostgreSQL 15–19. PostgreSQL-15--19-blue, PostgreSQL 17.";
    assert_eq!(versions_after(text, "Rust "), ["1.70"]);
    assert_eq!(versions_after(text, "PostgreSQL "), ["15-19", "17"]);
    assert_eq!(versions_after(text, "PostgreSQL-"), ["15-19"]);
}
