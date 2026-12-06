//! File renaming transformer

use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

/// Case transformation options
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum CaseTransform {
    /// Convert to lowercase
    Lowercase,
    /// Convert to UPPERCASE
    Uppercase,
    /// Capitalize first letter only
    Capitalize,
    /// No case transformation
    None,
}

/// Space replacement options
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum SpaceReplace {
    /// Replace spaces with underscores
    Underscore,
    /// Replace spaces with hyphens
    Hyphen,
    /// No space replacement
    None,
}

/// Timestamp format options
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum TimestampFormat {
    /// YYYYMMDD format (e.g., 20250915)
    Long,
    /// YYMMDD format (e.g., 250915)
    Short,
    /// No timestamp
    None,
}

/// Options for file renaming
#[derive(Debug, Clone)]
pub struct RenameOptions {
    /// Case transformation to apply
    pub case_transform: CaseTransform,
    /// Space replacement to apply
    pub space_replace: SpaceReplace,
    /// Prefix to add
    pub add_prefix: Option<String>,
    /// Prefix to remove
    pub remove_prefix: Option<String>,
    /// Suffix to add (before extension)
    pub add_suffix: Option<String>,
    /// Suffix to remove (before extension)
    pub remove_suffix: Option<String>,
    /// Replace prefix (old, new)
    pub replace_prefix: Option<(String, String)>,
    /// Replace suffix (old, new)
    pub replace_suffix: Option<(String, String)>,
    /// Timestamp format for prefix (based on file creation time)
    pub timestamp_format: TimestampFormat,
    /// Process directories recursively
    pub recursive: bool,
    /// Dry run mode (don't rename files)
    pub dry_run: bool,
    /// Include symbolic links in processing
    pub include_symlinks: bool,
    /// A regex and its replacement, applied to the whole name before the
    /// other transforms. `$1` refers to a capture group
    pub regex: Option<(regex::Regex, String)>,
    /// Rename directories as well as files
    pub dirs: bool,
}

impl Default for RenameOptions {
    fn default() -> Self {
        RenameOptions {
            case_transform: CaseTransform::None,
            space_replace: SpaceReplace::None,
            add_prefix: None,
            remove_prefix: None,
            add_suffix: None,
            remove_suffix: None,
            replace_prefix: None,
            replace_suffix: None,
            timestamp_format: TimestampFormat::None,
            recursive: true,
            dry_run: false,
            include_symlinks: false,
            regex: None,
            dirs: false,
        }
    }
}

impl RenameOptions {
    /// Compiles `find` for [`RenameOptions::regex`], rejecting a replacement
    /// that refers to a group `find` lacks.
    pub fn compile_regex(find: &str, replace: &str) -> crate::Result<(regex::Regex, String)> {
        let re = regex::Regex::new(find)?;
        crate::replace::check_group_refs(&re, find, replace)?;
        Ok((re, replace.to_string()))
    }
}

/// The names in each directory a rename run has touched, by lowercase name,
/// as they stand after the renames so far. Two names that differ only in
/// case are one entry on macOS and Windows.
#[derive(Default)]
struct CaseIndex(HashMap<PathBuf, HashMap<String, Vec<String>>>);

impl CaseIndex {
    fn names(&mut self, dir: &Path) -> &mut HashMap<String, Vec<String>> {
        self.0.entry(dir.to_path_buf()).or_insert_with(|| {
            let mut names: HashMap<String, Vec<String>> = HashMap::new();
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                names.entry(name.to_lowercase()).or_default().push(name);
            }
            names
        })
    }

    /// Another name in `dir` that equals `new` apart from case, ignoring `old`.
    fn clash(&mut self, dir: &Path, old: &str, new: &str) -> Option<String> {
        self.names(dir)
            .get(&new.to_lowercase())?
            .iter()
            .find(|n| *n != old && *n != new)
            .cloned()
    }

    fn renamed(&mut self, dir: &Path, old: &str, new: &str) {
        let names = self.names(dir);
        if let Some(v) = names.get_mut(&old.to_lowercase()) {
            v.retain(|n| n != old);
        }
        names
            .entry(new.to_lowercase())
            .or_default()
            .push(new.to_string());
    }
}

/// Outcome of a rename run.
///
/// A collision used to abort the entire run through `?`, leaving a large tree
/// half-renamed with no record of what had moved. Failures are now collected
/// so the run completes and reports what it could not do.
#[derive(Debug, Clone, Default)]
pub struct RenameStats {
    /// Files successfully renamed
    pub renamed: usize,
    /// Files left alone because renaming them would have failed
    pub skipped: usize,
    /// One message per skipped file
    pub errors: Vec<String>,
    /// `(from, to)` for each rename, in the order performed. A dry run lists
    /// the renames it would make.
    pub renames: Vec<(PathBuf, PathBuf)>,
}

/// File renamer for transforming file names
pub struct FileRenamer {
    options: RenameOptions,
}

impl FileRenamer {
    /// Creates a new file renamer with the given options
    pub fn new(options: RenameOptions) -> Self {
        FileRenamer { options }
    }

    /// Creates a renamer with default options
    pub fn with_defaults() -> Self {
        FileRenamer {
            options: RenameOptions::default(),
        }
    }

    /// Checks if a path should be processed
    fn should_process(&self, path: &Path, is_symlink: bool, skip_hidden: bool) -> bool {
        // Skip symlinks unless include_symlinks is enabled
        if is_symlink && !self.options.include_symlinks {
            return false;
        }

        // For symlinks, check if it's a symlink (not a directory symlink)
        // For regular files, check is_file()
        if !is_symlink && !(path.is_file() || self.options.dirs && path.is_dir()) {
            return false;
        }

        // Renaming `HEAD` or `config` inside `.git` destroys the repository,
        // and renames are not journalled, so this is refused unconditionally.
        if crate::walk::in_git_dir(path) {
            return false;
        }

        // Hidden names, unless the caller selected them.
        if skip_hidden
            && path
                .file_name()
                .is_none_or(|n| crate::walk::is_excluded_name(n, &[] as &[&str]))
        {
            return false;
        }

        true
    }

    /// Detects the separator style used in a filename
    /// Returns '-' for hyphenated or space-separated, '_' for underscored, or '-' as default
    fn detect_separator(name: &str) -> char {
        let hyphen_count = name.chars().filter(|&c| c == '-').count();
        let underscore_count = name.chars().filter(|&c| c == '_').count();
        let space_count = name.chars().filter(|&c| c == ' ').count();

        // If spaces are present, default to hyphen (unless overridden by user transformations)
        if space_count > 0 {
            return '-';
        }

        // If hyphens are more common, use hyphen
        if hyphen_count > underscore_count {
            '-'
        } else if underscore_count > hyphen_count {
            '_'
        } else {
            // When equal or no separators, default to hyphen
            '-'
        }
    }

    /// Formats a timestamp based on file creation time.
    ///
    /// Falls back to the modification time when the filesystem does not record
    /// a creation time, which is the common case on Linux. The date is the
    /// local one, matching what the user sees in their file manager.
    fn format_timestamp(&self, path: &Path, separator: char) -> Option<String> {
        use chrono::{DateTime, Local};

        if self.options.timestamp_format == TimestampFormat::None {
            return None;
        }

        let metadata = fs::metadata(path).ok()?;
        let created = metadata.created().or_else(|_| metadata.modified()).ok()?;
        let datetime: DateTime<Local> = created.into();

        match self.options.timestamp_format {
            TimestampFormat::Long => Some(format!("{}{}", datetime.format("%Y%m%d"), separator)),
            TimestampFormat::Short => Some(format!("{}{}", datetime.format("%y%m%d"), separator)),
            TimestampFormat::None => None,
        }
    }

    /// Applies all transformations to a filename
    fn transform_name(
        &self,
        name: &str,
        extension: Option<&str>,
        timestamp: Option<String>,
    ) -> String {
        let mut result = name.to_string();

        // 1. Remove prefix
        if let Some(prefix) = &self.options.remove_prefix {
            if result.starts_with(prefix) {
                result = result[prefix.len()..].to_string();
            }
        }

        // 2. Remove suffix (before extension)
        if let Some(suffix) = &self.options.remove_suffix {
            if result.ends_with(suffix) {
                result = result[..result.len() - suffix.len()].to_string();
            }
        }

        // 3. Replace prefix
        if let Some((old_prefix, new_prefix)) = &self.options.replace_prefix {
            if result.starts_with(old_prefix) {
                result = format!("{}{}", new_prefix, &result[old_prefix.len()..]);
            }
        }

        // 4. Replace suffix
        if let Some((old_suffix, new_suffix)) = &self.options.replace_suffix {
            if result.ends_with(old_suffix) {
                result = format!(
                    "{}{}",
                    &result[..result.len() - old_suffix.len()],
                    new_suffix
                );
            }
        }

        // 5. Separator replacement (replace spaces, hyphens, underscores with desired separator)
        match self.options.space_replace {
            SpaceReplace::Underscore => {
                // Replace all separators (spaces, hyphens) with underscores
                result = result.replace([' ', '-'], "_");
            }
            SpaceReplace::Hyphen => {
                // Replace all separators (spaces, underscores) with hyphens
                result = result.replace([' ', '_'], "-");
            }
            SpaceReplace::None => {}
        }

        // 6. Case transformation
        match self.options.case_transform {
            CaseTransform::Lowercase => {
                result = result.to_lowercase();
            }
            CaseTransform::Uppercase => {
                result = result.to_uppercase();
            }
            CaseTransform::Capitalize => {
                if !result.is_empty() {
                    let mut chars = result.chars();
                    if let Some(first) = chars.next() {
                        result = first.to_uppercase().collect::<String>()
                            + &chars.as_str().to_lowercase();
                    }
                }
            }
            CaseTransform::None => {}
        }

        // 7-8. Add timestamp, then prefix. Each is added once: a name an
        // earlier run gave them keeps the copies it has.
        let prefix = self.options.add_prefix.as_deref().unwrap_or("");
        if let Some(rest) = result.strip_prefix(prefix) {
            result = rest.to_string();
        }
        if let Some(ts) =
            timestamp.filter(|_| !has_date_prefix(&result, self.options.timestamp_format))
        {
            result = format!("{}{}", ts, result);
        }
        result = format!("{}{}", prefix, result);

        // 9. Add suffix (before extension)
        if let Some(suffix) = &self.options.add_suffix {
            // Added once, as the prefix is.
            if !result.ends_with(suffix.as_str()) {
                result = format!("{}{}", result, suffix);
            }
        }

        // 10. Add extension back
        if let Some(ext) = extension {
            result = format!("{}.{}", result, ext);
        }

        result
    }

    /// Renames a single file or symlink
    ///
    /// Hidden names are skipped. Paths inside `.git` are always refused.
    pub fn rename_file(&self, path: &Path, is_symlink: bool) -> crate::Result<bool> {
        Ok(self
            .rename_one(
                path,
                is_symlink,
                true,
                &mut HashSet::new(),
                &mut CaseIndex::default(),
            )?
            .is_some())
    }

    /// The path `path` would be renamed to, or `None` if its name is unchanged.
    pub(crate) fn target_path(&self, path: &Path) -> crate::Result<Option<PathBuf>> {
        let file_name = path
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(|| anyhow::anyhow!("Invalid filename"))?;

        let replaced = match &self.options.regex {
            Some((re, with)) => re.replace_all(file_name, with.as_str()),
            None => std::borrow::Cow::Borrowed(file_name),
        };
        if replaced.is_empty() {
            anyhow::bail!("renaming '{}' would leave an empty name", file_name);
        }

        // A leading dot marks a hidden file, not an extension, and stays first.
        let rest = replaced.trim_start_matches('.');
        let hidden = &replaced[..replaced.len() - rest.len()];
        // A directory's name has no extension: `v1.2` is not `v1` plus `2`.
        let (name, extension) = if path.is_dir() {
            (rest, None)
        } else {
            split_extension(rest)
        };

        // Detect separator style from the filename
        let separator = Self::detect_separator(name);

        // Get timestamp if needed (with detected separator)
        let timestamp = self.format_timestamp(path, separator);

        let transformed = self.transform_name(name, extension, timestamp);
        let new_name = format!("{hidden}{transformed}");

        if new_name == file_name {
            return Ok(None);
        }

        let stem_empty = match extension {
            Some(ext) => transformed.strip_prefix('.') == Some(ext),
            None => transformed.is_empty(),
        };
        if stem_empty {
            anyhow::bail!("renaming '{}' would leave an empty name", file_name);
        }
        check_single_name(&new_name)?;

        let parent = path
            .parent()
            .ok_or_else(|| anyhow::anyhow!("No parent directory"))?;
        let new_path = parent.join(&new_name);
        Ok(Some(new_path))
    }

    /// `claimed` holds the targets of earlier renames in this run, so a dry
    /// run detects two files that map to one name.
    fn rename_one(
        &self,
        path: &Path,
        is_symlink: bool,
        skip_hidden: bool,
        claimed: &mut HashSet<PathBuf>,
        cases: &mut CaseIndex,
    ) -> crate::Result<Option<PathBuf>> {
        if !self.should_process(path, is_symlink, skip_hidden) {
            return Ok(None);
        }

        let Some(new_path) = self.target_path(path)? else {
            return Ok(None);
        };

        // A target that exists is only acceptable for a case-only rename on a
        // case-insensitive filesystem, where both names are one entry.
        let taken = new_path.symlink_metadata().is_ok() && !same_entry(path, &new_path);
        if taken || claimed.contains(&new_path) {
            return Err(anyhow::anyhow!(
                "Target file already exists: '{}'",
                new_path.display()
            ));
        }
        let parent = path.parent().unwrap_or(Path::new("."));
        let old_name = path.file_name().unwrap_or_default().to_string_lossy();
        let new_name = new_path.file_name().unwrap_or_default().to_string_lossy();
        if let Some(other) = cases.clash(parent, &old_name, &new_name) {
            anyhow::bail!(
                "'{}' differs only in case from '{}' in the same directory; \
                 they are one name on macOS and Windows",
                new_name,
                other
            );
        }
        claimed.insert(new_path.clone());
        cases.renamed(parent, &old_name, &new_name);

        if self.options.dry_run {
            log::info!(
                "Would rename '{}' -> '{}'",
                path.display(),
                new_path.display()
            );
        } else {
            fs::rename(path, &new_path)?;
            log::info!("Renamed '{}' -> '{}'", path.display(), new_path.display());
        }

        Ok(Some(new_path))
    }

    /// Processes a directory or file, returning the number renamed.
    ///
    /// Prefer [`FileRenamer::process_with_stats`] when you need to know
    /// whether anything was skipped.
    pub fn process(&self, path: &Path) -> crate::Result<usize> {
        Ok(self.process_with_stats(path)?.renamed)
    }

    /// Processes a directory or file, collecting per-file failures instead of
    /// aborting on the first one.
    pub fn process_with_stats(&self, path: &Path) -> crate::Result<RenameStats> {
        let mut stats = RenameStats::default();

        // Check if path itself is a symlink
        let path_is_symlink = path
            .symlink_metadata()
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false);

        if path.is_file() || path_is_symlink {
            let renamed = self.rename_one(
                path,
                path_is_symlink,
                true,
                &mut HashSet::new(),
                &mut CaseIndex::default(),
            );
            self.record(renamed, path, &mut stats);
        } else if path.is_dir() {
            let mut files: Vec<(PathBuf, bool)> = crate::walk::walk_files_and_symlinks(
                path,
                self.options.recursive,
                self.options.include_symlinks,
            )
            .collect();
            if self.options.dirs {
                files.extend(
                    crate::walk::walk_dirs(path, self.options.recursive).map(|d| (d, false)),
                );
            }
            return Ok(self.rename_paths(files));
        }

        Ok(stats)
    }

    /// Renames each `(path, is_symlink)` entry, collecting per-file failures.
    ///
    /// The caller selects the files, so hidden names are renamed if offered.
    /// Paths inside `.git` are still refused.
    ///
    /// Entries are processed deepest first, then alphabetically, so the order
    /// is reproducible.
    pub fn rename_paths(&self, mut files: Vec<(PathBuf, bool)>) -> RenameStats {
        let mut stats = RenameStats::default();
        files.sort_by(|a, b| {
            b.0.components()
                .count()
                .cmp(&a.0.components().count())
                .then_with(|| a.0.cmp(&b.0))
        });
        let mut claimed = HashSet::new();
        let mut cases = CaseIndex::default();
        for (file_path, is_symlink) in files {
            self.record(
                self.rename_one(&file_path, is_symlink, false, &mut claimed, &mut cases),
                &file_path,
                &mut stats,
            );
        }
        stats
    }

    /// Folds one file's result into the run statistics, logging any failure.
    fn record(&self, result: crate::Result<Option<PathBuf>>, path: &Path, stats: &mut RenameStats) {
        match result {
            Ok(Some(new_path)) => {
                stats.renamed += 1;
                stats.renames.push((path.to_path_buf(), new_path));
            }
            Ok(None) => {}
            Err(e) => {
                let message = format!("{}: {}", path.display(), e);
                log::warn!("Skipping {}", message);
                stats.errors.push(message);
                stats.skipped += 1;
            }
        }
    }
}

/// Fails unless `name` is one path component. Prefixes and suffixes can come
/// from a repository's `reformat.json`, and `.git/hooks/` as a prefix would
/// install a tracked script as a git hook.
fn check_single_name(name: &str) -> crate::Result<()> {
    if name.contains(std::path::is_separator)
        || name == "."
        || name == ".."
        || name.eq_ignore_ascii_case(".git")
    {
        anyhow::bail!("'{}' is not a valid file name for a rename", name);
    }
    Ok(())
}

/// True if `name` starts with a valid date in `format`, alone or followed by
/// a separator. `12345678_data` is not a date, so it still gets a timestamp.
fn has_date_prefix(name: &str, format: TimestampFormat) -> bool {
    let (len, pattern) = match format {
        TimestampFormat::Long => (8, "%Y%m%d"),
        TimestampFormat::Short => (6, "%y%m%d"),
        TimestampFormat::None => return false,
    };
    let Some(date) = name.get(..len) else {
        return false;
    };
    date.bytes().all(|b| b.is_ascii_digit())
        && name[len..]
            .chars()
            .next()
            .is_none_or(|c| matches!(c, '-' | '_' | ' '))
        && chrono::NaiveDate::parse_from_str(date, pattern).is_ok()
}

/// Splits a name without leading dots into stem and extension.
///
/// `.tar.gz` and other `.tar.*` extensions count as one extension. Other
/// double extensions are not recognised: `v1.2.txt` has the stem `v1.2`.
fn split_extension(name: &str) -> (&str, Option<&str>) {
    let Some(pos) = name.rfind('.') else {
        return (name, None);
    };
    let stem = &name[..pos];
    let tar = stem.len().saturating_sub(4);
    let pos = match stem.get(tar..) {
        Some(t) if t.eq_ignore_ascii_case(".tar") => tar,
        _ => pos,
    };
    (&name[..pos], Some(&name[pos + 1..]))
}

/// True if `a` and `b` name the same directory entry, as two spellings of one
/// name on a case-insensitive filesystem do. Symbolic links are not followed:
/// a link and its target are different entries, and renaming one over the
/// other destroys the target.
pub(crate) fn same_entry(a: &Path, b: &Path) -> bool {
    let (Some(na), Some(nb)) = (a.file_name(), b.file_name()) else {
        return false;
    };
    // Hard links share an inode but are distinct names.
    if na.to_string_lossy().to_lowercase() != nb.to_string_lossy().to_lowercase() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (a.symlink_metadata(), b.symlink_metadata()) {
            (Ok(ma), Ok(mb)) => ma.dev() == mb.dev() && ma.ino() == mb.ino(),
            _ => false,
        }
    }
    // Without inode numbers, a case-only clash that exists is taken to be
    // the case-insensitive filesystem Windows normally has.
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    /// One collision must not abort the run: the other files still get
    /// renamed, and the failure is reported rather than swallowed.
    #[test]
    fn test_collision_does_not_abort_the_run() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&dir).unwrap();

        // The collision comes from space replacement, not from case: a
        // case-only clash ("b.txt" vs "B.txt") cannot even be set up on the
        // case-insensitive filesystems of macOS and Windows.
        //
        // "a b.txt" cannot become "a_b.txt" because that name is taken.
        fs::write(dir.join("a_b.txt"), "x").unwrap();
        fs::write(dir.join("a b.txt"), "y").unwrap();
        fs::write(dir.join("c d.txt"), "z").unwrap();
        fs::write(dir.join("e f.txt"), "w").unwrap();

        let renamer = FileRenamer::new(RenameOptions {
            space_replace: SpaceReplace::Underscore,
            ..Default::default()
        });
        let stats = renamer.process_with_stats(&dir).unwrap();

        assert_eq!(
            stats.renamed, 2,
            "'c d.txt' and 'e f.txt' should still be renamed"
        );
        assert_eq!(
            stats.skipped, 1,
            "the collision should be counted, not fatal"
        );
        assert_eq!(stats.errors.len(), 1);
        assert!(dir.join("c_d.txt").exists());
        assert!(dir.join("e_f.txt").exists());
        // The blocked file is left where it was, with its content intact.
        assert_eq!(fs::read_to_string(dir.join("a b.txt")).unwrap(), "y");
        assert_eq!(fs::read_to_string(dir.join("a_b.txt")).unwrap(), "x");
    }

    #[test]
    fn test_lowercase_transform() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("TestFile.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            case_transform: CaseTransform::Lowercase,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        let new_file = test_dir.join("testfile.txt");
        assert!(new_file.exists());
        assert_eq!(fs::read_to_string(&new_file).unwrap(), "content");
    }

    #[test]
    fn test_uppercase_transform() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("testfile.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            case_transform: CaseTransform::Uppercase,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        let new_file = test_dir.join("TESTFILE.txt");
        assert!(new_file.exists());
        assert_eq!(fs::read_to_string(&new_file).unwrap(), "content");
    }

    #[test]
    fn test_capitalize_transform() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("testFile.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            case_transform: CaseTransform::Capitalize,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        let new_file = test_dir.join("Testfile.txt");
        assert!(new_file.exists());
        assert_eq!(fs::read_to_string(&new_file).unwrap(), "content");
    }

    #[test]
    fn test_separators_to_underscore() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        // Test space to underscore
        let test_file1 = test_dir.join("test file.txt");
        fs::write(&test_file1, "content").unwrap();

        // Test hyphen to underscore
        let test_file2 = test_dir.join("test-file2.txt");
        fs::write(&test_file2, "content").unwrap();

        // Test mixed separators to underscore
        let test_file3 = test_dir.join("test-file 3.txt");
        fs::write(&test_file3, "content").unwrap();

        let opts = RenameOptions {
            space_replace: SpaceReplace::Underscore,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_dir).unwrap();

        assert_eq!(count, 3);
        assert!(test_dir.join("test_file.txt").exists());
        assert!(test_dir.join("test_file2.txt").exists());
        assert!(test_dir.join("test_file_3.txt").exists());
    }

    #[test]
    fn test_separators_to_hyphen() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        // Test space to hyphen
        let test_file1 = test_dir.join("test file.txt");
        fs::write(&test_file1, "content").unwrap();

        // Test underscore to hyphen
        let test_file2 = test_dir.join("test_file2.txt");
        fs::write(&test_file2, "content").unwrap();

        // Test mixed separators to hyphen
        let test_file3 = test_dir.join("test_file 3.txt");
        fs::write(&test_file3, "content").unwrap();

        let opts = RenameOptions {
            space_replace: SpaceReplace::Hyphen,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_dir).unwrap();

        assert_eq!(count, 3);
        assert!(test_dir.join("test-file.txt").exists());
        assert!(test_dir.join("test-file2.txt").exists());
        assert!(test_dir.join("test-file-3.txt").exists());
    }

    #[test]
    fn test_add_prefix() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("file.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            add_prefix: Some("new_".to_string()),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        assert!(test_dir.join("new_file.txt").exists());
        assert!(!test_file.exists());
    }

    #[test]
    fn test_remove_prefix() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("old_file.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            remove_prefix: Some("old_".to_string()),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        assert!(test_dir.join("file.txt").exists());
        assert!(!test_file.exists());
    }

    #[test]
    fn test_add_suffix() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("file.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            add_suffix: Some("_backup".to_string()),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        assert!(test_dir.join("file_backup.txt").exists());
        assert!(!test_file.exists());
    }

    #[test]
    fn test_remove_suffix() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("file_old.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            remove_suffix: Some("_old".to_string()),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        assert!(test_dir.join("file.txt").exists());
        assert!(!test_file.exists());
    }

    #[test]
    fn test_combined_transforms() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("old_Test File.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            remove_prefix: Some("old_".to_string()),

            space_replace: SpaceReplace::Underscore,

            case_transform: CaseTransform::Lowercase,

            add_suffix: Some("_new".to_string()),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        assert!(test_dir.join("test_file_new.txt").exists());
        assert!(!test_file.exists());
    }

    #[test]
    fn test_dry_run_mode() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("TestFile.txt");
        let original_content = "content";
        fs::write(&test_file, original_content).unwrap();

        let opts = RenameOptions {
            case_transform: CaseTransform::Lowercase,

            dry_run: true,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        // File should still exist and be unchanged in dry run
        assert!(test_file.exists());
        assert_eq!(fs::read_to_string(&test_file).unwrap(), original_content);
    }

    #[test]
    fn test_skip_hidden_files() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let hidden_file = test_dir.join(".hidden.txt");
        fs::write(&hidden_file, "content").unwrap();

        let opts = RenameOptions {
            case_transform: CaseTransform::Uppercase,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&hidden_file).unwrap();

        // Hidden file should be skipped
        assert_eq!(count, 0);
        assert!(hidden_file.exists());
    }

    #[test]
    fn test_recursive_processing() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let sub_dir = test_dir.join("subdir");
        fs::create_dir_all(&sub_dir).unwrap();

        let file1 = test_dir.join("File1.txt");
        let file2 = sub_dir.join("File2.txt");

        fs::write(&file1, "content1").unwrap();
        fs::write(&file2, "content2").unwrap();

        let opts = RenameOptions {
            case_transform: CaseTransform::Lowercase,

            recursive: true,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_dir).unwrap();

        assert_eq!(count, 2);
        assert!(test_dir.join("file1.txt").exists());
        assert!(sub_dir.join("file2.txt").exists());
    }

    fn target_name(opts: RenameOptions, name: &str) -> String {
        let path = Path::new("d").join(name);
        match FileRenamer::new(opts).target_path(&path).unwrap() {
            Some(p) => p.file_name().unwrap().to_str().unwrap().to_string(),
            None => name.to_string(),
        }
    }

    #[test]
    fn test_hidden_name_keeps_leading_dot() {
        let prefix = || RenameOptions {
            add_prefix: Some("x_".into()),
            ..Default::default()
        };
        assert_eq!(target_name(prefix(), ".env"), ".x_env");
        assert_eq!(target_name(prefix(), ".eslintrc.json"), ".x_eslintrc.json");
        let suffix = RenameOptions {
            add_suffix: Some("_v2".into()),
            ..Default::default()
        };
        assert_eq!(target_name(suffix, ".env"), ".env_v2");
    }

    #[test]
    fn test_tar_extension_is_one_extension() {
        let suffix = || RenameOptions {
            add_suffix: Some("_v2".into()),
            ..Default::default()
        };
        assert_eq!(target_name(suffix(), "a.tar.gz"), "a_v2.tar.gz");
        assert_eq!(target_name(suffix(), "a.TAR.XZ"), "a_v2.TAR.XZ");
        assert_eq!(target_name(suffix(), "v1.2.txt"), "v1.2_v2.txt");
        assert_eq!(target_name(suffix(), "tar.gz"), "tar_v2.gz");
        assert_eq!(target_name(suffix(), "\u{e9}.gz"), "\u{e9}_v2.gz");
    }

    #[test]
    fn test_has_date_prefix() {
        use TimestampFormat::{Long, Short};
        assert!(has_date_prefix("20261004-notes", Long));
        assert!(has_date_prefix("20261004_notes", Long));
        assert!(has_date_prefix("20261004", Long));
        assert!(has_date_prefix("261004 notes", Short));
        assert!(!has_date_prefix("12345678_data", Long), "month 56");
        assert!(!has_date_prefix("20261304-x", Long), "month 13");
        assert!(!has_date_prefix("202610041-x", Long), "nine digits");
        assert!(
            !has_date_prefix("20261004-x", Short),
            "long date, short format"
        );
        assert!(!has_date_prefix("2026", Long));
        assert!(!has_date_prefix("20261004-x", TimestampFormat::None));
    }

    #[test]
    fn test_prefix_is_added_once() {
        let prefix = || RenameOptions {
            add_prefix: Some("x_".into()),
            ..Default::default()
        };
        assert_eq!(target_name(prefix(), "notes.txt"), "x_notes.txt");
        assert_eq!(target_name(prefix(), "x_notes.txt"), "x_notes.txt");
        assert_eq!(target_name(prefix(), ".x_env"), ".x_env");
        assert_eq!(target_name(prefix(), "x_"), "x_");
    }

    #[test]
    fn test_prefix_and_timestamp_are_added_once() {
        let tmp = tempfile::tempdir().unwrap();
        fs::write(tmp.path().join("notes.txt"), "content").unwrap();
        let renamer = FileRenamer::new(RenameOptions {
            add_prefix: Some("x_".into()),
            timestamp_format: TimestampFormat::Long,
            ..Default::default()
        });
        renamer.process(tmp.path()).unwrap();
        renamer.process(tmp.path()).unwrap();
        let names: Vec<String> = fs::read_dir(tmp.path())
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(names.len(), 1);
        let name = &names[0];
        assert!(name.starts_with("x_"), "{name}");
        assert_eq!(name.len(), "x_".len() + 8 + "-notes.txt".len(), "{name}");
    }

    #[test]
    fn test_timestamp_is_added_once() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("notes.txt");
        fs::write(&file, "content").unwrap();
        for format in [TimestampFormat::Long, TimestampFormat::Short] {
            let renamer = FileRenamer::new(RenameOptions {
                timestamp_format: format,
                ..Default::default()
            });
            renamer.process(tmp.path()).unwrap();
            renamer.process(tmp.path()).unwrap();
            let names: Vec<String> = fs::read_dir(tmp.path())
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            let digits = if format == TimestampFormat::Long {
                8
            } else {
                6
            };
            assert_eq!(names.len(), 1);
            assert_eq!(names[0].len(), digits + "-notes.txt".len(), "{names:?}");
            // Reset for the next format.
            fs::rename(tmp.path().join(&names[0]), &file).unwrap();
        }
    }

    #[test]
    fn test_no_extension_file() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("TestFile");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            case_transform: CaseTransform::Lowercase,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        let new_file = test_dir.join("testfile");
        assert!(new_file.exists());
        assert_eq!(fs::read_to_string(&new_file).unwrap(), "content");
    }

    #[test]
    fn test_timestamp_long_format() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        let _ = fs::remove_dir_all(&test_dir); // Clean up first
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("document.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            timestamp_format: TimestampFormat::Long,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);

        // Check that a file with timestamp prefix exists
        // The name should be like: YYYYMMDD-document.txt (hyphen as default)
        let entries: Vec<_> = fs::read_dir(&test_dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let renamed_file = entries[0].as_ref().unwrap().path();
        let file_name = renamed_file.file_name().unwrap().to_str().unwrap();

        // Verify format: should start with 8 digits followed by hyphen (default separator)
        assert!(
            file_name.len() >= 9,
            "Filename should have at least 9 characters (YYYYMMDD-)"
        );
        assert!(
            file_name.starts_with(|c: char| c.is_ascii_digit()),
            "Should start with digit"
        );
        assert_eq!(
            &file_name[8..9],
            "-",
            "Should have hyphen after date (default separator)"
        );
        assert!(
            file_name.ends_with("document.txt"),
            "Should end with original name"
        );
    }

    #[test]
    fn test_timestamp_short_format() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        let _ = fs::remove_dir_all(&test_dir); // Clean up first
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("notes.md");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            timestamp_format: TimestampFormat::Short,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);

        // Check that a file with timestamp prefix exists
        // The name should be like: YYMMDD-notes.md (hyphen as default)
        let entries: Vec<_> = fs::read_dir(&test_dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let renamed_file = entries[0].as_ref().unwrap().path();
        let file_name = renamed_file.file_name().unwrap().to_str().unwrap();

        // Verify format: should start with 6 digits followed by hyphen (default separator)
        assert!(
            file_name.len() >= 7,
            "Filename should have at least 7 characters (YYMMDD-)"
        );
        assert!(
            file_name.starts_with(|c: char| c.is_ascii_digit()),
            "Should start with digit"
        );
        assert_eq!(
            &file_name[6..7],
            "-",
            "Should have hyphen after date (default separator)"
        );
        assert!(
            file_name.ends_with("notes.md"),
            "Should end with original name"
        );
    }

    #[test]
    fn test_timestamp_with_other_transforms() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("My Document.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            timestamp_format: TimestampFormat::Long,

            space_replace: SpaceReplace::Underscore,

            case_transform: CaseTransform::Lowercase,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);

        // The file should be renamed with timestamp, spaces replaced, and lowercase
        let entries: Vec<_> = fs::read_dir(&test_dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let renamed_file = entries[0].as_ref().unwrap().path();
        let file_name = renamed_file.file_name().unwrap().to_str().unwrap();

        // Should have format: YYYYMMDD_my_document.txt
        assert!(file_name.starts_with(|c: char| c.is_ascii_digit()));
        assert!(file_name.contains("my_document.txt"));
        assert!(!file_name.contains(" "));
        assert!(!file_name.contains("My"));
    }

    #[test]
    fn test_timestamp_separator_detection_hyphen() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("my-document-file.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            timestamp_format: TimestampFormat::Long,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);

        let entries: Vec<_> = fs::read_dir(&test_dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let renamed_file = entries[0].as_ref().unwrap().path();
        let file_name = renamed_file.file_name().unwrap().to_str().unwrap();

        // Should use hyphen as separator: YYYYMMDD-my-document-file.txt
        assert!(file_name.starts_with(|c: char| c.is_ascii_digit()));
        assert_eq!(
            &file_name[8..9],
            "-",
            "Timestamp should use hyphen separator"
        );
        assert!(file_name.ends_with("my-document-file.txt"));
    }

    #[test]
    fn test_timestamp_separator_detection_underscore() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("my_document_file.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            timestamp_format: TimestampFormat::Short,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);

        let entries: Vec<_> = fs::read_dir(&test_dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let renamed_file = entries[0].as_ref().unwrap().path();
        let file_name = renamed_file.file_name().unwrap().to_str().unwrap();

        // Should use underscore as separator: YYMMDD_my_document_file.txt
        assert!(file_name.starts_with(|c: char| c.is_ascii_digit()));
        assert_eq!(
            &file_name[6..7],
            "_",
            "Timestamp should use underscore separator"
        );
        assert!(file_name.ends_with("my_document_file.txt"));
    }

    #[test]
    fn test_timestamp_separator_detection_mixed() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        let _ = fs::remove_dir_all(&test_dir); // Clean up first
        fs::create_dir_all(&test_dir).unwrap();

        // More hyphens than underscores (2 hyphens vs 1 underscore)
        let test_file1 = test_dir.join("my-document-file_v2.txt");
        fs::write(&test_file1, "content").unwrap();

        let opts = RenameOptions {
            timestamp_format: TimestampFormat::Long,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file1).unwrap();

        assert_eq!(count, 1);

        let entries: Vec<_> = fs::read_dir(&test_dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let renamed_file = entries[0].as_ref().unwrap().path();
        let file_name = renamed_file.file_name().unwrap().to_str().unwrap();

        // Should use hyphen (more hyphens than underscores)
        assert_eq!(
            &file_name[8..9],
            "-",
            "Should use hyphen for mixed with more hyphens"
        );
    }

    #[test]
    fn test_timestamp_separator_detection_no_separator() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("mydocument.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            timestamp_format: TimestampFormat::Long,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);

        let entries: Vec<_> = fs::read_dir(&test_dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let renamed_file = entries[0].as_ref().unwrap().path();
        let file_name = renamed_file.file_name().unwrap().to_str().unwrap();

        // Should default to hyphen when no separators
        assert_eq!(&file_name[8..9], "-", "Should default to hyphen");
        assert!(file_name.ends_with("mydocument.txt"));
    }

    #[test]
    fn test_timestamp_separator_detection_spaces() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("my document file.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            timestamp_format: TimestampFormat::Long,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);

        let entries: Vec<_> = fs::read_dir(&test_dir).unwrap().collect();
        assert_eq!(entries.len(), 1);

        let renamed_file = entries[0].as_ref().unwrap().path();
        let file_name = renamed_file.file_name().unwrap().to_str().unwrap();

        // Should use hyphen for space-separated files
        assert_eq!(
            &file_name[8..9],
            "-",
            "Should use hyphen for space-separated files"
        );
        assert!(file_name.ends_with("my document file.txt"));
    }

    #[test]
    fn test_replace_prefix() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("old_file.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            replace_prefix: Some(("old_".to_string(), "new_".to_string())),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        assert!(test_dir.join("new_file.txt").exists());
        assert!(!test_file.exists());
    }

    #[test]
    fn test_replace_prefix_no_match() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("other_file.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            replace_prefix: Some(("old_".to_string(), "new_".to_string())),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        // File should not be renamed since prefix doesn't match
        assert_eq!(count, 0);
        assert!(test_file.exists());
    }

    #[test]
    fn test_replace_suffix() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("file_old.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            replace_suffix: Some(("_old".to_string(), "_new".to_string())),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        assert!(test_dir.join("file_new.txt").exists());
        assert!(!test_file.exists());
    }

    #[test]
    fn test_replace_suffix_no_match() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("file_other.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            replace_suffix: Some(("_old".to_string(), "_new".to_string())),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        // File should not be renamed since suffix doesn't match
        assert_eq!(count, 0);
        assert!(test_file.exists());
    }

    #[test]
    fn test_replace_prefix_and_suffix_combined() {
        // A unique directory per test: these run in parallel, and a shared
        // fixture path lets them clobber each other. TempDir also cleans up
        // when a test panics, which explicit teardown at the end does not.
        let _tmp = tempfile::tempdir().unwrap();
        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        let test_file = test_dir.join("old_file_v1.txt");
        fs::write(&test_file, "content").unwrap();

        let opts = RenameOptions {
            replace_prefix: Some(("old_".to_string(), "new_".to_string())),

            replace_suffix: Some(("_v1".to_string(), "_v2".to_string())),

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_file).unwrap();

        assert_eq!(count, 1);
        assert!(test_dir.join("new_file_v2.txt").exists());
        assert!(!test_file.exists());
    }

    #[cfg(unix)]
    #[test]
    fn test_symlinks_skipped_by_default() {
        use std::os::unix::fs::symlink;

        // A unique directory per test: these run in parallel, and a shared

        // fixture path lets them clobber each other. TempDir also cleans up

        // when a test panics, which explicit teardown at the end does not.

        let _tmp = tempfile::tempdir().unwrap();

        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        // Create a regular file with uppercase name
        let target_file = test_dir.join("Target.txt");
        fs::write(&target_file, "content").unwrap();

        // Create a symlink to the file
        let symlink_file = test_dir.join("SymLink.txt");
        symlink(&target_file, &symlink_file).unwrap();

        let mut opts = RenameOptions {
            case_transform: CaseTransform::Lowercase,

            ..Default::default()
        };
        opts.include_symlinks = false; // default

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_dir).unwrap();

        // Only the target file should be renamed, symlink should be skipped
        assert_eq!(count, 1);
        assert!(test_dir.join("target.txt").exists());

        // Check that symlink still has uppercase name by listing directory
        let entries: Vec<_> = fs::read_dir(&test_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            entries.iter().any(|n| n == "SymLink.txt"),
            "Symlink should retain original uppercase name"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_symlinks_included_when_enabled() {
        use std::os::unix::fs::symlink;

        // A unique directory per test: these run in parallel, and a shared

        // fixture path lets them clobber each other. TempDir also cleans up

        // when a test panics, which explicit teardown at the end does not.

        let _tmp = tempfile::tempdir().unwrap();

        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        // Create a regular file (already lowercase)
        let target_file = test_dir.join("target.txt");
        fs::write(&target_file, "content").unwrap();

        // Create a symlink to the file with uppercase name
        let symlink_file = test_dir.join("SymLink.txt");
        symlink(&target_file, &symlink_file).unwrap();

        let opts = RenameOptions {
            case_transform: CaseTransform::Lowercase,

            include_symlinks: true,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_dir).unwrap();

        // Only symlink should be renamed (target is already lowercase)
        assert_eq!(count, 1);
        assert!(test_dir.join("target.txt").exists());

        // Check that symlink was renamed to lowercase by listing directory
        let entries: Vec<_> = fs::read_dir(&test_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            entries.iter().any(|n| n == "symlink.txt"),
            "Symlink should be renamed to lowercase"
        );
        assert!(
            !entries.iter().any(|n| n == "SymLink.txt"),
            "Original uppercase symlink name should be gone"
        );
    }

    #[cfg(unix)]
    #[test]
    fn test_symlink_with_uppercase_target() {
        use std::os::unix::fs::symlink;

        // A unique directory per test: these run in parallel, and a shared

        // fixture path lets them clobber each other. TempDir also cleans up

        // when a test panics, which explicit teardown at the end does not.

        let _tmp = tempfile::tempdir().unwrap();

        let test_dir = _tmp.path().to_path_buf();
        fs::create_dir_all(&test_dir).unwrap();

        // Create a regular file with uppercase
        let target_file = test_dir.join("Target.txt");
        fs::write(&target_file, "content").unwrap();

        // Create a symlink to the file
        let symlink_file = test_dir.join("SymLink.txt");
        symlink(&target_file, &symlink_file).unwrap();

        let opts = RenameOptions {
            case_transform: CaseTransform::Lowercase,

            include_symlinks: true,

            ..Default::default()
        };

        let renamer = FileRenamer::new(opts);
        let count = renamer.process(&test_dir).unwrap();

        // Both should be renamed
        assert_eq!(count, 2);

        // Check files by listing directory (handles case-insensitive filesystems)
        let entries: Vec<_> = fs::read_dir(&test_dir)
            .unwrap()
            .filter_map(|e| e.ok())
            .map(|e| e.file_name().to_string_lossy().to_string())
            .collect();
        assert!(
            entries.iter().any(|n| n == "target.txt"),
            "Target file should be renamed to lowercase"
        );
        assert!(
            entries.iter().any(|n| n == "symlink.txt"),
            "Symlink should be renamed to lowercase"
        );
    }

    /// `rename_paths` renames what the caller selected, hidden names included,
    /// but never a path inside `.git`.
    #[test]
    fn test_rename_paths_selection_and_git_refusal() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir(dir.join(".git")).unwrap();
        fs::write(dir.join(".git").join("HEAD"), "ref").unwrap();
        fs::write(dir.join(".Hidden.txt"), "x").unwrap();

        let renamer = FileRenamer::new(RenameOptions {
            case_transform: CaseTransform::Uppercase,
            ..Default::default()
        });

        assert!(!renamer
            .rename_file(&dir.join(".Hidden.txt"), false)
            .unwrap());

        let stats = renamer.rename_paths(vec![
            (dir.join(".git").join("HEAD"), false),
            (dir.join(".Hidden.txt"), false),
        ]);
        assert_eq!(stats.renamed, 1);
        let names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert!(names.contains(&".HIDDEN.txt".to_string()), "{:?}", names);
        let git: Vec<String> = fs::read_dir(dir.join(".git"))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(git, ["HEAD"]);
    }

    /// A symlink whose new name is its own target must not replace the target.
    #[cfg(unix)]
    #[test]
    fn test_symlink_onto_its_target_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("a_b.txt"), "DATA").unwrap();
        std::os::unix::fs::symlink("a_b.txt", dir.join("a b.txt")).unwrap();

        let renamer = FileRenamer::new(RenameOptions {
            space_replace: SpaceReplace::Underscore,
            include_symlinks: true,
            ..Default::default()
        });
        let stats = renamer.process_with_stats(dir).unwrap();

        assert_eq!(stats.renamed, 0);
        assert_eq!(stats.skipped, 1);
        assert!(!fs::symlink_metadata(dir.join("a_b.txt"))
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(fs::read_to_string(dir.join("a_b.txt")).unwrap(), "DATA");
    }

    /// A dry run reports the same collision the real run would hit.
    #[test]
    fn test_dry_run_detects_collision_within_batch() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("a b.txt"), "x").unwrap();
        fs::write(dir.join("a-b.txt"), "y").unwrap();

        let renamer = FileRenamer::new(RenameOptions {
            space_replace: SpaceReplace::Underscore,
            dry_run: true,
            ..Default::default()
        });
        let stats = renamer.process_with_stats(dir).unwrap();

        assert_eq!(stats.renamed, 1);
        assert_eq!(stats.skipped, 1);
    }

    #[test]
    fn test_computed_name_must_be_one_component() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a.txt");
        fs::write(&path, "x").unwrap();

        for prefix in [".git/hooks/", "../", "sub/"] {
            let renamer = FileRenamer::new(RenameOptions {
                add_prefix: Some(prefix.to_string()),
                ..Default::default()
            });
            assert!(renamer.rename_file(&path, false).is_err(), "{prefix}");
            assert!(path.exists(), "{prefix}");
        }
    }

    #[test]
    fn test_name_cannot_become_dot_git() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("x");
        fs::write(&path, "y").unwrap();
        let renamer = FileRenamer::new(RenameOptions {
            replace_prefix: Some(("x".to_string(), ".git".to_string())),
            ..Default::default()
        });
        assert!(renamer.rename_file(&path, false).is_err());
    }

    #[test]
    fn test_removing_the_whole_stem_is_an_error() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("foo.txt");
        fs::write(&path, "x").unwrap();
        let renamer = FileRenamer::new(RenameOptions {
            remove_prefix: Some("foo".to_string()),
            ..Default::default()
        });
        assert!(renamer.rename_file(&path, false).is_err());
        assert!(path.exists());
    }

    #[test]
    fn test_add_suffix_is_idempotent() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("a_old.txt");
        fs::write(&path, "x").unwrap();
        let renamer = FileRenamer::new(RenameOptions {
            add_suffix: Some("_old".to_string()),
            ..Default::default()
        });
        assert!(!renamer.rename_file(&path, false).unwrap());
        assert!(path.exists());
    }

    #[test]
    fn test_file_named_like_a_skip_dir_is_renamed() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("build");
        fs::write(&path, "x").unwrap();
        let renamer = FileRenamer::new(RenameOptions {
            add_prefix: Some("my_".to_string()),
            ..Default::default()
        });
        assert!(renamer.rename_file(&path, false).unwrap());
        assert!(tmp.path().join("my_build").exists());
    }

    fn renamer(options: RenameOptions) -> FileRenamer {
        FileRenamer::new(options)
    }

    #[test]
    fn test_regex_rename_applies_to_the_whole_name() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::write(dir.join("IMG_0042.jpeg"), "x").unwrap();
        let r = renamer(RenameOptions {
            regex: Some(
                RenameOptions::compile_regex(r"^IMG_(\d+)\.jpeg$", "photo-$1.jpg").unwrap(),
            ),
            ..Default::default()
        });
        let stats = r.process_with_stats(dir).unwrap();
        assert_eq!(stats.renamed, 1, "{:?}", stats.errors);
        assert!(dir.join("photo-0042.jpg").exists());
        assert!(RenameOptions::compile_regex("a", "$1").is_err());
    }

    #[test]
    fn test_dirs_are_renamed_after_their_contents() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        fs::create_dir_all(dir.join("My Dir.v2")).unwrap();
        fs::write(dir.join("My Dir.v2/A File.txt"), "x").unwrap();
        let r = renamer(RenameOptions {
            space_replace: SpaceReplace::Underscore,
            dirs: true,
            ..Default::default()
        });
        let stats = r.process_with_stats(dir).unwrap();
        assert_eq!(stats.renamed, 2, "{:?}", stats.errors);
        assert!(
            dir.join("My_Dir.v2/A_File.txt").exists(),
            "no extension split for dirs"
        );
        assert_eq!(stats.renames[1].1, dir.join("My_Dir.v2"));
    }

    #[test]
    fn test_case_only_clash_with_a_sibling_is_refused() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        // `README.md` is a different file from `readme.md` on Linux only.
        fs::write(dir.join("readme.md"), "a").unwrap();
        let r = renamer(RenameOptions {
            regex: Some(RenameOptions::compile_regex("^notes", "README").unwrap()),
            ..Default::default()
        });
        fs::write(dir.join("notes.md"), "b").unwrap();
        let stats = r.process_with_stats(dir).unwrap();
        assert_eq!(stats.renamed, 0);
        // On a case-insensitive filesystem `README.md` names `readme.md`, so
        // the existing-target check refuses it first.
        assert!(
            stats.errors[0].contains("differs only in case")
                || stats.errors[0].contains("already exists"),
            "{:?}",
            stats.errors
        );
        assert_eq!(fs::read_to_string(dir.join("readme.md")).unwrap(), "a");
        assert!(dir.join("notes.md").exists());

        // Two renames in one run that differ only in case clash too.
        fs::remove_file(dir.join("readme.md")).unwrap();
        fs::write(dir.join("b.MD"), "c").unwrap();
        let r = renamer(RenameOptions {
            regex: Some(RenameOptions::compile_regex(r"^(?:notes|b)\.", "X.").unwrap()),
            ..Default::default()
        });
        let stats = r.process_with_stats(dir).unwrap();
        assert_eq!((stats.renamed, stats.skipped), (1, 1), "{:?}", stats.errors);
    }
}
