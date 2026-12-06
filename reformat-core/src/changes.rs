//! Change tracking for refactoring operations
//!
//! This module provides types for recording changes made during refactoring
//! operations like file grouping, enabling subsequent reference fixing.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Renders `path` with `/` separators. Recorded paths are written into source
/// files as references, where a Windows `\` separator is wrong.
pub(crate) fn to_slash(path: impl AsRef<Path>) -> String {
    let s = path.as_ref().to_string_lossy();
    // Outside Windows, `\` is a legal filename character, not a separator.
    if cfg!(windows) {
        s.replace('\\', "/")
    } else {
        s.into_owned()
    }
}

/// A single change record from a refactoring operation
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Change {
    /// A directory was created
    DirectoryCreated {
        /// Path to the created directory (relative to base_dir)
        path: String,
    },
    /// A file was moved (and optionally renamed)
    FileMoved {
        /// Original path (relative to base_dir)
        from: String,
        /// New path (relative to base_dir)
        to: String,
    },
    /// A directory was renamed, with everything in it. Reference scanning
    /// ignores it: a bare directory name such as `utils` is an ordinary word.
    DirectoryRenamed {
        /// Original path (relative to base_dir)
        from: String,
        /// New path (relative to base_dir)
        to: String,
    },
    /// A file was renamed in place
    FileRenamed {
        /// Original filename
        from: String,
        /// New filename
        to: String,
        /// Directory containing the file
        directory: String,
    },
}

/// Record of all changes from a refactoring operation
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ChangeRecord {
    /// Name of the operation (e.g., "group", "rename_files")
    pub operation: String,
    /// ISO 8601 timestamp of when the operation occurred
    pub timestamp: String,
    /// Base directory where the operation was performed (absolute path)
    pub base_dir: String,
    /// Options used for the operation (operation-specific)
    #[serde(skip_serializing_if = "Option::is_none")]
    pub options: Option<serde_json::Value>,
    /// List of changes made
    pub changes: Vec<Change>,
}

impl ChangeRecord {
    /// Creates a new change record
    pub fn new(operation: &str, base_dir: &Path) -> Self {
        let timestamp = chrono::Utc::now().to_rfc3339();
        ChangeRecord {
            operation: operation.to_string(),
            timestamp,
            base_dir: base_dir.to_string_lossy().to_string(),
            options: None,
            changes: Vec::new(),
        }
    }

    /// Sets the options for this operation
    pub fn with_options<T: Serialize>(mut self, options: &T) -> Self {
        self.options = serde_json::to_value(options).ok();
        self
    }

    /// Adds a directory creation change, stored with `/` separators
    pub fn add_directory_created(&mut self, path: impl AsRef<Path>) {
        self.changes.push(Change::DirectoryCreated {
            path: to_slash(path),
        });
    }

    /// Adds a file move change, stored with `/` separators
    pub fn add_file_moved(&mut self, from: impl AsRef<Path>, to: impl AsRef<Path>) {
        self.changes.push(Change::FileMoved {
            from: to_slash(from),
            to: to_slash(to),
        });
    }

    /// Adds a directory rename change, stored with `/` separators
    pub fn add_directory_renamed(&mut self, from: impl AsRef<Path>, to: impl AsRef<Path>) {
        self.changes.push(Change::DirectoryRenamed {
            from: to_slash(from),
            to: to_slash(to),
        });
    }

    /// Records a move of `from` to `to`, given as paths on disk. Each is
    /// stored relative to `base_dir`, or absolute when outside it.
    pub fn add_move(&mut self, from: &Path, to: &Path, is_dir: bool) {
        let (from, to) = (self.relative(from), self.relative(to));
        if is_dir {
            self.add_directory_renamed(from, to);
        } else {
            self.add_file_moved(from, to);
        }
    }

    /// Appends the changes of `other`, rebased from its `base_dir` to this
    /// record's, so one record can hold the moves of several steps.
    pub fn extend_rebased(&mut self, other: &ChangeRecord) {
        let other_base = Path::new(&other.base_dir);
        let rebase = |p: &str| to_slash(self.relative(&other_base.join(p)));
        let rebased: Vec<Change> = other
            .changes
            .iter()
            .map(|change| match change {
                Change::DirectoryCreated { path } => {
                    Change::DirectoryCreated { path: rebase(path) }
                }
                Change::FileMoved { from, to } => Change::FileMoved {
                    from: rebase(from),
                    to: rebase(to),
                },
                Change::DirectoryRenamed { from, to } => Change::DirectoryRenamed {
                    from: rebase(from),
                    to: rebase(to),
                },
                Change::FileRenamed {
                    from,
                    to,
                    directory,
                } => Change::FileRenamed {
                    from: from.clone(),
                    to: to.clone(),
                    directory: rebase(directory),
                },
            })
            .collect();
        self.changes.extend(rebased);
    }

    /// `path` made absolute, then relative to `base_dir` if it is inside it.
    fn relative(&self, path: &Path) -> std::path::PathBuf {
        let absolute = std::path::absolute(path).unwrap_or_else(|_| path.to_path_buf());
        match absolute.strip_prefix(&self.base_dir) {
            Ok(rel) if !rel.as_os_str().is_empty() => rel.to_path_buf(),
            _ => absolute,
        }
    }

    /// Adds a file rename change, stored with `/` separators
    pub fn add_file_renamed(
        &mut self,
        from: impl AsRef<Path>,
        to: impl AsRef<Path>,
        directory: impl AsRef<Path>,
    ) {
        self.changes.push(Change::FileRenamed {
            from: to_slash(from),
            to: to_slash(to),
            directory: to_slash(directory),
        });
    }

    /// Returns true if there are no changes recorded
    pub fn is_empty(&self) -> bool {
        self.changes.is_empty()
    }

    /// Returns the number of changes
    pub fn len(&self) -> usize {
        self.changes.len()
    }

    /// Returns only the file move changes
    pub fn file_moves(&self) -> Vec<(&str, &str)> {
        self.changes
            .iter()
            .filter_map(|c| match c {
                Change::FileMoved { from, to } => Some((from.as_str(), to.as_str())),
                _ => None,
            })
            .collect()
    }

    /// Returns the directory renames
    pub fn directory_renames(&self) -> Vec<(&str, &str)> {
        self.changes
            .iter()
            .filter_map(|c| match c {
                Change::DirectoryRenamed { from, to } => Some((from.as_str(), to.as_str())),
                _ => None,
            })
            .collect()
    }

    /// Writes the change record to a JSON file
    pub fn write_to_file(&self, path: &Path) -> crate::Result<()> {
        let json = serde_json::to_string_pretty(self)?;
        fs::write(path, json)?;
        Ok(())
    }

    /// Reads a change record from a JSON file
    pub fn read_from_file(path: &Path) -> crate::Result<Self> {
        let json = fs::read_to_string(path)?;
        let record: ChangeRecord = serde_json::from_str(&json)?;
        Ok(record)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_change_record_creation() {
        let record = ChangeRecord::new("group", Path::new("/tmp/test"));
        assert_eq!(record.operation, "group");
        assert!(record.changes.is_empty());
    }

    #[test]
    fn test_add_changes() {
        let mut record = ChangeRecord::new("group", Path::new("/tmp/test"));
        record.add_directory_created("wbs");
        record.add_file_moved("wbs_create.tmpl", "wbs/create.tmpl");

        assert_eq!(record.len(), 2);
        assert!(!record.is_empty());
    }

    #[test]
    fn test_file_moves() {
        let mut record = ChangeRecord::new("group", Path::new("/tmp/test"));
        record.add_directory_created("wbs");
        record.add_file_moved("wbs_create.tmpl", "wbs/create.tmpl");
        record.add_file_moved("wbs_delete.tmpl", "wbs/delete.tmpl");

        let moves = record.file_moves();
        assert_eq!(moves.len(), 2);
        assert_eq!(moves[0], ("wbs_create.tmpl", "wbs/create.tmpl"));
    }

    #[test]
    fn test_recorded_paths_use_forward_slashes() {
        let mut record = ChangeRecord::new("group", Path::new("/tmp/test"));
        record.add_file_moved(
            Path::new("t").join("wbs_a.tmpl"),
            Path::new("wbs").join("a.tmpl"),
        );
        assert_eq!(record.file_moves()[0], ("t/wbs_a.tmpl", "wbs/a.tmpl"));
    }

    #[test]
    fn test_to_slash() {
        assert_eq!(to_slash("/abs/wbs/a.tmpl"), "/abs/wbs/a.tmpl");
        let expected = if cfg!(windows) {
            "wbs/a.tmpl"
        } else {
            "wbs\\a.tmpl"
        };
        assert_eq!(to_slash("wbs\\a.tmpl"), expected);
    }

    #[test]
    fn test_serialization() {
        let mut record = ChangeRecord::new("group", Path::new("/tmp/test"));
        record.add_directory_created("wbs");
        record.add_file_moved("wbs_create.tmpl", "wbs/create.tmpl");

        let json = serde_json::to_string_pretty(&record).unwrap();
        assert!(json.contains("\"operation\": \"group\""));
        assert!(json.contains("\"type\": \"directory_created\""));
        assert!(json.contains("\"type\": \"file_moved\""));
    }

    #[test]
    fn test_write_and_read() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        let _ = fs::create_dir_all(&test_dir);
        let file_path = test_dir.join("changes.json");

        let mut record = ChangeRecord::new("group", Path::new("/tmp/test"));
        record.add_file_moved("old.txt", "new/old.txt");
        record.write_to_file(&file_path).unwrap();

        let loaded = ChangeRecord::read_from_file(&file_path).unwrap();
        assert_eq!(loaded.operation, "group");
        assert_eq!(loaded.len(), 1);
    }

    #[test]
    fn test_moves_are_relative_to_base_and_rebased() {
        let tmp = tempfile::tempdir().unwrap();
        let base = tmp.path();
        let mut record = ChangeRecord::new("p", base);
        record.add_move(&base.join("src/A.txt"), &base.join("src/a.txt"), false);
        record.add_move(&base.join("Dir"), &base.join("dir"), true);
        // A real absolute path: `/elsewhere` has no drive letter on Windows.
        let elsewhere = tempfile::tempdir().unwrap();
        let (x, y) = (elsewhere.path().join("x"), elsewhere.path().join("y"));
        record.add_move(&x, &y, false);

        let mut group = ChangeRecord::new("group", &base.join("t"));
        group.add_directory_created("x");
        group.add_file_moved("x_1.txt", "x/x_1.txt");
        record.extend_rebased(&group);

        assert_eq!(
            record.file_moves(),
            [
                ("src/A.txt", "src/a.txt"),
                (to_slash(&x).as_str(), to_slash(&y).as_str()),
                ("t/x_1.txt", "t/x/x_1.txt")
            ]
        );
        assert_eq!(record.directory_renames(), [("Dir", "dir")]);
        assert!(matches!(&record.changes[3], Change::DirectoryCreated { path } if path == "t/x"));
    }
}
