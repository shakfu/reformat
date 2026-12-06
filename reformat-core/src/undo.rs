//! Reversing the moves in a [`ChangeRecord`].
//!
//! The whole record is simulated before anything moves, so a conflict leaves
//! the tree as it was. See `docs/dev/rename-records-and-undo.md`.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

use crate::changes::{Change, ChangeRecord};

/// Outcome of [`undo`].
#[derive(Debug, Clone, Default)]
pub struct UndoReport {
    /// Files and directories moved back to where they were.
    pub moved_back: usize,
    /// Entries already at their original path, so left alone.
    pub already_undone: usize,
    /// Directories the record created that were removed.
    pub dirs_removed: usize,
    /// One message per entry that could not be undone.
    pub errors: Vec<String>,
}

enum Op {
    MoveBack { to: PathBuf, from: PathBuf },
    RemoveDir(PathBuf),
}

/// Which paths exist after the moves simulated so far.
///
/// A moved directory carries its contents, so a path is looked up on disk at
/// its location before the simulated directory moves.
#[derive(Default)]
struct Simulation {
    /// Paths whose existence a simulated move decided.
    state: HashMap<PathBuf, bool>,
    /// `(virtual, on_disk)` for each simulated directory move, in order.
    dir_moves: Vec<(PathBuf, PathBuf)>,
}

impl Simulation {
    fn exists(&self, path: &Path) -> bool {
        for ancestor in path.ancestors() {
            match self.state.get(ancestor) {
                Some(&exists) if ancestor == path => return exists,
                Some(false) => return false,
                _ => {}
            }
        }
        self.on_disk(path).symlink_metadata().is_ok()
    }

    fn on_disk(&self, path: &Path) -> PathBuf {
        let mut path = path.to_path_buf();
        for (virtual_path, real) in self.dir_moves.iter().rev() {
            if let Ok(rest) = path.strip_prefix(virtual_path) {
                path = real.join(rest);
            }
        }
        path
    }

    fn apply(&mut self, to: &Path, from: &Path, is_dir: bool) {
        if is_dir {
            self.dir_moves.push((from.to_path_buf(), self.on_disk(to)));
        }
        self.state.insert(to.to_path_buf(), false);
        self.state.insert(from.to_path_buf(), true);
    }
}

/// True if the parent directory lists `path`'s file name with this exact case.
fn has_exact_name(path: &Path) -> bool {
    let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else {
        return false;
    };
    fs::read_dir(parent)
        .map(|it| it.flatten().any(|e| e.file_name() == name))
        .unwrap_or(false)
}

/// Moves every file and directory in `record` back, newest change first, and
/// removes the directories it created if they are empty.
///
/// An entry already at its original path is skipped, so an interrupted undo
/// can be rerun. Any other conflict, or a path inside `.git`, fails before
/// anything moves. Failures after that are collected in the report.
pub fn undo(record: &ChangeRecord, dry_run: bool) -> crate::Result<UndoReport> {
    let base = Path::new(&record.base_dir);
    let mut report = UndoReport::default();
    let mut sim = Simulation::default();
    let mut plan = Vec::new();
    let mut problems = Vec::new();

    for change in record.changes.iter().rev() {
        let (from, to, is_dir) = match change {
            Change::DirectoryCreated { path } => {
                plan.push(Op::RemoveDir(base.join(path)));
                continue;
            }
            Change::FileMoved { from, to } => (base.join(from), base.join(to), false),
            Change::DirectoryRenamed { from, to } => (base.join(from), base.join(to), true),
            Change::FileRenamed {
                from,
                to,
                directory,
            } => {
                let dir = base.join(directory);
                (dir.join(from), dir.join(to), false)
            }
        };
        if crate::walk::in_git_dir(&from) || crate::walk::in_git_dir(&to) {
            problems.push(format!(
                "{} -> {}: .git is never modified",
                to.display(),
                from.display()
            ));
            continue;
        }
        match (sim.exists(&to), sim.exists(&from)) {
            (true, false) => {
                // Moves run in this order, so `to` is where the entry is by then.
                plan.push(Op::MoveBack {
                    to: to.clone(),
                    from: from.clone(),
                });
                sim.apply(&to, &from, is_dir);
            }
            (false, true) => report.already_undone += 1,
            // A case-only rename on a case-insensitive filesystem: both
            // spellings exist, so the name stored on disk decides.
            (true, true) if crate::rename::same_entry(&sim.on_disk(&to), &sim.on_disk(&from)) => {
                if has_exact_name(&sim.on_disk(&to)) {
                    plan.push(Op::MoveBack {
                        to: to.clone(),
                        from: from.clone(),
                    });
                    sim.apply(&to, &from, is_dir);
                } else {
                    report.already_undone += 1;
                }
            }
            (true, true) => problems.push(format!(
                "{} cannot move back: {} exists",
                to.display(),
                from.display()
            )),
            (false, false) => problems.push(format!(
                "{} is missing, so {} cannot be restored",
                to.display(),
                from.display()
            )),
        }
    }

    if !problems.is_empty() {
        anyhow::bail!(
            "nothing was moved; the record does not match the tree:\n  {}",
            problems.join("\n  ")
        );
    }

    for op in plan {
        match op {
            Op::MoveBack { to, from } => {
                if dry_run {
                    log::info!("Would move '{}' -> '{}'", to.display(), from.display());
                } else if let Err(e) = fs::rename(&to, &from) {
                    report
                        .errors
                        .push(format!("{} -> {}: {}", to.display(), from.display(), e));
                    continue;
                } else {
                    log::info!("Moved '{}' -> '{}'", to.display(), from.display());
                }
                report.moved_back += 1;
            }
            Op::RemoveDir(dir) => {
                if dir.symlink_metadata().is_err() {
                    continue;
                }
                if dry_run {
                    log::info!("Would remove directory '{}' if empty", dir.display());
                    continue;
                }
                match fs::remove_dir(&dir) {
                    Ok(()) => {
                        log::info!("Removed directory '{}'", dir.display());
                        report.dirs_removed += 1;
                    }
                    Err(e) => report.errors.push(format!(
                        "{}: not removed ({}). It holds files the record did not move.",
                        dir.display(),
                        e
                    )),
                }
            }
        }
    }

    Ok(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tree(files: &[&str]) -> tempfile::TempDir {
        let tmp = tempfile::tempdir().unwrap();
        for f in files {
            let p = tmp.path().join(f);
            fs::create_dir_all(p.parent().unwrap()).unwrap();
            fs::write(p, f).unwrap();
        }
        tmp
    }

    #[test]
    fn test_undo_reverses_group_moves_and_removes_created_dirs() {
        let tmp = tree(&["x/1.txt", "x/2.txt"]);
        let base = tmp.path();
        let mut record = ChangeRecord::new("group", base);
        record.add_directory_created("x");
        record.add_file_moved("x_1.txt", "x/1.txt");
        record.add_file_moved("x_2.txt", "x/2.txt");

        let report = undo(&record, false).unwrap();
        assert_eq!((report.moved_back, report.dirs_removed), (2, 1));
        assert!(report.errors.is_empty());
        assert_eq!(fs::read_to_string(base.join("x_1.txt")).unwrap(), "x/1.txt");
        assert!(!base.join("x").exists());
    }

    #[test]
    fn test_undo_follows_chains_and_directory_renames() {
        // a.txt -> b.txt -> c.txt, then D/F.txt -> D/f.txt, then D -> d.
        let tmp = tree(&["c.txt", "d/f.txt"]);
        let base = tmp.path();
        let mut record = ChangeRecord::new("p", base);
        record.add_file_moved("a.txt", "b.txt");
        record.add_file_moved("b.txt", "c.txt");
        record.add_file_moved("D/F.txt", "D/f.txt");
        record.add_directory_renamed("D", "d");

        let report = undo(&record, false).unwrap();
        assert!(report.errors.is_empty(), "{:?}", report.errors);
        assert_eq!(report.moved_back, 4);
        assert!(base.join("a.txt").exists());
        assert!(base.join("D/F.txt").exists());
        assert!(has_exact_name(&base.join("D")) && !has_exact_name(&base.join("d")));
    }

    #[test]
    fn test_conflict_refuses_before_anything_moves() {
        let tmp = tree(&["new1.txt", "new2.txt", "old2.txt"]);
        let base = tmp.path();
        let mut record = ChangeRecord::new("rename", base);
        record.add_file_moved("old1.txt", "new1.txt");
        record.add_file_moved("old2.txt", "new2.txt");

        let err = undo(&record, false).unwrap_err().to_string();
        assert!(err.contains("old2.txt exists"), "{err}");
        assert!(
            base.join("new1.txt").exists(),
            "nothing may move on conflict"
        );
    }

    #[test]
    fn test_case_only_rename_is_undone_then_skipped() {
        let tmp = tree(&["readme.md"]);
        let base = tmp.path();
        let mut record = ChangeRecord::new("rename", base);
        record.add_file_moved("README.md", "readme.md");

        let report = undo(&record, false).unwrap();
        assert_eq!(report.moved_back, 1, "{:?}", report.errors);
        assert!(has_exact_name(&base.join("README.md")));

        let report = undo(&record, false).unwrap();
        assert_eq!((report.moved_back, report.already_undone), (0, 1));
    }

    #[test]
    fn test_rerun_skips_entries_already_undone() {
        let tmp = tree(&["old1.txt", "new2.txt"]);
        let base = tmp.path();
        let mut record = ChangeRecord::new("rename", base);
        record.add_file_moved("old1.txt", "new1.txt");
        record.add_file_moved("old2.txt", "new2.txt");

        let report = undo(&record, false).unwrap();
        assert_eq!((report.moved_back, report.already_undone), (1, 1));
        assert!(base.join("old2.txt").exists());
    }

    #[test]
    fn test_git_paths_and_dry_run() {
        let tmp = tree(&["new.txt"]);
        let base = tmp.path();
        let mut record = ChangeRecord::new("rename", base);
        record.add_file_moved("old.txt", "new.txt");
        assert_eq!(undo(&record, true).unwrap().moved_back, 1);
        assert!(base.join("new.txt").exists(), "a dry run moves nothing");

        record.add_file_moved(".git/hooks/pre-commit", "x.sh");
        let err = undo(&record, false).unwrap_err().to_string();
        assert!(err.contains(".git is never modified"), "{err}");
    }

    #[test]
    fn test_nonempty_created_dir_is_kept_and_reported() {
        let tmp = tree(&["x/1.txt", "x/added.txt"]);
        let base = tmp.path();
        let mut record = ChangeRecord::new("group", base);
        record.add_directory_created("x");
        record.add_file_moved("x_1.txt", "x/1.txt");

        let report = undo(&record, false).unwrap();
        assert_eq!(report.moved_back, 1);
        assert_eq!(report.errors.len(), 1, "{:?}", report.errors);
        assert!(base.join("x/added.txt").exists());
    }
}
