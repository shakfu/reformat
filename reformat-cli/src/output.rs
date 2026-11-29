//! Machine-readable run reports: `--format json` and `--format github`.

use std::path::{Component, Path, PathBuf};

use reformat_core::{Change, ChangeRecord};
use serde_json::json;

/// How a run reports its result on stdout.
#[derive(clap::ValueEnum, Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Format {
    /// Log lines only
    #[default]
    Text,
    /// One JSON document
    Json,
    /// GitHub Actions workflow commands, one per file
    Github,
}

/// One file a content step changed, or would change.
#[derive(Debug, Clone)]
pub struct Changed {
    pub path: PathBuf,
    /// The steps that changed it, with their change counts.
    pub steps: Vec<(String, usize)>,
    /// First line that differs, 1-based.
    pub line: usize,
}

/// The 1-based number of the first line that differs between `a` and `b`.
pub fn first_changed_line(a: &[u8], b: &[u8]) -> usize {
    let common = a.iter().zip(b).take_while(|(x, y)| x == y).count();
    1 + a[..common].iter().filter(|&&c| c == b'\n').count()
}

/// `path` without `./` components, with `/` separators, as GitHub expects.
fn display(path: &Path) -> String {
    let cleaned: PathBuf = path
        .components()
        .filter(|c| !matches!(c, Component::CurDir))
        .collect();
    cleaned.to_string_lossy().replace('\\', "/")
}

/// `(from, to)` for each move in `record`, resolved against its base.
fn moves(record: &ChangeRecord) -> Vec<(String, String)> {
    let base = Path::new(&record.base_dir);
    let rel = |p: &str| {
        let path = base.join(p);
        display(
            path.strip_prefix(std::env::current_dir().unwrap_or_default())
                .unwrap_or(&path),
        )
    };
    record
        .changes
        .iter()
        .filter_map(|c| match c {
            Change::FileMoved { from, to } | Change::DirectoryRenamed { from, to } => {
                Some((rel(from), rel(to)))
            }
            _ => None,
        })
        .collect()
}

/// The report in `format`, or `None` for text.
pub fn render(
    format: Format,
    wrote: bool,
    changed: &[Changed],
    record: &ChangeRecord,
    errors: &[String],
    examined: usize,
) -> Option<String> {
    match format {
        Format::Text => None,
        Format::Json => {
            let doc = json!({
                "dry_run": !wrote,
                "examined": examined,
                "changed": changed.iter().map(|c| json!({
                    "path": display(&c.path),
                    "line": c.line,
                    "steps": c.steps.iter().map(|(k, n)| (k.clone(), json!(n))).collect::<serde_json::Map<_, _>>(),
                })).collect::<Vec<_>>(),
                "moved": moves(record).into_iter().map(|(from, to)| json!({
                    "from": from, "to": to,
                })).collect::<Vec<_>>(),
                "errors": errors,
            });
            Some(format!("{}\n", serde_json::to_string_pretty(&doc).ok()?))
        }
        Format::Github => {
            let verb = if wrote { "changed" } else { "would change" };
            let mut out = String::new();
            for c in changed {
                let steps: Vec<&str> = c.steps.iter().map(|(name, _)| name.as_str()).collect();
                out.push_str(&format!(
                    "::warning file={},line={}::{}\n",
                    property(&display(&c.path)),
                    c.line,
                    data(&format!("reformat {} {} this file", steps.join(", "), verb))
                ));
            }
            let verb = if wrote {
                "renamed to"
            } else {
                "would be renamed to"
            };
            for (from, to) in moves(record) {
                out.push_str(&format!(
                    "::warning file={}::{}\n",
                    property(&from),
                    data(&format!("reformat: {} {}", verb, to))
                ));
            }
            for e in errors {
                out.push_str(&format!("::error::{}\n", data(e)));
            }
            Some(out)
        }
    }
}

/// Escapes a workflow command message.
fn data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// Escapes a workflow command property value.
fn property(s: &str) -> String {
    data(s).replace(':', "%3A").replace(',', "%2C")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_first_changed_line() {
        assert_eq!(first_changed_line(b"a\nb\nc\n", b"a\nb\nC\n"), 3);
        assert_eq!(first_changed_line(b"a \n", b"a\n"), 1);
        assert_eq!(first_changed_line(b"a\n", b"a\nb\n"), 2);
    }

    #[test]
    fn test_github_escaping() {
        let changed = [Changed {
            path: PathBuf::from("./a,b:c.rs"),
            steps: vec![("clean".into(), 1)],
            line: 4,
        }];
        let record = ChangeRecord::new("x", Path::new("/"));
        let errors = ["x: 100%\nfailed".to_string()];
        let out = render(Format::Github, false, &changed, &record, &errors, 1).unwrap();
        assert_eq!(
            out,
            "::warning file=a%2Cb%3Ac.rs,line=4::reformat clean would change this file\n\
             ::error::x: 100%25%0Afailed\n"
        );
    }
}
