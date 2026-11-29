//! `--staged` and `--changed`: taking the file list from git.

use std::path::{Component, Path, PathBuf};
use std::process::Command;

/// Runs git in the current directory and returns stdout, or fails with its
/// error message.
fn git(args: &[&str]) -> anyhow::Result<Vec<u8>> {
    let output = Command::new("git")
        .args(args)
        .env("LC_ALL", "C")
        .output()
        .map_err(|e| anyhow::anyhow!("cannot run git: {}", e))?;
    if !output.status.success() {
        anyhow::bail!(
            "git {} failed: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        );
    }
    Ok(output.stdout)
}

fn split_nul(bytes: &[u8]) -> impl Iterator<Item = &str> {
    bytes
        .split(|&b| b == 0)
        .filter(|s| !s.is_empty())
        .filter_map(|s| std::str::from_utf8(s).ok())
}

fn has_hidden_component(path: &Path) -> bool {
    path.components().any(|c| match c {
        Component::Normal(name) => name.to_str().is_some_and(|n| n.starts_with('.')),
        _ => false,
    })
}

/// The files git reports: staged ones with `staged`, otherwise those that
/// differ from `changed` plus untracked ones. Deleted files are left out.
///
/// Only files under one of `paths` are kept; with no paths, the whole
/// repository. Hidden paths are dropped unless `hidden`, as a walk drops
/// them. Paths are relative to the current directory where possible.
pub fn list(
    staged: bool,
    changed: Option<&str>,
    paths: &[PathBuf],
    hidden: bool,
) -> anyhow::Result<Vec<PathBuf>> {
    let top = git(&["rev-parse", "--show-toplevel"])?;
    let root = PathBuf::from(String::from_utf8_lossy(&top).trim()).canonicalize()?;
    let mut names: Vec<String> = Vec::new();
    if staged {
        let out = git(&[
            "diff",
            "--cached",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=d",
        ])?;
        names.extend(split_nul(&out).map(String::from));
    } else if let Some(rev) = changed {
        // `--end-of-options` keeps a REF such as `--output=x` from being an option.
        let out = git(&[
            "diff",
            "--name-only",
            "-z",
            "--no-renames",
            "--diff-filter=d",
            "--end-of-options",
            rev,
        ])?;
        names.extend(split_nul(&out).map(String::from));
        // `:/` is the top level; without it, only files under the cwd are listed.
        let out = git(&[
            "ls-files",
            "-z",
            "--others",
            "--exclude-standard",
            "--full-name",
            "--",
            ":/",
        ])?;
        names.extend(split_nul(&out).map(String::from));
    }
    names.sort();
    names.dedup();

    // Canonical, as git's top level is: on macOS `/tmp` is `/private/tmp`.
    let cwd = std::env::current_dir()?.canonicalize()?;
    let roots: Vec<PathBuf> = paths
        .iter()
        .map(|p| {
            p.canonicalize()
                .map_err(|e| anyhow::anyhow!("path '{}': {}", p.display(), e))
        })
        .collect::<Result<_, _>>()?;
    Ok(names
        .iter()
        .filter(|name| hidden || !has_hidden_component(Path::new(name)))
        .map(|name| root.join(name))
        .filter(|abs| abs.symlink_metadata().is_ok())
        .filter(|abs| roots.is_empty() || roots.iter().any(|r| abs.starts_with(r)))
        .map(|abs| match abs.strip_prefix(&cwd) {
            Ok(rel) => rel.to_path_buf(),
            Err(_) => abs,
        })
        .collect())
}
