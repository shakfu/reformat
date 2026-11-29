//! Safety tests: transformers must never modify version-control metadata,
//! and must not silently no-op on ordinary relative paths.
//!
//! These guard the invariant that `reformat` only ever touches the files a
//! user actually pointed it at. A transformer that walks into `.git/` can
//! destroy a repository irrecoverably, since renames are not journalled.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

fn binary() -> &'static str {
    env!("CARGO_BIN_EXE_reformat")
}

/// Runs a git command in `dir`, returning true on success.
fn git(dir: &Path, args: &[&str]) -> bool {
    Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_SYSTEM", "/dev/null")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

fn git_available() -> bool {
    Command::new("git")
        .arg("--version")
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Creates a repository with one committed file whose name and contents are
/// deliberately transformable (mixed case, trailing whitespace).
fn init_repo(dir: &Path) {
    assert!(git(dir, &["init", "-q"]), "git init failed");
    std::fs::write(dir.join("README.md"), "Title \ntext \n").unwrap();
    std::fs::write(dir.join("Notes.md"), "Body \n").unwrap();
    assert!(git(dir, &["add", "."]), "git add failed");
    assert!(
        git(
            dir,
            &[
                "-c",
                "user.email=test@example.com",
                "-c",
                "user.name=test",
                "commit",
                "-qm",
                "initial",
            ],
        ),
        "git commit failed"
    );
}

/// Asserts the repository is still intact and its metadata untouched.
fn assert_repo_intact(dir: &Path, what: &str) {
    for name in ["HEAD", "config", "index", "description"] {
        assert!(
            dir.join(".git").join(name).exists(),
            "{what}: .git/{name} is missing -- the repository metadata was modified"
        );
    }
    assert!(
        git(dir, &["rev-parse", "--git-dir"]),
        "{what}: `git rev-parse` failed -- the repository was destroyed"
    );
    assert!(
        git(dir, &["status", "--porcelain"]),
        "{what}: `git status` failed -- the repository was destroyed"
    );
}

/// Runs reformat with `args` from inside `dir`.
fn run(dir: &Path, args: &[&str]) -> std::process::Output {
    Command::new(binary())
        .args(args)
        .current_dir(dir)
        .output()
        .expect("failed to run reformat")
}

#[test]
fn test_rename_files_does_not_touch_git_metadata() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);

    run(dir, &["rename_files", "--to-uppercase", "."]);

    assert_repo_intact(dir, "rename_files --to-uppercase");
    // The rename must still have done its job on the tracked file.
    assert!(
        dir.join("README.MD").exists() || dir.join("README.md").exists(),
        "rename_files did nothing at all -- the test would pass vacuously"
    );
}

#[test]
fn test_default_command_does_not_touch_git_metadata() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);

    run(dir, &["-r", "."]);

    assert_repo_intact(dir, "default command (-r .)");
    // Confirm the pipeline actually ran, so the test cannot pass vacuously.
    assert_eq!(
        std::fs::read_to_string(dir.join("Notes.md")).unwrap(),
        "Body\n",
        "default command did not clean Notes.md"
    );
}

#[test]
fn test_convert_does_not_touch_git_metadata() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::write(dir.join("code.py"), "someName = 1\n").unwrap();

    // code.py is untracked, so the dirty-tree guard needs --allow-dirty.
    run(
        dir,
        &[
            "convert",
            "--from-camel",
            "--to-snake",
            "-r",
            "--allow-dirty",
            ".",
        ],
    );

    assert_repo_intact(dir, "convert --from-camel --to-snake");
    let converted = std::fs::read_to_string(dir.join("code.py")).unwrap();
    assert_eq!(
        converted, "some_name = 1\n",
        "convert did not process the target file -- the test would pass vacuously"
    );
}

#[test]
fn test_clean_does_not_touch_git_metadata() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);

    run(dir, &["clean", "-r", "."]);

    assert_repo_intact(dir, "clean");
}

#[test]
fn test_transformers_skip_build_directories() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();

    for vendored in ["node_modules", "target", "__pycache__", ".venv"] {
        let sub = dir.join(vendored);
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(sub.join("Vendored.md"), "text  \n").unwrap();
    }
    std::fs::write(dir.join("Own.md"), "text \n").unwrap();

    run(dir, &["rename_files", "--to-lowercase", "."]);
    run(dir, &["clean", "-r", "."]);

    for vendored in ["node_modules", "target", "__pycache__", ".venv"] {
        let sub = dir.join(vendored);
        assert!(
            sub.join("Vendored.md").exists(),
            "{vendored}/Vendored.md was renamed -- build directories must be skipped"
        );
        assert_eq!(
            std::fs::read_to_string(sub.join("Vendored.md")).unwrap(),
            "text  \n",
            "{vendored}/Vendored.md was cleaned -- build directories must be skipped"
        );
    }
    assert!(
        dir.join("own.md").exists(),
        "the tool skipped everything, including files it should have processed"
    );
}

/// `reformat clean .` is the most natural invocation of the tool and must not
/// be a silent no-op. The `.` component is not a hidden directory.
#[test]
fn test_relative_dot_path_is_processed() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join("a.txt"), "line1  \nline2  \n").unwrap();

    run(dir, &["clean", "-r", "."]);

    assert_eq!(
        std::fs::read_to_string(dir.join("a.txt")).unwrap(),
        "line1\nline2\n",
        "`clean .` did nothing -- a leading `.` path component must not be treated as hidden"
    );
}

/// An explicitly named hidden file is still skipped: the exclusion applies to
/// real directory names, not to `.` or `..` path components.
#[test]
fn test_explicit_hidden_file_is_still_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::write(dir.join(".hidden.txt"), "line1  \n").unwrap();

    run(dir, &["clean", ".hidden.txt"]);

    assert_eq!(
        std::fs::read_to_string(dir.join(".hidden.txt")).unwrap(),
        "line1  \n",
        "hidden files must be skipped even when named explicitly"
    );
}

fn names(dir: &Path) -> Vec<String> {
    let mut v: Vec<String> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .filter(|n| n != ".git")
        .collect();
    v.sort();
    v
}

/// Renames, groups, conversions and replacements over uncommitted work
/// cannot be separated from the user's edits or undone with git.
#[test]
fn test_destructive_commands_refuse_uncommitted_changes() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::write(dir.join("Notes.md"), "edited\n").unwrap();

    let out = run(dir, &["rename_files", "--to-uppercase", "."]);
    assert_eq!(out.status.code(), Some(2), "{:?}", out);
    assert!(String::from_utf8_lossy(&out.stderr).contains("Notes.md"));
    assert_eq!(names(dir), ["Notes.md", "README.md"]);

    let out = run(
        dir,
        &["replace", "-f", "edited", "--replace-with", "x", "."],
    );
    assert_eq!(out.status.code(), Some(2), "{:?}", out);
    assert_eq!(
        std::fs::read_to_string(dir.join("Notes.md")).unwrap(),
        "edited\n"
    );

    std::fs::write(
        dir.join("job.json"),
        r#"{"steps": ["replace"], "replace": {"patterns": [{"find": "edited", "replace": "x"}]}}"#,
    )
    .unwrap();
    let out = run(dir, &["--job", "job.json", "Notes.md"]);
    assert_eq!(out.status.code(), Some(2), "{:?}", out);

    // Previews and --allow-dirty still work.
    let out = run(
        dir,
        &[
            "replace",
            "-f",
            "edited",
            "--replace-with",
            "x",
            "--diff",
            ".",
        ],
    );
    assert!(out.status.success(), "{:?}", out);
    let out = run(dir, &["--job", "job.json", "--allow-dirty", "Notes.md"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(
        std::fs::read_to_string(dir.join("Notes.md")).unwrap(),
        "x\n"
    );

    // Before the subcommand, the flag was accepted and ignored.
    let out = run(
        dir,
        &[
            "--allow-dirty",
            "replace",
            "-f",
            "x",
            "--replace-with",
            "y",
            "Notes.md",
        ],
    );
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(
        std::fs::read_to_string(dir.join("Notes.md")).unwrap(),
        "y\n"
    );
}

#[test]
fn test_untracked_files_count_as_uncommitted() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::write(dir.join("new.py"), "someName = 1\n").unwrap();

    let out = run(dir, &["convert", "--from-camel", "--to-snake", "new.py"]);
    assert_eq!(out.status.code(), Some(2), "{:?}", out);
    assert_eq!(
        std::fs::read_to_string(dir.join("new.py")).unwrap(),
        "someName = 1\n"
    );
}

/// Only the paths a command touches are checked, and hygiene commands such
/// as `clean` are not guarded: pre-commit runs them on staged files.
#[test]
fn test_guard_scope() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::write(dir.join("Notes.md"), "edited \n").unwrap();

    let out = run(dir, &["rename_files", "--to-uppercase", "README.md"]);
    assert!(out.status.success(), "{:?}", out);

    let out = run(dir, &["clean", "Notes.md"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(
        std::fs::read_to_string(dir.join("Notes.md")).unwrap(),
        "edited\n"
    );
}

#[test]
fn test_group_refuses_uncommitted_changes() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::create_dir(dir.join("t")).unwrap();
    std::fs::write(dir.join("t/a_1.txt"), "x").unwrap();
    std::fs::write(dir.join("t/a_2.txt"), "x").unwrap();

    let out = run(dir, &["group", "--no-interactive", "t"]);
    assert_eq!(out.status.code(), Some(2), "{:?}", out);
    assert!(dir.join("t/a_1.txt").exists());

    let out = run(dir, &["group", "--no-interactive", "--allow-dirty", "t"]);
    assert!(out.status.success(), "{:?}", out);
    assert!(dir.join("t/a/a_1.txt").exists());
}

/// Scan directories typed at the interactive prompt are chosen after the
/// initial guard, so fixes to files with uncommitted changes are refused
/// at the point of applying them.
#[test]
fn test_interactive_group_refuses_to_fix_uncommitted_files() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let commit = |dir: &Path| {
        assert!(git(dir, &["add", "."]));
        assert!(git(
            dir,
            &[
                "-c",
                "user.email=t@example.com",
                "-c",
                "user.name=t",
                "commit",
                "-qm",
                "c"
            ],
        ));
    };
    let answer = |dir: &Path, extra: &[&str]| {
        let mut child = Command::new(binary())
            .args(["group", "--strip-prefix"])
            .args(extra)
            .arg("t")
            .current_dir(dir)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        // Scan? yes. Directories: src. Apply? yes.
        child
            .stdin
            .take()
            .unwrap()
            .write_all(b"y\nsrc\ny\n")
            .unwrap();
        child.wait_with_output().unwrap()
    };

    for (allow, expected) in [
        (false, "load(\"wbs_a.tmpl\") // edited\n"),
        (true, "load(\"wbs/a.tmpl\") // edited\n"),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path();
        assert!(git(dir, &["init", "-q"]));
        std::fs::create_dir_all(dir.join("t")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("t/wbs_a.tmpl"), "x").unwrap();
        std::fs::write(dir.join("t/wbs_b.tmpl"), "x").unwrap();
        std::fs::write(dir.join("src/main.go"), "load(\"wbs_a.tmpl\")\n").unwrap();
        commit(dir);
        std::fs::write(dir.join("src/main.go"), "load(\"wbs_a.tmpl\") // edited\n").unwrap();

        let extra: &[&str] = if allow { &["--allow-dirty"] } else { &[] };
        let out = answer(dir, extra);

        assert!(
            dir.join("t/wbs/a.tmpl").exists(),
            "the grouping itself should run"
        );
        assert_eq!(
            std::fs::read_to_string(dir.join("src/main.go")).unwrap(),
            expected
        );
        if allow {
            assert!(out.status.success(), "{:?}", out);
        } else {
            assert_eq!(out.status.code(), Some(2), "{:?}", out);
            assert!(String::from_utf8_lossy(&out.stderr).contains("apply_fixes"));
        }
    }
}

/// `.git` reached through `.` or a named symlink is still `.git`.
#[cfg(unix)]
#[test]
fn test_git_dir_reached_indirectly_is_never_modified() {
    let tmp = tempfile::tempdir().unwrap();
    let git_dir = tmp.path().join(".git");
    std::fs::create_dir(&git_dir).unwrap();
    std::fs::write(git_dir.join("description"), "text  \n").unwrap();
    std::os::unix::fs::symlink(".git/description", tmp.path().join("desc.txt")).unwrap();

    run(tmp.path(), &["clean", "desc.txt"]);
    run(&git_dir, &["clean", "--include", "*", "."]);
    run(&git_dir, &["rename_files", "--to-uppercase", "."]);

    assert_eq!(
        std::fs::read_to_string(git_dir.join("description")).unwrap(),
        "text  \n"
    );
}

/// Git cannot restore an ignored file, so a destructive run that reaches one
/// is refused: when it is named, or when `--no-ignore` walks to it.
#[test]
fn test_ignored_files_count_as_uncommitted() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::write(dir.join(".git/info/exclude"), "secret.txt\n").unwrap();
    std::fs::write(dir.join("secret.txt"), "foo\n").unwrap();

    let replace = ["replace", "-f", "foo", "--replace-with", "bar"];
    let named = run(
        dir,
        &[&replace[..], &["--include", "*.txt", "secret.txt"]].concat(),
    );
    let walked = run(
        dir,
        &[&replace[..], &["--no-ignore", "--include", "*.txt", "."]].concat(),
    );
    assert_eq!(named.status.code(), Some(2));
    assert_eq!(walked.status.code(), Some(2));
    assert_eq!(
        std::fs::read_to_string(dir.join("secret.txt")).unwrap(),
        "foo\n"
    );

    // A default walk skips the ignored file, so it is not refused.
    let out = run(dir, &["replace", "-f", "Title", "--replace-with", "T", "."]);
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// A git failure other than "not a repository" means the tree was not
/// checked, so the run is refused.
#[test]
fn test_git_failure_refuses_destructive_run() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    let bad = dir.join("bad.gitconfig");
    std::fs::write(&bad, "[core\n").unwrap();

    let out = Command::new(binary())
        .args(["replace", "-f", "Title", "--replace-with", "T", "README.md"])
        .current_dir(dir)
        .env("GIT_CONFIG_GLOBAL", &bad)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot check"));
    assert_eq!(
        std::fs::read_to_string(dir.join("README.md")).unwrap(),
        "Title \ntext \n"
    );
}

/// `apply_fixes` edits the referencing files, so it is guarded like `group`.
#[test]
fn test_apply_fixes_refuses_uncommitted_changes() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::create_dir_all(dir.join("t")).unwrap();
    std::fs::create_dir_all(dir.join("src")).unwrap();
    std::fs::write(dir.join("t/wbs_a.tmpl"), "x").unwrap();
    std::fs::write(dir.join("t/wbs_b.tmpl"), "x").unwrap();
    std::fs::write(dir.join("src/main.go"), "load(\"wbs_a.tmpl\")\n").unwrap();
    let grouped = run(
        dir,
        &[
            "group",
            "--no-interactive",
            "--allow-dirty",
            "--scope",
            "src",
            "t",
        ],
    );
    assert!(grouped.status.success(), "{:?}", grouped);

    let refused = run(dir, &["apply_fixes", "fixes.json"]);
    assert_eq!(refused.status.code(), Some(2));
    assert_eq!(
        std::fs::read_to_string(dir.join("src/main.go")).unwrap(),
        "load(\"wbs_a.tmpl\")\n"
    );
    let applied = run(dir, &["apply_fixes", "--allow-dirty", "fixes.json"]);
    assert!(applied.status.success(), "{:?}", applied);
}

/// The guard batches paths per repository. Each repository must still be
/// checked, and a name with glob characters must match only itself.
#[test]
fn test_guard_checks_each_repository_and_literal_names() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (one, two) = (tmp.path().join("one"), tmp.path().join("two"));
    for repo in [&one, &two] {
        std::fs::create_dir(repo).unwrap();
        init_repo(repo);
    }
    std::fs::write(one.join("a[1].txt"), "Title\n").unwrap();
    std::fs::write(one.join("a1.txt"), "Title\n").unwrap();
    assert!(git(&one, &["add", "."]));
    assert!(git(
        &one,
        &[
            "-c",
            "user.email=t@e.com",
            "-c",
            "user.name=t",
            "commit",
            "-qm",
            "m"
        ]
    ));

    // As a glob, `a[1].txt` also matches the dirty `a1.txt`.
    std::fs::write(one.join("a1.txt"), "Title edited\n").unwrap();
    let replace = ["replace", "-f", "Title", "--replace-with", "T"];
    let out = run(tmp.path(), &[&replace[..], &["one/a[1].txt"]].concat());
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(
        std::fs::read_to_string(one.join("a[1].txt")).unwrap(),
        "T\n"
    );
    assert!(git(&one, &["checkout", "--", "."]));

    // Clean paths in one repository must not hide changes in another.
    std::fs::write(two.join("Notes.md"), "edited\n").unwrap();
    let paths = ["one/README.md", "one/a1.txt", "two/Notes.md"];
    let out = run(tmp.path(), &[&replace[..], &paths].concat());
    assert_eq!(out.status.code(), Some(2), "{:?}", out);
    assert!(String::from_utf8_lossy(&out.stderr).contains("Notes.md"));
    assert_eq!(
        std::fs::read_to_string(one.join("a1.txt")).unwrap(),
        "Title\n"
    );
}

fn commit_all(dir: &Path) {
    assert!(git(dir, &["add", "."]), "git add failed");
    assert!(
        git(
            dir,
            &[
                "-c",
                "user.email=test@example.com",
                "-c",
                "user.name=test",
                "commit",
                "-qm",
                "more",
            ],
        ),
        "git commit failed"
    );
}

/// A preset arrives with the repository, so it must not be able to install a
/// tracked script as a git hook.
#[test]
fn test_rename_preset_cannot_move_files_into_git() {
    if !git_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::write(dir.join("pre-commit"), "#!/bin/sh\n").unwrap();
    std::fs::write(
        dir.join("reformat.json"),
        r#"{"fmt": {"steps": ["rename"], "rename": {"add_prefix": ".git/hooks/"}}}"#,
    )
    .unwrap();
    commit_all(dir);

    let output = Command::new(binary())
        .args(["-p", "fmt", "pre-commit"])
        .current_dir(dir)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(!dir.join(".git/hooks/pre-commit").exists());
    assert!(dir.join("pre-commit").exists());
}

#[test]
fn test_rename_flags_cannot_leave_the_directory() {
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir(dir.join("s")).unwrap();
    std::fs::write(dir.join("s/a.txt"), "x").unwrap();

    let output = Command::new(binary())
        .args(["rename_files", "--add-prefix", "../", "s"])
        .current_dir(dir)
        .output()
        .unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(dir.join("s/a.txt").exists());
    assert!(!dir.join("a.txt").exists());
}

/// Runs `replace old -> new` on `target` from `dir`.
#[cfg(unix)]
fn replace_old(dir: &Path, target: &str, extra: &[&str]) -> std::process::Output {
    Command::new(binary())
        .args(["replace", "--find", "old", "--replace-with", "new"])
        .args(extra)
        .arg(target)
        .current_dir(dir)
        .output()
        .unwrap()
}

/// Writes follow symbolic links, so the guard must check where they lead.
#[cfg(unix)]
#[test]
fn test_guard_follows_symlinks_into_another_repository() {
    use std::os::unix::fs::symlink;
    if !git_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = (tmp.path().join("a"), tmp.path().join("b"));
    for repo in [&a, &b] {
        std::fs::create_dir(repo).unwrap();
        init_repo(repo);
    }
    std::fs::create_dir(b.join("sub")).unwrap();
    std::fs::write(b.join("sub/f.txt"), "old\n").unwrap();
    commit_all(&b);
    std::fs::write(b.join("sub/f.txt"), "old mine\n").unwrap();
    std::fs::write(b.join("untracked.txt"), "old\n").unwrap();
    symlink(b.join("sub"), a.join("dirlink")).unwrap();
    symlink(b.join("untracked.txt"), a.join("filelink.txt")).unwrap();
    commit_all(&a);

    let output = replace_old(&a, "dirlink", &[]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        std::fs::read_to_string(b.join("sub/f.txt")).unwrap(),
        "old mine\n"
    );

    let output = replace_old(&a, "filelink.txt", &[]);
    assert_eq!(output.status.code(), Some(2));
    assert_eq!(
        std::fs::read_to_string(b.join("untracked.txt")).unwrap(),
        "old\n"
    );

    let output = replace_old(&a, "dirlink", &["--allow-dirty"]);
    assert!(output.status.success());
    assert_eq!(
        std::fs::read_to_string(b.join("sub/f.txt")).unwrap(),
        "new mine\n"
    );
}

/// A link that leaves the work tree for a plain directory reaches files git
/// cannot restore.
#[cfg(unix)]
#[test]
fn test_guard_refuses_symlink_out_of_the_work_tree() {
    if !git_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let (repo, plain) = (tmp.path().join("repo"), tmp.path().join("plain"));
    std::fs::create_dir(&repo).unwrap();
    std::fs::create_dir(&plain).unwrap();
    init_repo(&repo);
    std::fs::write(plain.join("f.txt"), "old\n").unwrap();
    std::os::unix::fs::symlink(&plain, repo.join("link")).unwrap();
    commit_all(&repo);

    let output = replace_old(&repo, "link", &[]);

    assert_eq!(output.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&output.stderr).contains("outside any git repository"));
    assert_eq!(
        std::fs::read_to_string(plain.join("f.txt")).unwrap(),
        "old\n"
    );
}

/// A clean tracked symlink to a clean file is not a reason to refuse.
#[cfg(unix)]
#[test]
fn test_guard_accepts_clean_symlink_inside_the_repository() {
    if !git_available() {
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::write(dir.join("f.txt"), "old\n").unwrap();
    std::os::unix::fs::symlink("f.txt", dir.join("link.txt")).unwrap();
    commit_all(dir);

    let output = replace_old(dir, "link.txt", &[]);

    assert!(output.status.success());
    assert_eq!(std::fs::read_to_string(dir.join("f.txt")).unwrap(), "new\n");
}

/// A directory that cannot be read must not cost the record of earlier moves.
#[cfg(unix)]
#[test]
fn test_group_keeps_record_when_a_directory_cannot_be_read() {
    use std::os::unix::fs::PermissionsExt;
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    std::fs::create_dir_all(dir.join("z/y")).unwrap();
    std::fs::create_dir(dir.join("a")).unwrap();
    for f in ["z/y/q_1.txt", "z/y/q_2.txt", "a/r_1.txt", "a/r_2.txt"] {
        std::fs::write(dir.join(f), "x").unwrap();
    }
    let locked = dir.join("a");
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
    if std::fs::read_dir(&locked).is_ok() {
        // Running as root: permissions do not apply.
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    let output = Command::new(binary())
        .args(["group", ".", "-r", "--no-interactive"])
        .current_dir(dir)
        .output()
        .unwrap();
    std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();

    assert_eq!(output.status.code(), Some(2));
    assert!(dir.join("z/y/q/q_1.txt").exists());
    let record = std::fs::read_to_string(dir.join("changes.json")).unwrap();
    assert!(record.contains("q_1.txt"), "{record}");
}

#[test]
fn test_staged_and_changed_take_the_file_list_from_git() {
    if !git_available() {
        eprintln!("skipping: git not available");
        return;
    }
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path();
    init_repo(dir);
    std::fs::create_dir(dir.join("sub")).unwrap();
    std::fs::write(dir.join("sub/staged.txt"), "s \n").unwrap();
    std::fs::write(dir.join("untracked.txt"), "u \n").unwrap();
    std::fs::write(dir.join(".hidden.txt"), "h \n").unwrap();
    assert!(git(dir, &["add", "sub/staged.txt", ".hidden.txt"]));

    // Run from a subdirectory: the lists cover the whole repository.
    let out = run(
        &dir.join("sub"),
        &["clean", "--check", "--format", "json", "--staged"],
    );
    assert_eq!(out.status.code(), Some(1), "{:?}", out);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<&str> = doc["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["staged.txt"], "hidden files need --hidden");

    let out = run(dir, &["clean", "--check", "--format", "json", "--changed"]);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap();
    let paths: Vec<&str> = doc["changed"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["path"].as_str().unwrap())
        .collect();
    assert_eq!(paths, ["sub/staged.txt", "untracked.txt"]);

    // README.md and Notes.md are committed and unchanged, so not listed.
    let out = run(dir, &["clean", "--staged", "README.md"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(
        std::fs::read_to_string(dir.join("README.md")).unwrap(),
        "Title \ntext \n"
    );

    let out = run(dir, &["clean", "--staged"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(
        std::fs::read_to_string(dir.join("sub/staged.txt")).unwrap(),
        "s\n"
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("untracked.txt")).unwrap(),
        "u \n"
    );
}
