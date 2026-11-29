//! File header management transformer

use regex::Regex;
use std::path::Path;

use crate::step::{ContentStep, FileTarget};

/// Options for header management
#[derive(Debug, Clone)]
pub struct HeaderOptions {
    /// The header text to insert. Unless `comment` is set, it includes its
    /// comment markers.
    pub text: String,
    /// If true, replace {year} in the header text with the current year
    pub update_year: bool,
    /// `text` is the body only: each file gets it in its own comment syntax,
    /// and files with no known syntax are skipped
    pub comment: bool,
    /// A regex. A comment block at the top of the file that matches it is
    /// replaced by the header, such as an old licence with another name
    pub replace_existing: Option<String>,
    /// File extensions to process; empty matches every file
    pub file_extensions: Vec<String>,
    /// Process directories recursively
    pub recursive: bool,
    /// Dry run mode (don't modify files)
    pub dry_run: bool,
}

impl Default for HeaderOptions {
    fn default() -> Self {
        HeaderOptions {
            text: String::new(),
            update_year: false,
            comment: false,
            replace_existing: None,
            file_extensions: vec![
                ".py", ".pyx", ".pxd", ".pxi", ".c", ".h", ".cpp", ".hpp", ".rs", ".go", ".java",
                ".js", ".ts", ".jsx", ".tsx",
            ]
            .iter()
            .map(|s| s.to_string())
            .collect(),
            recursive: true,
            dry_run: false,
        }
    }
}

const BOM: &str = "\u{FEFF}";

const PYTHON_EXTENSIONS: &[&str] = &[".py", ".pyx", ".pxd", ".pxi"];

/// A language's comment syntax.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommentStyle {
    /// Each line starts with the marker, as `//` and `#` do.
    Line(&'static str),
    /// The text sits between an opening and a closing marker.
    Block(&'static str, &'static str),
}

const COMMENT_STYLES: &[(CommentStyle, &[&str])] = &[
    (
        CommentStyle::Line("//"),
        &[
            "rs", "go", "java", "js", "mjs", "cjs", "ts", "jsx", "tsx", "c", "h", "cc", "cpp",
            "cxx", "hpp", "hh", "cs", "swift", "kt", "kts", "scala", "dart", "zig", "proto",
            "scss", "less",
        ],
    ),
    (
        CommentStyle::Line("#"),
        &[
            "py", "pyx", "pxd", "pxi", "sh", "bash", "zsh", "fish", "rb", "pl", "pm", "r", "yaml",
            "yml", "toml", "cmake", "mk", "ps1", "tf", "nix", "jl", "ex", "exs", "nim",
        ],
    ),
    (
        CommentStyle::Line("--"),
        &["sql", "lua", "hs", "elm", "ada"],
    ),
    (
        CommentStyle::Line(";;"),
        &["el", "lisp", "clj", "cljs", "scm"],
    ),
    (CommentStyle::Line("%"), &["tex", "erl"]),
    (CommentStyle::Block("/*", "*/"), &["css"]),
    (
        CommentStyle::Block("<!--", "-->"),
        &["html", "htm", "xml", "svg", "vue"],
    ),
];

impl CommentStyle {
    /// The comment syntax of `path`, from its name or extension.
    pub fn of(path: &Path) -> Option<CommentStyle> {
        let name = path.file_name()?.to_str()?;
        if matches!(
            name,
            "Makefile" | "makefile" | "GNUmakefile" | "Dockerfile" | "CMakeLists.txt"
        ) {
            return Some(CommentStyle::Line("#"));
        }
        let ext = path.extension()?.to_str()?.to_ascii_lowercase();
        COMMENT_STYLES
            .iter()
            .find(|(_, exts)| exts.contains(&ext.as_str()))
            .map(|(style, _)| *style)
    }

    /// Every style in the table.
    fn all() -> impl Iterator<Item = CommentStyle> {
        COMMENT_STYLES.iter().map(|(style, _)| *style)
    }

    /// `body` as a comment in this style. Blank lines get no trailing space.
    pub fn render(&self, body: &str) -> String {
        match *self {
            CommentStyle::Line(marker) => body
                .split('\n')
                .map(|line| {
                    if line.is_empty() {
                        marker.to_string()
                    } else {
                        format!("{} {}", marker, line)
                    }
                })
                .collect::<Vec<_>>()
                .join("\n"),
            CommentStyle::Block(open, close) if !body.contains('\n') => {
                format!("{} {} {}", open, body, close)
            }
            CommentStyle::Block("/*", close) => {
                let lines: Vec<String> = body
                    .split('\n')
                    .map(|l| {
                        if l.is_empty() {
                            " *".to_string()
                        } else {
                            format!(" * {}", l)
                        }
                    })
                    .collect();
                format!("/*\n{}\n {}", lines.join("\n"), close)
            }
            CommentStyle::Block(open, close) => format!("{}\n{}\n{}", open, body, close),
        }
    }

    /// The style a header written with its own markers uses, from its first line.
    fn infer(text: &str) -> Option<CommentStyle> {
        let first = text.lines().next()?.trim_start();
        for (open, close) in [("/*", "*/"), ("<!--", "-->")] {
            if first.starts_with(open) {
                return Some(CommentStyle::Block(open, close));
            }
        }
        CommentStyle::all()
            .filter_map(|s| match s {
                CommentStyle::Line(m) if first.starts_with(m) => Some(m),
                _ => None,
            })
            .max_by_key(|m| m.len())
            .map(CommentStyle::Line)
    }

    /// The end of the comment block that starts at `content[start..]`,
    /// excluding the final line terminator, or `None` if none starts there.
    fn block_end(&self, content: &str, start: usize) -> Option<usize> {
        let rest = &content[start..];
        match *self {
            CommentStyle::Line(marker) => {
                let mut end = None;
                let mut pos = start;
                for (line, terminator) in crate::lines::split_lines(rest) {
                    if !line.trim_start().starts_with(marker) {
                        break;
                    }
                    end = Some(pos + line.len());
                    pos += line.len() + terminator.len();
                }
                end
            }
            CommentStyle::Block(open, close) => {
                if !rest.starts_with(open) {
                    return None;
                }
                let close_at = rest[open.len()..].find(close)? + open.len() + close.len();
                // Through the end of the line the block closes on.
                let line_end = rest[close_at..]
                    .find(['\n', '\r'])
                    .map_or(rest.len(), |i| close_at + i);
                Some(start + line_end)
            }
        }
    }
}

/// A header as written in one comment style, and the pattern that finds it.
#[derive(Debug)]
struct Rendered {
    style: Option<CommentStyle>,
    text: String,
    /// Matches the header with any year and any line terminator.
    detector: Regex,
}

impl Rendered {
    fn new(style: Option<CommentStyle>, text: String) -> crate::Result<Self> {
        // Escape the header, then let any year and any line terminator vary,
        // so a header from a previous year or in a CRLF file is recognised.
        // `\d{2}` is a quantifier; escaping its braces matched a literal "{2}".
        let escaped = regex::escape(&text);
        let flexible = Regex::new(r"(?:19|20)\d{2}")
            .unwrap()
            .replace_all(&escaped, r"\d{4}")
            .replace('\n', r"(?:\r\n|\n|\r)");
        let detector = Regex::new(&flexible)
            .map_err(|e| anyhow::anyhow!("failed to compile header detection regex: {}", e))?;
        Ok(Rendered {
            style,
            text,
            detector,
        })
    }
}

/// File header manager: insert or update headers at the top of source files
pub struct HeaderManager {
    options: HeaderOptions,
    /// The header in each comment style, or once as written without `comment`.
    rendered: Vec<Rendered>,
    /// `replace_existing`, compiled
    replace_existing: Option<Regex>,
    /// A PEP 263 encoding declaration, which must stay on line 1 or 2
    coding_line: Regex,
}

impl HeaderManager {
    /// Creates a new header manager with the given options
    pub fn new(options: HeaderOptions) -> crate::Result<Self> {
        if !options.update_year && options.text.contains("{year}") {
            anyhow::bail!("header text contains {{year}}, which needs update_year (--update-year)");
        }
        let resolved = if options.update_year {
            let year = chrono::Utc::now().format("%Y").to_string();
            options.text.replace("{year}", &year)
        } else {
            options.text.clone()
        };

        let rendered = if resolved.is_empty() {
            Vec::new()
        } else if options.comment {
            CommentStyle::all()
                .map(|style| Rendered::new(Some(style), style.render(&resolved)))
                .collect::<crate::Result<_>>()?
        } else {
            vec![Rendered::new(CommentStyle::infer(&resolved), resolved)?]
        };
        let replace_existing = options
            .replace_existing
            .as_deref()
            .map(|re| {
                Regex::new(re).map_err(|e| anyhow::anyhow!("invalid replace_existing: {}", e))
            })
            .transpose()?;
        if replace_existing.is_some() && rendered.iter().any(|r| r.style.is_none()) {
            anyhow::bail!(
                "replace_existing needs to know where the old header ends: start the header \
                 text with a comment marker, or use comment mode (--comment)"
            );
        }

        Ok(HeaderManager {
            options,
            rendered,
            replace_existing,
            coding_line: Regex::new(r"^[ \t\f]*#.*?coding[:=][ \t]*[-_.a-zA-Z0-9]+")
                .expect("coding line pattern is a compile-time constant"),
        })
    }

    /// The header for `path`: its comment style's in comment mode.
    fn rendered_for(&self, path: &Path) -> Option<&Rendered> {
        if self.options.comment {
            let style = CommentStyle::of(path)?;
            self.rendered.iter().find(|r| r.style == Some(style))
        } else {
            self.rendered.first()
        }
    }

    /// Byte offset at which a header may legitimately begin: the start of the
    /// file, skipping what must stay first and any leading blank lines.
    fn header_zone(&self, content: &str, file: &FileTarget) -> usize {
        let pos = self.preamble_end(content, file);
        let rest = &content[pos..];
        let trimmed = rest.trim_start_matches(['\n', '\r', ' ', '\t']);
        pos + (rest.len() - trimmed.len())
    }

    /// Byte offset just past the lines that must stay first: a shebang, and
    /// in Python an encoding declaration, or 0.
    fn preamble_end(&self, content: &str, file: &FileTarget) -> usize {
        if crate::step::matches_extension(&file.path, PYTHON_EXTENSIONS) {
            let mut pos = 0;
            for (line, end) in crate::lines::split_lines(content).take(2) {
                pos += line.len() + end.len();
                if self.coding_line.is_match(line) {
                    return pos;
                }
            }
        }
        Self::shebang_end(content)
    }

    /// Byte offset just past a shebang line and its terminator, or 0. `#![` is
    /// a Rust inner attribute, not a shebang.
    fn shebang_end(content: &str) -> usize {
        if !content.starts_with("#!") || content.starts_with("#![") {
            return 0;
        }
        crate::lines::split_lines(content)
            .next()
            .map_or(content.len(), |(line, end)| line.len() + end.len())
    }

    /// Process a single file. Returns true if the file was modified (or would be in dry-run).
    pub fn process_file(&self, path: &Path) -> crate::Result<bool> {
        if !path.is_file() {
            return Ok(false);
        }
        Ok(crate::step::apply_one(self, &FileTarget::file(path), self.options.dry_run)? > 0)
    }

    /// Processes a directory or file. Returns (files_changed, files_changed).
    pub fn process(&self, path: &Path) -> crate::Result<(usize, usize)> {
        crate::step::process_path(self, path, self.options.recursive, self.options.dry_run)
    }
}

impl ContentStep for HeaderManager {
    fn name(&self) -> &'static str {
        "header"
    }

    fn accepts(&self, file: &FileTarget) -> bool {
        self.rendered_for(&file.path).is_some()
            && crate::step::accepts_by_extension(
                file,
                &self.options.file_extensions,
                self.options.recursive,
            )
    }

    fn transform(&self, text: &str, file: &FileTarget) -> Option<(String, usize)> {
        let rendered = self.rendered_for(&file.path)?;
        // A byte-order mark must stay the first thing in the file.
        let (bom, content) = match text.strip_prefix(BOM) {
            Some(rest) => (BOM, rest),
            None => ("", text),
        };
        // The header is written with the file's own terminator, so a CRLF
        // file does not gain LF lines.
        let newline = crate::lines::first_terminator(content);
        let header = rendered.text.replace('\n', newline);
        let replaced = |start: usize, end: usize| {
            let updated = format!("{}{}{}{}", bom, &content[..start], header, &content[end..]);
            (updated != text).then_some((updated, 1))
        };

        // Detection is anchored to the header zone, so a year-variant string
        // elsewhere in the body is not mistaken for this file's header.
        let zone = self.header_zone(content, file);
        if let Some(m) = rendered
            .detector
            .find_at(content, zone)
            .filter(|m| m.start() == zone)
            // The whole line must match: `Copyright 2026 A` is not a
            // header for `Copyright 2019 AB Corp`.
            .filter(|m| {
                header.ends_with(['\n', '\r'])
                    || content[m.end()..].is_empty()
                    || content[m.end()..].starts_with(['\n', '\r'])
            })
        {
            return replaced(m.start(), m.end());
        }

        if let (Some(re), Some(style)) = (&self.replace_existing, rendered.style) {
            if let Some(end) = style.block_end(content, zone) {
                if re.is_match(&content[zone..end]) {
                    return replaced(zone, end);
                }
            }
        }

        // Insert after a shebang line, if there is one.
        let (prefix, rest) = content.split_at(self.preamble_end(content, file));
        let prefix_newline = if !prefix.is_empty() && !prefix.ends_with(['\n', '\r']) {
            newline
        } else {
            ""
        };
        let updated = format!(
            "{}{}{}{}{}{}{}",
            bom, prefix, prefix_newline, header, newline, newline, rest
        );
        Some((updated, 1))
    }

    fn describe(&self, _units: usize, dry_run: bool) -> String {
        if dry_run {
            "Would update header in".to_string()
        } else {
            "Updated header in".to_string()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn test_insert_header() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.rs");
        fs::write(&file, "fn main() {}\n").unwrap();

        let options = HeaderOptions {
            text: "// Copyright 2025 TestCorp".to_string(),
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        let (files, _) = manager.process(&file).unwrap();

        assert_eq!(files, 1);

        let content = fs::read_to_string(&file).unwrap();
        assert!(content.starts_with("// Copyright 2025 TestCorp\n\n"));
        assert!(content.contains("fn main() {}"));
    }

    #[test]
    fn test_header_already_present() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.rs");
        let original = "// Copyright 2025 TestCorp\n\nfn main() {}\n";
        fs::write(&file, original).unwrap();

        let options = HeaderOptions {
            text: "// Copyright 2025 TestCorp".to_string(),
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        let (files, _) = manager.process(&file).unwrap();

        assert_eq!(files, 0);

        let content = fs::read_to_string(&file).unwrap();
        assert_eq!(content, original);
    }

    /// An existing header carrying a different year must be *replaced*, not
    /// shadowed by a second header inserted above it. Asserting only
    /// `starts_with` is not enough: that passes when the old header is
    /// duplicated below the new one, which is exactly what used to happen.
    #[test]
    fn test_update_year_in_header() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.rs");
        fs::write(&file, "// Copyright 2020 TestCorp\n\nfn main() {}\n").unwrap();

        let current_year = chrono::Utc::now().format("%Y").to_string();
        let header = format!("// Copyright {} TestCorp", current_year);
        let options = HeaderOptions {
            text: header.clone(),
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        let (files, _) = manager.process(&file).unwrap();

        assert_eq!(files, 1);

        let content = fs::read_to_string(&file).unwrap();
        assert_eq!(
            content,
            format!("{}\n\nfn main() {{}}\n", header),
            "the old header should have been replaced in place"
        );
        assert!(
            !content.contains("2020"),
            "the superseded year is still present -- the header was duplicated"
        );
        assert_eq!(
            content.matches("TestCorp").count(),
            1,
            "the file gained a second header instead of having one updated"
        );
    }

    /// The `{year}` template plus `--update-year` must be idempotent across
    /// years: running it in successive years leaves exactly one header.
    #[test]
    fn test_update_year_is_idempotent_across_years() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.rs");
        // Simulates a header written in a previous year.
        fs::write(&file, "// Copyright 1999 TestCorp\n\nfn main() {}\n").unwrap();

        let options = HeaderOptions {
            text: "// Copyright {year} TestCorp".to_string(),
            update_year: true,
            ..Default::default()
        };

        // First run updates 1999 -> current year.
        let manager = HeaderManager::new(options.clone()).unwrap();
        assert!(manager.process_file(&file).unwrap());

        // Second run is a no-op: the header already carries the current year.
        let manager = HeaderManager::new(options).unwrap();
        assert!(
            !manager.process_file(&file).unwrap(),
            "a second run in the same year should change nothing"
        );

        let content = fs::read_to_string(&file).unwrap();
        let year = chrono::Utc::now().format("%Y").to_string();
        assert_eq!(
            content,
            format!("// Copyright {} TestCorp\n\nfn main() {{}}\n", year)
        );
        assert_eq!(content.matches("Copyright").count(), 1);
    }

    /// A year-variant header buried in the body of a file (a test fixture, a
    /// vendored blob) must not be mistaken for the file's own header.
    #[test]
    fn test_header_detection_is_anchored_to_top_of_file() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.rs");
        let body = "fn main() {}\n\nconst FIXTURE: &str = \"// Copyright 2020 TestCorp\";\n";
        fs::write(&file, body).unwrap();

        let header = "// Copyright 2026 TestCorp".to_string();
        let options = HeaderOptions {
            text: header.clone(),
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        manager.process_file(&file).unwrap();

        let content = fs::read_to_string(&file).unwrap();
        assert!(
            content.starts_with(&header),
            "the header should have been inserted at the top"
        );
        assert!(
            content.contains("// Copyright 2020 TestCorp\";"),
            "the mid-file fixture string was rewritten"
        );
    }

    #[test]
    fn test_preserve_shebang() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.py");
        fs::write(&file, "#!/usr/bin/env python\nprint('hello')\n").unwrap();

        let options = HeaderOptions {
            text: "# Copyright 2025 TestCorp".to_string(),
            file_extensions: vec![".py".to_string()],
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        manager.process(&file).unwrap();

        let content = fs::read_to_string(&file).unwrap();
        assert!(content.starts_with("#!/usr/bin/env python\n"));
        assert!(content.contains("# Copyright 2025 TestCorp"));
        assert!(content.contains("print('hello')"));
    }

    #[test]
    fn test_dry_run() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.rs");
        let original = "fn main() {}\n";
        fs::write(&file, original).unwrap();

        let options = HeaderOptions {
            text: "// License Header".to_string(),
            dry_run: true,
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        let (files, _) = manager.process(&file).unwrap();

        assert_eq!(files, 1);
        let content = fs::read_to_string(&file).unwrap();
        assert_eq!(content, original);
    }

    #[test]
    fn test_empty_header() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.rs");
        fs::write(&file, "fn main() {}\n").unwrap();

        let options = HeaderOptions {
            text: String::new(),
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        let (files, _) = manager.process(&file).unwrap();

        assert_eq!(files, 0);
    }

    #[test]
    fn test_year_template_substitution() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.rs");
        fs::write(&file, "fn main() {}\n").unwrap();

        let options = HeaderOptions {
            text: "// Copyright {year} TestCorp".to_string(),
            update_year: true,
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        manager.process(&file).unwrap();

        let current_year = chrono::Utc::now().format("%Y").to_string();
        let content = fs::read_to_string(&file).unwrap();
        assert!(content.contains(&format!("Copyright {} TestCorp", current_year)));
    }

    #[test]
    fn test_recursive_processing() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let sub = dir.join("sub");
        fs::create_dir_all(&sub).unwrap();

        let f1 = dir.join("a.rs");
        let f2 = sub.join("b.rs");
        fs::write(&f1, "fn a() {}\n").unwrap();
        fs::write(&f2, "fn b() {}\n").unwrap();

        let options = HeaderOptions {
            text: "// Header".to_string(),
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        let (files, _) = manager.process(&dir).unwrap();

        assert_eq!(files, 2);
    }

    #[test]
    fn test_multiline_header() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        let file = dir.join("test.rs");
        fs::write(&file, "fn main() {}\n").unwrap();

        let options = HeaderOptions {
            text: "// Copyright 2025 TestCorp\n// Licensed under MIT\n// All rights reserved"
                .to_string(),
            ..Default::default()
        };
        let manager = HeaderManager::new(options).unwrap();
        manager.process(&file).unwrap();

        let content = fs::read_to_string(&file).unwrap();
        assert!(content.starts_with(
            "// Copyright 2025 TestCorp\n// Licensed under MIT\n// All rights reserved\n\n"
        ));
    }

    fn apply(text: &str, header: &str) -> String {
        let manager = HeaderManager::new(HeaderOptions {
            text: header.to_string(),
            ..Default::default()
        })
        .unwrap();
        let target = FileTarget::file(Path::new("x.rs"));
        manager
            .transform(text, &target)
            .map(|(s, _)| s)
            .unwrap_or_else(|| text.to_string())
    }

    /// Inserting before a BOM moved it mid-file, where compilers reject it.
    #[test]
    fn test_header_goes_after_byte_order_mark() {
        let out = apply("\u{FEFF}int x;\n", "// H");
        assert_eq!(out, "\u{FEFF}// H\n\nint x;\n");
        assert_eq!(apply(&out, "// H"), out, "a second run must change nothing");
    }

    /// A CRLF file used to gain LF separators, leaving mixed line endings.
    #[test]
    fn test_header_uses_file_line_terminator() {
        let out = apply("int x;\r\nint y;\r\n", "// A\n// B");
        assert_eq!(out, "// A\r\n// B\r\n\r\nint x;\r\nint y;\r\n");
        assert_eq!(
            apply(&out, "// A\n// B"),
            out,
            "a second run must change nothing"
        );
    }

    #[test]
    fn test_shebang_without_trailing_newline() {
        assert_eq!(apply("#!/bin/sh", "# H"), "#!/bin/sh\n# H\n\n");
    }

    fn manager(text: &str) -> HeaderManager {
        HeaderManager::new(HeaderOptions {
            text: text.to_string(),
            ..Default::default()
        })
        .unwrap()
    }

    #[test]
    fn test_header_must_match_whole_line() {
        let m = manager("# Copyright 2026 A");
        let file = FileTarget::file(Path::new("a.py"));
        let text = "# Copyright 2019 AB Corp\nx = 1\n";
        let (out, _) = m.transform(text, &file).unwrap();
        assert_eq!(out, format!("# Copyright 2026 A\n\n{}", text));
    }

    #[test]
    fn test_shebang_in_cr_file() {
        let m = manager("# H");
        let file = FileTarget::file(Path::new("a.py"));
        let (out, _) = m.transform("#!/bin/sh\rx\r", &file).unwrap();
        assert_eq!(out, "#!/bin/sh\r# H\r\rx\r");
        assert!(m.transform(&out, &file).is_none());
    }

    fn insert(text: &str, name: &str, input: &str) -> String {
        let manager = HeaderManager::new(HeaderOptions {
            text: text.to_string(),
            ..Default::default()
        })
        .unwrap();
        let target = FileTarget::file(Path::new(name));
        manager.transform(input, &target).unwrap().0
    }

    #[test]
    fn test_rust_inner_attribute_is_not_a_shebang() {
        assert_eq!(
            insert("// (c) X", "a.rs", "#![allow(dead_code)]\nfn main() {}\n"),
            "// (c) X\n\n#![allow(dead_code)]\nfn main() {}\n"
        );
    }

    #[test]
    fn test_python_coding_line_stays_on_line_one_or_two() {
        assert_eq!(
            insert("# one\n# two", "a.py", "# -*- coding: latin-1 -*-\nx = 1\n"),
            "# -*- coding: latin-1 -*-\n# one\n# two\n\nx = 1\n"
        );
        assert_eq!(
            insert("# one", "a.py", "#!/bin/sh\n# coding=utf-8\nx = 1\n"),
            "#!/bin/sh\n# coding=utf-8\n# one\n\nx = 1\n"
        );
        // Not Python, and not on line 1 or 2.
        assert_eq!(
            insert("// one", "a.c", "# coding: x\n"),
            "// one\n\n# coding: x\n"
        );
        assert_eq!(
            insert("# one", "a.py", "a = 1\nb = 2\n# coding: x\n"),
            "# one\n\na = 1\nb = 2\n# coding: x\n"
        );
    }

    #[test]
    fn test_coding_line_header_is_idempotent() {
        let once = insert("# one", "a.py", "# coding: utf-8\nx = 1\n");
        let manager = HeaderManager::new(HeaderOptions {
            text: "# one".to_string(),
            ..Default::default()
        })
        .unwrap();
        assert!(manager
            .transform(&once, &FileTarget::file(Path::new("a.py")))
            .is_none());
    }

    #[test]
    fn test_year_placeholder_requires_update_year() {
        let result = HeaderManager::new(HeaderOptions {
            text: "// (c) {year} X".to_string(),
            ..Default::default()
        });
        assert!(result.is_err());
    }

    fn apply_with(options: HeaderOptions, name: &str, text: &str) -> Option<String> {
        let manager = HeaderManager::new(options).unwrap();
        let file = FileTarget::file(Path::new(name));
        if !manager.accepts(&file) {
            return None;
        }
        Some(
            manager
                .transform(text, &file)
                .map_or(text.to_string(), |(t, _)| t),
        )
    }

    fn comment_mode(text: &str) -> HeaderOptions {
        HeaderOptions {
            text: text.to_string(),
            comment: true,
            file_extensions: Vec::new(),
            ..Default::default()
        }
    }

    #[test]
    fn test_comment_mode_uses_each_files_syntax() {
        let o = || comment_mode("Copyright X\n\nMIT");
        assert_eq!(
            apply_with(o(), "a.rs", "fn a() {}\n").unwrap(),
            "// Copyright X\n//\n// MIT\n\nfn a() {}\n"
        );
        assert_eq!(
            apply_with(o(), "Makefile", "all:\n").unwrap(),
            "# Copyright X\n#\n# MIT\n\nall:\n"
        );
        assert_eq!(
            apply_with(o(), "a.css", "a {}\n").unwrap(),
            "/*\n * Copyright X\n *\n * MIT\n */\n\na {}\n"
        );
        assert_eq!(
            apply_with(comment_mode("X"), "a.html", "<p>\n").unwrap(),
            "<!-- X -->\n\n<p>\n"
        );
        assert_eq!(
            apply_with(o(), "a.unknown", "x\n"),
            None,
            "unknown syntax is skipped"
        );
    }

    #[test]
    fn test_comment_mode_is_idempotent_and_updates_years() {
        let o = || HeaderOptions {
            update_year: true,
            ..comment_mode("Copyright {year} X")
        };
        let year = chrono::Utc::now().format("%Y").to_string();
        let once = apply_with(o(), "a.py", "# Copyright 2001 X\nx = 1\n").unwrap();
        assert_eq!(once, format!("# Copyright {year} X\nx = 1\n"));
        assert_eq!(apply_with(o(), "a.py", &once).unwrap(), once);
    }

    #[test]
    fn test_replace_existing_swaps_a_matching_comment_block() {
        let o = |re: &str| HeaderOptions {
            replace_existing: Some(re.to_string()),
            ..comment_mode("Copyright New Co")
        };
        let old = "// Copyright Old Co\n// All rights reserved.\n\nfn a() {}\n";
        assert_eq!(
            apply_with(o("Copyright"), "a.rs", old).unwrap(),
            "// Copyright New Co\n\nfn a() {}\n"
        );
        // A leading comment that does not match is kept, and the header added.
        assert_eq!(
            apply_with(o("Copyright"), "a.rs", "// helper\nfn a() {}\n").unwrap(),
            "// Copyright New Co\n\n// helper\nfn a() {}\n"
        );
        let css = "/* Copyright Old\n   more */\na {}\n";
        assert_eq!(
            apply_with(o("Old"), "a.css", css).unwrap(),
            "/* Copyright New Co */\na {}\n"
        );
        // Markers in the text say where a plain header's block ends.
        let plain = HeaderOptions {
            text: "# (c) New".to_string(),
            replace_existing: Some("Old".to_string()),
            file_extensions: Vec::new(),
            ..Default::default()
        };
        assert_eq!(
            apply_with(plain, "a.py", "# (c) Old\nx\n").unwrap(),
            "# (c) New\nx\n"
        );
        let unmarked = HeaderOptions {
            text: "(c) New".to_string(),
            replace_existing: Some("Old".to_string()),
            ..Default::default()
        };
        assert!(HeaderManager::new(unmarked).is_err());
    }
}
