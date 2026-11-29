//! Typographic characters to ASCII: curly quotes, dashes, ellipses, special
//! spaces, and invisible characters such as zero-width spaces.

use std::path::Path;

use crate::step::{ContentStep, FileTarget};

/// Options for ASCII normalisation
#[derive(Debug, Clone)]
pub struct AsciiOptions {
    /// File extensions to process; empty matches every file
    pub file_extensions: Vec<String>,
    /// Process directories recursively
    pub recursive: bool,
    /// Dry run mode (don't modify files)
    pub dry_run: bool,
}

impl Default for AsciiOptions {
    fn default() -> Self {
        AsciiOptions {
            // Prose only, as for emojis: in source code the character may sit
            // in a string literal on purpose.
            file_extensions: [".md", ".txt", ".rst", ".org"]
                .iter()
                .map(|s| s.to_string())
                .collect(),
            recursive: true,
            dry_run: false,
        }
    }
}

/// The ASCII replacement for `c`, or `None` to keep it.
///
/// Guillemets, primes in other scripts, and the joiners U+200C and U+200D are
/// kept: they carry meaning in some languages and in emoji sequences.
fn replacement(c: char) -> Option<&'static str> {
    Some(match c {
        '\u{2018}' | '\u{2019}' | '\u{201A}' | '\u{201B}' | '\u{2032}' => "'",
        '\u{201C}' | '\u{201D}' | '\u{201E}' | '\u{201F}' | '\u{2033}' => "\"",
        '\u{2010}' | '\u{2011}' | '\u{2012}' | '\u{2013}' | '\u{2212}' => "-",
        '\u{2014}' | '\u{2015}' => "--",
        '\u{2026}' => "...",
        '\u{00A0}' | '\u{2002}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => " ",
        // Zero-width space, word joiner, soft hyphen, and a byte-order mark
        // that is not at the start of the file.
        '\u{200B}' | '\u{2060}' | '\u{00AD}' | '\u{FEFF}' => "",
        _ => return None,
    })
}

/// Replaces typographic characters with ASCII equivalents
pub struct AsciiNormalizer {
    options: AsciiOptions,
}

impl AsciiNormalizer {
    /// Creates a normalizer with the given options
    pub fn new(options: AsciiOptions) -> Self {
        AsciiNormalizer { options }
    }

    /// Processes a directory or file. Returns (files_changed, characters_replaced).
    pub fn process(&self, path: &Path) -> crate::Result<(usize, usize)> {
        crate::step::process_path(self, path, self.options.recursive, self.options.dry_run)
    }
}

impl ContentStep for AsciiNormalizer {
    fn name(&self) -> &'static str {
        "ascii"
    }

    fn accepts(&self, file: &FileTarget) -> bool {
        crate::step::accepts_by_extension(
            file,
            &self.options.file_extensions,
            self.options.recursive,
        )
    }

    fn transform(&self, text: &str, _file: &FileTarget) -> Option<(String, usize)> {
        // A leading byte-order mark is an encoding marker, which `clean
        // --strip-bom` handles.
        let (bom, body) = match text.strip_prefix('\u{FEFF}') {
            Some(rest) => ("\u{FEFF}", rest),
            None => ("", text),
        };
        let mut out = String::with_capacity(text.len());
        out.push_str(bom);
        let mut count = 0;
        for c in body.chars() {
            match replacement(c) {
                Some(r) => {
                    out.push_str(r);
                    count += 1;
                }
                None => out.push(c),
            }
        }
        (count > 0).then_some((out, count))
    }

    fn describe(&self, units: usize, dry_run: bool) -> String {
        if dry_run {
            format!("Would replace {} character(s) in", units)
        } else {
            format!("Replaced {} character(s) in", units)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn apply(text: &str) -> String {
        let n = AsciiNormalizer::new(AsciiOptions::default());
        n.transform(text, &FileTarget::file(Path::new("a.md")))
            .map_or(text.to_string(), |(t, _)| t)
    }

    #[test]
    fn test_typography_becomes_ascii() {
        assert_eq!(
            apply("\u{201C}It\u{2019}s\u{201D} 1\u{2013}2 \u{2014} wait\u{2026}"),
            "\"It's\" 1-2 -- wait..."
        );
        assert_eq!(apply("a\u{00A0}b\u{202F}c"), "a b c");
        assert_eq!(apply("in\u{200B}visible\u{00AD}"), "invisible");
    }

    #[test]
    fn test_meaningful_characters_are_kept() {
        let kept = "\u{00AB}quote\u{00BB} \u{0915}\u{094D}\u{200D}\u{0937} caf\u{00E9}";
        assert_eq!(apply(kept), kept);
        assert_eq!(
            apply("\u{FEFF}a\u{FEFF}b"),
            "\u{FEFF}ab",
            "a leading BOM stays"
        );
    }

    #[test]
    fn test_count_and_no_change() {
        let n = AsciiNormalizer::new(AsciiOptions::default());
        let file = FileTarget::file(Path::new("a.md"));
        assert_eq!(n.transform("\u{2018}x\u{2019}", &file).unwrap().1, 2);
        assert!(n.transform("plain", &file).is_none());
    }
}
