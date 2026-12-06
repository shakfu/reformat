//! CI and editor workflow features: `--check`, `--diff`, multiple paths,
//! file selection, end-of-file fixes and `.editorconfig`.

use std::fs;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_reformat"))
        .args(args)
        .current_dir(dir)
        .output()
        .expect("failed to run reformat")
}

/// Runs reformat with `input` on stdin.
fn run_stdin(dir: &Path, args: &[&str], input: &[u8]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_reformat"))
        .args(args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .expect("failed to run reformat");
    child.stdin.take().unwrap().write_all(input).unwrap();
    child.wait_with_output().unwrap()
}

fn stdout(out: &Output) -> String {
    String::from_utf8_lossy(&out.stdout).into_owned()
}

fn fixture(files: &[(&str, &str)]) -> tempfile::TempDir {
    let tmp = tempfile::Builder::new()
        .prefix("reformat-workflow-")
        .tempdir()
        .unwrap();
    for (name, content) in files {
        let path = tmp.path().join(name);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    tmp
}

fn read(dir: &Path, name: &str) -> String {
    fs::read_to_string(dir.join(name)).unwrap()
}

#[test]
fn test_check_exits_1_when_changes_are_pending_and_writes_nothing() {
    let tmp = fixture(&[("dirty.py", "x  \n"), ("clean.py", "y\n")]);
    let dir = tmp.path();

    let out = run(dir, &["clean", "--check", "."]);
    assert_eq!(out.status.code(), Some(1), "{:?}", out);
    assert_eq!(read(dir, "dirty.py"), "x  \n");

    let out = run(dir, &["clean", "--check", "clean.py"]);
    assert_eq!(out.status.code(), Some(0), "{:?}", out);
}

#[test]
fn test_check_applies_to_pipelines_and_renames() {
    let tmp = fixture(&[("Upper.txt", "a  \n")]);
    let dir = tmp.path();
    fs::write(dir.join("job.json"), r#"{"steps": ["clean"]}"#).unwrap();

    assert_eq!(
        run(dir, &["--job", "job.json", "--check", "."])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(
        run(dir, &["rename_files", "--to-lowercase", "--check", "."])
            .status
            .code(),
        Some(1)
    );
    assert_eq!(run(dir, &["--check", "."]).status.code(), Some(1));

    let names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(names.contains(&"Upper.txt".to_string()), "{:?}", names);
    assert_eq!(read(dir, "Upper.txt"), "a  \n");
}

#[test]
fn test_errors_exit_2() {
    let tmp = fixture(&[]);
    let out = run(tmp.path(), &["clean", "--check", "missing.py"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn test_diff_prints_unified_diff_and_writes_nothing() {
    let tmp = fixture(&[("a.py", "keep\nx  \n")]);
    let dir = tmp.path();

    let out = run(dir, &["clean", "--diff", "a.py"]);
    assert!(out.status.success(), "{:?}", out);
    let text = stdout(&out);
    assert!(text.contains("--- a/a.py"), "{}", text);
    assert!(text.contains("+++ b/a.py"), "{}", text);
    assert!(text.contains("-x  \n+x\n"), "{}", text);
    assert_eq!(read(dir, "a.py"), "keep\nx  \n");
}

#[test]
fn test_diff_shows_line_ending_changes_and_combines_steps() {
    let tmp = fixture(&[("a.txt", "q  \n")]);
    let dir = tmp.path();
    fs::write(
        dir.join("job.json"),
        r#"{"steps": ["endings", "clean"], "endings": {"style": "crlf"}}"#,
    )
    .unwrap();

    let out = run(dir, &["--job", "job.json", "--diff", "a.txt"]);
    let text = stdout(&out);
    // One diff for the file, reflecting both steps.
    assert_eq!(text.matches("+++ b/a.txt").count(), 1, "{}", text);
    assert!(text.contains("+q\\r\n"), "{}", text);
}

#[test]
fn test_multiple_paths() {
    let tmp = fixture(&[("a.py", "a  \n"), ("b.md", "b \n"), ("c.py", "c  \n")]);
    let dir = tmp.path();

    let out = run(dir, &["clean", "a.py", "b.md"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a.py"), "a\n");
    assert_eq!(read(dir, "b.md"), "b\n");
    assert_eq!(read(dir, "c.py"), "c  \n");
}

#[test]
fn test_missing_path_aborts_before_any_file_is_changed() {
    let tmp = fixture(&[("a.py", "a  \n")]);
    let dir = tmp.path();

    let out = run(dir, &["clean", "a.py", "missing.py"]);
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(read(dir, "a.py"), "a  \n");
}

#[test]
fn test_include_reaches_extensionless_and_hidden_files() {
    let tmp = fixture(&[
        ("Makefile", "all:  \n"),
        (".github/ci.yml", "on: push  \n"),
        ("a.py", "a  \n"),
    ]);
    let dir = tmp.path();

    // Without --hidden, .github is not walked even when a glob matches.
    let out = run(
        dir,
        &["clean", "--include", "Makefile", "--include", "*.yml", "."],
    );
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "Makefile"), "all:\n");
    assert_eq!(read(dir, ".github/ci.yml"), "on: push  \n");
    assert_eq!(
        read(dir, "a.py"),
        "a  \n",
        "--include must restrict selection"
    );

    let out = run(dir, &["clean", "--hidden", "--include", "*.yml", "."]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, ".github/ci.yml"), "on: push\n");
}

#[test]
fn test_exclude_glob() {
    let tmp = fixture(&[("src/a.py", "a  \n"), ("third_party/b.py", "b  \n")]);
    let dir = tmp.path();

    assert!(run(dir, &["clean", "--exclude", "third_party", "."])
        .status
        .success());
    assert_eq!(read(dir, "src/a.py"), "a\n");
    assert_eq!(read(dir, "third_party/b.py"), "b  \n");
}

/// `--exclude DIR` also covers files inside DIR that are named directly, as
/// a pre-commit hook names them.
#[test]
fn test_exclude_applies_to_named_files_in_excluded_directories() {
    let tmp = fixture(&[("vendor/lib/b.py", "b  \n"), ("src/a.py", "a  \n")]);
    let dir = tmp.path();

    let out = run(
        dir,
        &[
            "clean",
            "--exclude",
            "vendor",
            "vendor/lib/b.py",
            "src/a.py",
        ],
    );
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "vendor/lib/b.py"), "b  \n");
    assert_eq!(read(dir, "src/a.py"), "a\n");
}

#[test]
fn test_gitignore_is_respected_unless_no_ignore() {
    let tmp = fixture(&[
        (".gitignore", "generated.py\n"),
        ("generated.py", "g  \n"),
        ("src.py", "s  \n"),
        ("build/out.py", "o  \n"),
    ]);
    let dir = tmp.path();
    fs::create_dir(dir.join(".git")).unwrap();

    assert!(run(dir, &["clean", "."]).status.success());
    assert_eq!(read(dir, "src.py"), "s\n");
    assert_eq!(read(dir, "generated.py"), "g  \n");
    assert_eq!(read(dir, "build/out.py"), "o  \n");

    assert!(run(dir, &["clean", "--no-ignore", "."]).status.success());
    assert_eq!(read(dir, "generated.py"), "g\n");
    assert_eq!(read(dir, "build/out.py"), "o\n");
}

#[test]
fn test_group_leaves_gitignored_files_alone() {
    let tmp = fixture(&[
        (".gitignore", "gen_*\n"),
        ("gen_a.txt", ""),
        ("gen_b.txt", ""),
        ("src_a.txt", ""),
        ("src_b.txt", ""),
        ("sub/gen_c.txt", ""),
        ("sub/gen_d.txt", ""),
    ]);
    let dir = tmp.path();
    fs::create_dir(dir.join(".git")).unwrap();

    let preview = run(dir, &["group", "--preview", "-r", "."]);
    assert!(!stdout(&preview).contains("gen_a.txt"), "{:?}", preview);

    let out = run(dir, &["group", "--no-interactive", "-r", "."]);
    assert!(out.status.success(), "{:?}", out);
    assert!(dir.join("src/src_a.txt").exists());
    for name in ["gen_a.txt", "gen_b.txt", "sub/gen_c.txt", "sub/gen_d.txt"] {
        assert!(dir.join(name).exists(), "{name} was moved");
    }
}

#[test]
fn test_no_ignore_and_hidden_never_touch_git_metadata() {
    let tmp = fixture(&[(".git/config", "[core]  \n"), ("a.txt", "a  \n")]);
    let dir = tmp.path();

    let out = run(
        dir,
        &["clean", "--hidden", "--no-ignore", "--include", "*", "."],
    );
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a.txt"), "a\n");
    assert_eq!(read(dir, ".git/config"), "[core]  \n");
}

#[test]
fn test_clean_end_of_file_flags() {
    let tmp = fixture(&[("a.txt", "a\n\n\n"), ("b.txt", "b"), ("c.txt", "c\n\n")]);
    let dir = tmp.path();

    let out = run(
        dir,
        &[
            "clean",
            "--final-newline",
            "--trim-blank-lines",
            "a.txt",
            "b.txt",
        ],
    );
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a.txt"), "a\n");
    assert_eq!(read(dir, "b.txt"), "b\n");

    // Off by default.
    assert!(run(dir, &["clean", "c.txt"]).status.success());
    assert_eq!(read(dir, "c.txt"), "c\n\n");
}

#[test]
fn test_clean_end_of_file_options_in_a_job() {
    let tmp = fixture(&[("a.md", "a")]);
    let dir = tmp.path();
    fs::write(
        dir.join("job.json"),
        r#"{"steps": ["clean"], "clean": {"insert_final_newline": true}}"#,
    )
    .unwrap();

    assert!(run(dir, &["--job", "job.json", "a.md"]).status.success());
    assert_eq!(read(dir, "a.md"), "a\n");
}

#[test]
fn test_editorconfig_command() {
    let tmp = fixture(&[
        (
            ".editorconfig",
            "root = true\n\n[*]\ntrim_trailing_whitespace = true\ninsert_final_newline = true\n\
             end_of_line = lf\nindent_style = space\nindent_size = 4\n\n\
             [*.md]\ntrim_trailing_whitespace = false\n\n[Makefile]\nindent_style = tab\n",
        ),
        ("a.txt", "x  \r\n\ty"),
        ("notes.md", "keep  "),
        ("Makefile", "all:\n\techo  \n"),
    ]);
    let dir = tmp.path();

    let check = run(dir, &["editorconfig", "--check", "."]);
    assert_eq!(check.status.code(), Some(1), "{:?}", check);

    let out = run(dir, &["editorconfig", "."]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a.txt"), "x\n\ty\n", "indent is opt-in");
    assert_eq!(read(dir, "notes.md"), "keep  \n");
    assert_eq!(read(dir, "Makefile"), "all:\n\techo\n");

    assert!(run(dir, &["editorconfig", "--indent", "a.txt"])
        .status
        .success());
    assert_eq!(read(dir, "a.txt"), "x\n    y\n");

    assert_eq!(
        run(dir, &["editorconfig", "--check", "."]).status.code(),
        Some(0)
    );
}

/// A hidden file name, such as the pre-commit config a hook passes, needs
/// `--hidden`, whether named directly or reached by walking.
#[test]
fn test_hidden_flag_reaches_dotfiles() {
    let tmp = fixture(&[(".pre-commit-config.yaml", "repos:  \n")]);
    let dir = tmp.path();

    let without = run(dir, &["clean", "--include", "*", ".pre-commit-config.yaml"]);
    assert!(without.status.success(), "{:?}", without);
    assert_eq!(read(dir, ".pre-commit-config.yaml"), "repos:  \n");

    let named = run(
        dir,
        &[
            "clean",
            "--hidden",
            "--include",
            "*",
            ".pre-commit-config.yaml",
        ],
    );
    assert!(named.status.success(), "{:?}", named);
    assert_eq!(read(dir, ".pre-commit-config.yaml"), "repos:\n");

    fs::write(dir.join(".pre-commit-config.yaml"), "repos:  \n").unwrap();
    assert!(run(dir, &["clean", "--hidden", "--include", "*.yaml", "."])
        .status
        .success());
    assert_eq!(read(dir, ".pre-commit-config.yaml"), "repos:\n");
}

/// The entries in `.pre-commit-hooks.yaml`, run as pre-commit runs them:
/// split into arguments with no shell, followed by the staged file names.
#[test]
fn test_pre_commit_hook_entries() {
    let manifest = include_str!("../../.pre-commit-hooks.yaml");
    let entries: Vec<&str> = manifest
        .lines()
        .filter_map(|l| l.trim().strip_prefix("entry: "))
        .map(|e| e.trim_matches('"'))
        .collect();
    assert_eq!(entries.len(), 4, "{:?}", entries);

    let tmp = fixture(&[
        (
            ".editorconfig",
            "root = true\n[*]\ninsert_final_newline = true\n",
        ),
        ("Makefile", "all:  \n\n\n"),
        (".pre-commit-config.yaml", "repos: []  \r\n"),
        ("notes.md", "done \u{2705}\n"),
        ("c.txt", "z"),
        // Parsed as --dry-run unless the entry ends in `--`.
        ("-d", "x  "),
    ]);
    let dir = tmp.path();
    let files = [
        "Makefile",
        ".pre-commit-config.yaml",
        "notes.md",
        "c.txt",
        "-d",
    ];

    for entry in &entries {
        let mut args: Vec<&str> = entry.split_whitespace().collect();
        assert_eq!(args.remove(0), "reformat");
        args.extend(files);
        let out = run(dir, &args);
        assert!(out.status.success(), "{}: {:?}", entry, out);
    }

    assert_eq!(read(dir, "Makefile"), "all:\n");
    assert_eq!(read(dir, ".pre-commit-config.yaml"), "repos: []\n");
    assert_eq!(read(dir, "notes.md"), "done [x]\n");
    assert_eq!(read(dir, "c.txt"), "z\n");
    assert_eq!(read(dir, "-d"), "x\n");
}

// ---------------------------------------------------------------------------
// stdin/stdout mode
// ---------------------------------------------------------------------------

#[test]
fn test_stdin_filename_writes_result_to_stdout_only() {
    let tmp = fixture(&[]);
    let dir = tmp.path();

    let out = run_stdin(dir, &["clean", "--stdin-filename", "a.py"], b"x  \r\ny\t\n");
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(out.stdout, b"x\r\ny\n");
    // Log lines must not corrupt the content on stdout.
    assert!(String::from_utf8_lossy(&out.stderr).contains("Cleaned"));
    assert!(
        fs::read_dir(dir).unwrap().next().is_none(),
        "a file was written"
    );
}

#[test]
fn test_stdin_unselected_content_passes_through() {
    let tmp = fixture(&[]);
    let dir = tmp.path();

    // No step accepts the extension.
    let out = run_stdin(dir, &["clean", "--stdin-filename", "a.bin"], b"x  \n");
    assert_eq!(out.stdout, b"x  \n");

    // Excluded by glob.
    let out = run_stdin(
        dir,
        &[
            "clean",
            "--exclude",
            "vendor",
            "--stdin-filename",
            "vendor/a.py",
        ],
        b"x  \n",
    );
    assert_eq!(out.stdout, b"x  \n");

    // Hidden unless --hidden.
    let out = run_stdin(
        dir,
        &["clean", "--include", "*", "--stdin-filename", ".env"],
        b"x  \n",
    );
    assert_eq!(out.stdout, b"x  \n");
    let out = run_stdin(
        dir,
        &[
            "clean",
            "--hidden",
            "--include",
            "*",
            "--stdin-filename",
            ".env",
        ],
        b"x  \n",
    );
    assert_eq!(out.stdout, b"x\n");
}

#[test]
fn test_stdin_check_and_diff() {
    let tmp = fixture(&[]);
    let dir = tmp.path();

    let out = run_stdin(
        dir,
        &["clean", "--check", "--stdin-filename", "a.py"],
        b"x  \n",
    );
    assert_eq!(out.status.code(), Some(1));
    assert!(out.stdout.is_empty());

    let out = run_stdin(
        dir,
        &["clean", "--check", "--stdin-filename", "a.py"],
        b"x\n",
    );
    assert_eq!(out.status.code(), Some(0));

    let out = run_stdin(
        dir,
        &["clean", "--diff", "--stdin-filename", "a.py"],
        b"x  \n",
    );
    assert!(out.status.success());
    assert_eq!(
        stdout(&out),
        "--- a/a.py\n+++ b/a.py\n@@ -1 +1 @@\n-x  \n+x\n"
    );
}

#[test]
fn test_stdin_with_default_command_job_and_editorconfig() {
    let tmp = fixture(&[
        (
            ".editorconfig",
            "root = true\n[*.txt]\ninsert_final_newline = true\n",
        ),
        (
            "job.json",
            r#"{"steps": ["endings", "clean"], "endings": {"style": "crlf"}}"#,
        ),
    ]);
    let dir = tmp.path();

    let out = run_stdin(
        dir,
        &["--stdin-filename", "n.md"],
        "done \u{2705} \n".as_bytes(),
    );
    assert_eq!(stdout(&out), "done [x]\n");

    let out = run_stdin(
        dir,
        &["--job", "job.json", "--stdin-filename", "a.txt"],
        b"a  \n",
    );
    assert_eq!(out.stdout, b"a\r\n");

    let out = run_stdin(dir, &["editorconfig", "--stdin-filename", "f.txt"], b"z");
    assert_eq!(out.stdout, b"z\n");
}

#[test]
fn test_stdin_rejects_path_steps_and_a_stdin_job() {
    let tmp = fixture(&[]);
    let dir = tmp.path();

    let out = run_stdin(
        dir,
        &[
            "rename_files",
            "--to-lowercase",
            "--stdin-filename",
            "A.txt",
        ],
        b"x",
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot read stdin"));

    let out = run_stdin(dir, &["--job", "-", "--stdin-filename", "a.py"], b"{}");
    assert_eq!(out.status.code(), Some(2));

    let out = run(dir, &["clean", "--stdin-filename", "a.py", "a.py"]);
    assert!(!out.status.success(), "paths and --stdin-filename conflict");
}

#[test]
fn test_diff_output_is_not_mixed_with_log_lines() {
    let tmp = fixture(&[("a.py", "x  \n")]);
    let out = run(tmp.path(), &["clean", "--diff", "."]);
    let text = stdout(&out);
    assert!(text.starts_with("--- a/"), "{}", text);
    assert!(!text.contains("Would clean"), "{}", text);
}

// ---------------------------------------------------------------------------
// replace: repeated pairs, --literal, --ignore-case
// ---------------------------------------------------------------------------

#[test]
fn test_replace_pairs_literal_and_ignore_case() {
    let tmp = fixture(&[("a.txt", "foo.bar(x) Foo $1\n")]);
    let dir = tmp.path();

    let out = run(
        dir,
        &[
            "replace",
            "-f",
            "foo.bar(",
            "--replace-with",
            "baz($1",
            "-f",
            "foo",
            "--replace-with",
            "qux",
            "--literal",
            "-i",
            "a.txt",
        ],
    );
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a.txt"), "baz($1x) qux $1\n");
}

#[test]
fn test_replace_pairs_apply_in_order_as_regexes() {
    let tmp = fixture(&[("a.txt", "a1 b2\n")]);
    let dir = tmp.path();

    let out = run(
        dir,
        &[
            "replace",
            "-f",
            r"a(\d)",
            "--replace-with",
            "b$1",
            "-f",
            "b",
            "--replace-with",
            "c",
            "a.txt",
        ],
    );
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a.txt"), "c1 c2\n");
}

#[test]
fn test_replace_unpaired_find_is_an_error() {
    let tmp = fixture(&[("a.txt", "a\n")]);
    let dir = tmp.path();
    let out = run(
        dir,
        &[
            "replace",
            "-f",
            "a",
            "-f",
            "b",
            "--replace-with",
            "c",
            "a.txt",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert_eq!(read(dir, "a.txt"), "a\n");
}

#[test]
fn test_replace_pattern_options_in_a_job() {
    let tmp = fixture(&[
        ("a.txt", "x.y X.Y\n"),
        (
            "job.json",
            r#"{"steps": ["replace"], "replace": {"patterns": [{"find": "x.y", "replace": "z", "literal": true, "ignore_case": true}]}}"#,
        ),
    ]);
    let dir = tmp.path();
    assert!(run(dir, &["--job", "job.json", "a.txt"]).status.success());
    assert_eq!(read(dir, "a.txt"), "z z\n");
}

// ---------------------------------------------------------------------------
// Config lookup and the presets listing
// ---------------------------------------------------------------------------

#[test]
fn test_preset_found_from_target_path_and_listed() {
    let tmp = fixture(&[
        (
            "project/reformat.json",
            r#"{"tidy": {"steps": ["clean", "endings"]}, "a": {"steps": ["emojis"]}}"#,
        ),
        ("project/src/a.py", "q  \n"),
        ("elsewhere/.keep", ""),
    ]);
    let dir = tmp.path();
    let elsewhere = dir.join("elsewhere");

    let out = run(&elsewhere, &["-p", "tidy", "../project/src"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "project/src/a.py"), "q\n");

    let out = run(&elsewhere, &["presets"]);
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("--config"));

    let out = run(
        &elsewhere,
        &["presets", "--config", "../project/reformat.json"],
    );
    assert!(out.status.success(), "{:?}", out);
    let text = stdout(&out);
    assert!(
        text.contains("  a: emojis\n  tidy: clean, endings\n"),
        "{}",
        text
    );
}

#[test]
fn test_config_flag_selects_the_file() {
    let tmp = fixture(&[
        ("reformat.json", r#"{"p": {"steps": ["emojis"]}}"#),
        ("other.json", r#"{"p": {"steps": ["clean"]}}"#),
        ("a.md", "x \n"),
    ]);
    let dir = tmp.path();

    assert!(run(dir, &["--config", "other.json", "-p", "p", "a.md"])
        .status
        .success());
    assert_eq!(read(dir, "a.md"), "x\n");
}

// ---------------------------------------------------------------------------
// Completions and man pages
// ---------------------------------------------------------------------------

#[test]
fn test_completions_for_each_shell() {
    let tmp = fixture(&[]);
    for shell in ["bash", "zsh", "fish", "powershell", "elvish"] {
        let out = run(tmp.path(), &["completions", shell]);
        assert!(out.status.success(), "{}: {:?}", shell, out);
        let text = stdout(&out);
        assert!(
            text.contains("editorconfig"),
            "{} completions miss a subcommand",
            shell
        );
        assert!(
            text.contains("stdin-filename"),
            "{} completions miss a flag",
            shell
        );
    }
}

#[test]
fn test_man_page_to_stdout_and_directory() {
    let tmp = fixture(&[]);
    let dir = tmp.path();

    let out = run(dir, &["man"]);
    assert!(out.status.success());
    assert!(stdout(&out).contains(".TH reformat 1"));

    let out = run(dir, &["man", "--out-dir", "pages"]);
    assert!(out.status.success(), "{:?}", out);
    for page in ["reformat.1", "reformat-clean.1", "reformat-replace.1"] {
        assert!(dir.join("pages").join(page).exists(), "{} missing", page);
    }
}

/// A section with a `/` applies whichever directory the path is given from.
#[test]
fn test_editorconfig_path_sections_match_relative_paths() {
    let tmp = fixture(&[
        (
            ".editorconfig",
            "root = true\n\n[sub/*.txt]\ntrim_trailing_whitespace = true\n",
        ),
        ("sub/x.txt", "a  \n"),
    ]);
    let sub = tmp.path().join("sub");
    let check = run(&sub, &["editorconfig", "--check", "x.txt"]);
    assert_eq!(check.status.code(), Some(1), "{:?}", check);
    let stdin = run_stdin(
        &sub,
        &["editorconfig", "--stdin-filename", "x.txt"],
        b"a  \n",
    );
    assert_eq!(stdout(&stdin), "a\n");
}

/// An unreadable `.editorconfig` fails the run instead of passing `--check`.
#[test]
fn test_malformed_editorconfig_fails_check() {
    let tmp = fixture(&[
        (".editorconfig", "root = true\n[*]\ngarbage\n"),
        ("x.txt", "a  \n"),
    ]);
    let check = run(tmp.path(), &["editorconfig", "--check", "."]);
    assert_eq!(check.status.code(), Some(2), "{:?}", check);
}

/// A reader that closes the pipe early, as `head` does, does not turn a
/// failed `--check` into success.
#[test]
fn test_check_diff_into_closed_pipe_exits_1() {
    // Larger than a pipe buffer, so the write fails once the reader is gone.
    let line = format!("{}  \n", "x".repeat(10_000));
    let tmp = fixture(&[("a.txt", &line.repeat(20))]);
    let mut child = Command::new(env!("CARGO_BIN_EXE_reformat"))
        .args(["clean", "--check", "--diff", "."])
        .current_dir(tmp.path())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    drop(child.stdout.take());
    assert_eq!(child.wait().unwrap().code(), Some(1));
}

#[test]
fn test_todo_restructures_only_todo_files() {
    let tmp = fixture(&[
        ("TODO.md", "# Tasks\n\n## Parser\n\n- fix a\n"),
        ("sub/todo.md", "## High\n\n- [ ] b\n"),
        ("README.md", "## Parser\n\n- fix a\n"),
    ]);
    let dir = tmp.path();

    let check = run(dir, &["todo", "--check", "."]);
    assert_eq!(check.status.code(), Some(1), "{:?}", check);
    assert_eq!(read(dir, "TODO.md"), "# Tasks\n\n## Parser\n\n- fix a\n");

    let out = run(
        dir,
        &["todo", "--allow-dirty", "--default-priority", "low", "."],
    );
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(
        read(dir, "TODO.md"),
        "# TODO\n\n## Critical\n\n## High\n\n## Medium\n\n## Low\n\n### Parser\n\n- [ ] fix a\n"
    );
    assert!(read(dir, "sub/todo.md").starts_with("# TODO\n\n## Critical\n\n## High\n\n- [ ] b\n"));
    assert_eq!(read(dir, "README.md"), "## Parser\n\n- fix a\n");
    assert_eq!(run(dir, &["todo", "--check", "."]).status.code(), Some(0));
}

#[test]
fn test_todo_rejects_extensions() {
    let tmp = fixture(&[("TODO.md", "")]);
    let out = run(tmp.path(), &["todo", "-e", "md", "."]);
    assert_eq!(out.status.code(), Some(2), "{:?}", out);
}

#[test]
fn test_init_creates_todo_and_never_overwrites() {
    let tmp = fixture(&[("a/todo.md", "keep\n"), ("b/x.txt", "")]);
    let dir = tmp.path();

    let dry = run(dir, &["init", "--todo", "--dry-run", "b"]);
    assert!(dry.status.success(), "{:?}", dry);
    assert!(!dir.join("b/TODO.md").exists());

    let out = run(dir, &["init", "--todo", "a", "b"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a/todo.md"), "keep\n");
    assert_eq!(read(dir, "b/TODO.md"), reformat_core::todo::SKELETON);
    // The skeleton is already in the format `todo` writes.
    assert_eq!(run(dir, &["todo", "--check", "b"]).status.code(), Some(0));

    // A bad path fails the run before any file is written.
    fs::create_dir(dir.join("c")).unwrap();
    let bad = run(dir, &["init", "--todo", "c", "missing"]);
    assert_eq!(bad.status.code(), Some(2), "{:?}", bad);
    assert!(!dir.join("c/TODO.md").exists());

    // `init` needs a target; it does not default to one.
    let bare = run(dir, &["init", "c"]);
    assert_eq!(bare.status.code(), Some(2), "{:?}", bare);
    assert!(!dir.join("c/TODO.md").exists());
}

#[test]
fn test_preset_runs_one_step_type_twice_with_different_configs() {
    let tmp = fixture(&[
        ("a.rs", "fn a() {}\n"),
        ("b.py", "b = 1\n"),
        ("skip/c.rs", "fn c() {}\n"),
        (
            "reformat.json",
            r##"{"lic": {"exclude": ["skip"], "steps": [
                {"use": "header", "text": "// L", "file_extensions": [".rs"]},
                {"use": "header", "text": "# L", "file_extensions": [".py"]}
            ]}}"##,
        ),
    ]);
    let dir = tmp.path();
    let out = run(dir, &["-p", "lic", "."]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a.rs"), "// L\n\nfn a() {}\n");
    assert_eq!(read(dir, "b.py"), "# L\n\nb = 1\n");
    assert_eq!(
        read(dir, "skip/c.rs"),
        "fn c() {}\n",
        "preset exclude applies"
    );
}

#[test]
fn test_preset_level_extensions_apply_to_steps_without_their_own() {
    let tmp = fixture(&[
        ("a.txt", "x  \n"),
        ("b.cfg", "y  \n"),
        (
            "reformat.json",
            r#"{"p": {"steps": ["clean"], "file_extensions": ["cfg"]}}"#,
        ),
    ]);
    let dir = tmp.path();
    let out = run(dir, &["-p", "p", "."]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a.txt"), "x  \n");
    assert_eq!(read(dir, "b.cfg"), "y\n");
}

#[test]
fn test_rename_records_moves_and_undo_reverses_them() {
    let tmp = fixture(&[("t/UserList.tmpl", "x"), ("t/Other.txt", "y")]);
    let dir = tmp.path();

    let out = run(dir, &["rename_files", "--to-lowercase", "-d", "t"]);
    assert!(out.status.success(), "{:?}", out);
    assert!(
        !dir.join("changes.json").exists(),
        "a dry run writes no record"
    );

    let out = run(dir, &["rename_files", "--to-lowercase", "t"]);
    assert!(out.status.success(), "{:?}", out);
    let record = read(dir, "changes.json");
    assert!(record.contains(r#""from": "t/UserList.tmpl""#), "{record}");
    assert!(dir.join("t/userlist.tmpl").exists());

    let out = run(dir, &["rename_files", "--to-uppercase", "t"]);
    assert_eq!(out.status.code(), Some(2), "an existing record is refused");

    let out = run(dir, &["undo", "changes.json"]);
    assert!(out.status.success(), "{:?}", out);
    assert!(dir.join("t/UserList.tmpl").exists());
    assert!(dir.join("t/Other.txt").exists());
    assert!(!dir.join("changes.json").exists(), "the record is deleted");
}

#[test]
fn test_rename_scope_proposes_reference_fixes() {
    let tmp = fixture(&[
        ("t/UserList.tmpl", "x"),
        ("src/main.go", "render(\"t/UserList.tmpl\")\n"),
    ]);
    let dir = tmp.path();
    let out = run(
        dir,
        &["rename_files", "--to-lowercase", "--scope", "src", "t"],
    );
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "src/main.go"), "render(\"t/UserList.tmpl\")\n");

    let out = run(dir, &["apply_fixes", "fixes.json"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "src/main.go"), "render(\"t/userlist.tmpl\")\n");
}

#[test]
fn test_undo_reverses_a_pipeline_with_rename_and_group() {
    let tmp = fixture(&[
        ("t/X_1.txt", "1"),
        ("t/X_2.txt", "2"),
        (
            "reformat.json",
            r#"{"p": {"steps": ["rename", "group"], "rename": {"case_transform": "lowercase"}}}"#,
        ),
    ]);
    let dir = tmp.path();
    let out = run(dir, &["-p", "p", "t"]);
    assert!(out.status.success(), "{:?}", out);
    assert!(dir.join("t/x/x_1.txt").exists());

    let out = run(dir, &["undo", "changes.json"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "t/X_1.txt"), "1");
    assert!(!dir.join("t/x").exists(), "the group directory is removed");
}

/// Group once canonicalized its path, so its moves did not chain with the
/// rename moves when the path went through a symlink (or an 8.3 name on Windows).
#[cfg(unix)]
#[test]
fn test_undo_chains_rename_and_group_through_a_symlinked_path() {
    let tmp = fixture(&[
        ("real/t/X_1.txt", "1"),
        ("real/t/X_2.txt", "2"),
        (
            "reformat.json",
            r#"{"p": {"steps": ["rename", "group"], "rename": {"case_transform": "lowercase"}}}"#,
        ),
    ]);
    let dir = tmp.path();
    std::os::unix::fs::symlink("real", dir.join("link")).unwrap();
    let out = run(dir, &["-p", "p", "link/t"]);
    assert!(out.status.success(), "{:?}", out);
    assert!(read(dir, "changes.json").contains(r#""to": "link/t/x/x_1.txt""#));

    let out = run(dir, &["undo", "changes.json"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "real/t/X_1.txt"), "1");
}

#[test]
fn test_undo_refuses_a_record_that_no_longer_matches() {
    let tmp = fixture(&[("A.txt", "a"), ("B.txt", "b")]);
    let dir = tmp.path();
    assert!(run(dir, &["rename_files", "--to-lowercase", "."])
        .status
        .success());
    fs::remove_file(dir.join("b.txt")).unwrap();

    let out = run(dir, &["undo", "changes.json"]);
    assert_eq!(out.status.code(), Some(2), "{:?}", out);
    assert!(dir.join("a.txt").exists(), "nothing moves on a conflict");
    assert!(dir.join("changes.json").exists(), "the record is kept");
}

#[test]
fn test_format_json_reports_changes_on_stdout_only() {
    let tmp = fixture(&[("a.txt", "ok\nb  \n"), ("b.txt", "ok\n")]);
    let dir = tmp.path();
    let out = run(dir, &["clean", "--check", "--format", "json", "."]);
    assert_eq!(out.status.code(), Some(1), "{:?}", out);
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).expect("stdout is JSON");
    assert_eq!(doc["changed"][0]["path"], "a.txt");
    assert_eq!(doc["changed"][0]["line"], 2);
    assert_eq!(doc["changed"][0]["steps"]["clean"], 1);
    assert_eq!(doc["examined"], 2);
    assert_eq!(doc["dry_run"], true);
    assert_eq!(read(dir, "a.txt"), "ok\nb  \n");
}

#[test]
fn test_format_github_annotates_files_and_renames() {
    let tmp = fixture(&[("Up.txt", "x  \n")]);
    let dir = tmp.path();
    let out = run(dir, &["-p", "p", "--format", "github", "."]);
    assert_eq!(out.status.code(), Some(2), "no reformat.json: {:?}", out);

    fs::write(
        dir.join("reformat.json"),
        r#"{"p": {"steps": ["clean", "rename"], "rename": {"case_transform": "lowercase"}}}"#,
    )
    .unwrap();
    let out = run(dir, &["-p", "p", "--check", "--format", "github", "."]);
    assert_eq!(out.status.code(), Some(1), "{:?}", out);
    assert_eq!(
        stdout(&out),
        "::warning file=Up.txt,line=1::reformat clean would change this file\n\
         ::warning file=Up.txt::reformat: would be renamed to up.txt\n"
    );
}

#[test]
fn test_format_conflicts_with_diff() {
    let tmp = fixture(&[("a.txt", "x\n")]);
    let out = run(tmp.path(), &["clean", "--diff", "--format", "json", "."]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn test_header_comment_mode_covers_languages_and_gates_ci() {
    let tmp = fixture(&[
        ("a.rs", "fn a() {}\n"),
        ("b.py", "b = 1\n"),
        ("c.txt", "c\n"),
    ]);
    let dir = tmp.path();
    let args = [
        "header",
        "--comment",
        "--text",
        "SPDX-License-Identifier: MIT",
    ];

    let out = run(dir, &[&args[..], &["--check", "."]].concat());
    assert_eq!(out.status.code(), Some(1), "{:?}", out);

    let out = run(dir, &[&args[..], &["."]].concat());
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(
        read(dir, "a.rs"),
        "// SPDX-License-Identifier: MIT\n\nfn a() {}\n"
    );
    assert_eq!(
        read(dir, "b.py"),
        "# SPDX-License-Identifier: MIT\n\nb = 1\n"
    );
    assert_eq!(read(dir, "c.txt"), "c\n", "no comment syntax for .txt");

    let out = run(dir, &[&args[..], &["--check", "."]].concat());
    assert_eq!(out.status.code(), Some(0), "{:?}", out);
}

/// Regenerate with: reformat schema > reformat.schema.json
#[test]
fn test_published_schema_matches_the_config_types() {
    let tmp = fixture(&[]);
    let out = run(tmp.path(), &["schema"]);
    assert!(out.status.success(), "{:?}", out);
    let published =
        fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../reformat.schema.json"))
            .unwrap();
    assert_eq!(
        stdout(&out).replace("\r\n", "\n"),
        published.replace("\r\n", "\n"),
        "reformat.schema.json is stale; regenerate it with `reformat schema`"
    );
}

#[test]
fn test_presets_checks_every_preset_and_ignores_schema_key() {
    let tmp = fixture(&[
        ("a.txt", "x  \n"),
        (
            "reformat.json",
            r#"{"$schema": "./reformat.schema.json",
                "ok": {"steps": ["clean"]},
                "bad": {"steps": ["clean", {"use": "replace", "patterns": [{"find": "(", "replace": ""}]}]}}"#,
        ),
    ]);
    let dir = tmp.path();
    let out = run(dir, &["presets"]);
    assert_eq!(out.status.code(), Some(2), "{:?}", out);
    let listing = stdout(&out);
    assert!(listing.contains("  ok: clean\n"), "{listing}");
    assert!(
        listing.contains("  bad: clean, replace\n    invalid:"),
        "{listing}"
    );

    let out = run(dir, &["-p", "ok", "."]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "a.txt"), "x\n");
}

#[test]
fn test_rename_regex_and_dirs_then_undo() {
    let tmp = fixture(&[("Shots 2024/IMG_7.jpeg", "x"), (".hidden/IMG_8.jpeg", "y")]);
    let dir = tmp.path();
    let out = run(
        dir,
        &[
            "rename_files",
            "--dirs",
            "--underscored",
            "--regex",
            r"^IMG_(\d+)\.jpeg$",
            "photo-${1}.jpg",
            ".",
        ],
    );
    assert!(out.status.success(), "{:?}", out);
    // The regex runs first; --underscored then turns its `-` into `_`.
    assert_eq!(read(dir, "Shots_2024/photo_7.jpg"), "x");
    assert!(
        dir.join(".hidden/IMG_8.jpeg").exists(),
        "hidden dirs are not walked"
    );
    let record = read(dir, "changes.json");
    assert!(
        record.contains(r#""type": "directory_renamed""#),
        "{record}"
    );

    let out = run(dir, &["undo", "changes.json"]);
    assert!(out.status.success(), "{:?}", out);
    assert_eq!(read(dir, "Shots 2024/IMG_7.jpeg"), "x");
}

#[test]
fn test_rename_no_record_writes_none_and_ignores_an_existing_one() {
    let tmp = fixture(&[
        ("t/A.txt", "a"),
        ("src/main.go", "load(\"t/A.txt\")\n"),
        ("changes.json", "earlier"),
    ]);
    let dir = tmp.path();
    let out = run(
        dir,
        &[
            "rename_files",
            "--to-lowercase",
            "--no-record",
            "--scope",
            "src",
            "t",
        ],
    );
    assert!(out.status.success(), "{:?}", out);
    assert!(dir.join("t/a.txt").exists());
    assert_eq!(read(dir, "changes.json"), "earlier", "left untouched");
    assert!(
        read(dir, "fixes.json").contains("t/a.txt"),
        "--scope still works"
    );

    let out = run(
        dir,
        &[
            "rename_files",
            "--to-uppercase",
            "--no-record",
            "--changes-file",
            "x.json",
            "t",
        ],
    );
    assert_eq!(out.status.code(), Some(2), "the flags conflict");
}
