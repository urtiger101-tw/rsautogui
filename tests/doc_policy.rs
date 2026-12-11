//! Documentation rules: AGENTS.md stays a small router, every kept doc is
//! reachable and its links resolve, and git never tracks plans, status logs
//! or archives (git history is the archive).

use std::collections::{BTreeSet, VecDeque};
use std::fs;
use std::path::{Component, Path, PathBuf};
use std::process::Command;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

/// Tracked files, or `None` outside a git checkout (e.g. a source tarball).
fn tracked() -> Option<Vec<String>> {
    let out = Command::new("git")
        .args(["ls-files", "-z"])
        .current_dir(root())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8(out.stdout).ok()?;
    Some(
        text.split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
    )
}

fn markdown_files() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                if !name.starts_with('.')
                    && !matches!(name.as_str(), "target" | "dist" | "node_modules")
                {
                    stack.push(p);
                }
            } else if name.ends_with(".md") && !name.starts_with("result_") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Relative link targets of `[text](target)` in a markdown file, without anchors.
fn relative_links(text: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = text;
    while let Some(i) = rest.find("](") {
        rest = &rest[i + 2..];
        let Some(end) = rest.find(')') else { break };
        let target = rest[..end].trim();
        let path = target.split('#').next().unwrap_or("");
        let external = target.contains("://") || target.starts_with("mailto:");
        if !external && !path.is_empty() && !path.contains(' ') {
            out.push(path.to_owned());
        }
    }
    out
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in path.components() {
        match c {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

#[test]
fn agents_md_stays_a_router() {
    let text = fs::read_to_string(root().join("AGENTS.md")).unwrap_or_default();
    let lines = text.lines().count();
    assert!(
        lines <= 60 && text.len() <= 4096,
        "AGENTS.md is {lines} lines / {} bytes (limit 60 / 4096): turn rules into lints or tests instead",
        text.len()
    );
}

#[test]
fn markdown_links_resolve() {
    let mut broken = Vec::new();
    for md in markdown_files() {
        let text = fs::read_to_string(&md).unwrap_or_default();
        let dir = md.parent().unwrap_or(Path::new(""));
        for link in relative_links(&text) {
            if !normalize(&dir.join(&link)).exists() {
                broken.push(format!("{} -> {link}", md.display()));
            }
        }
    }
    assert!(broken.is_empty(), "broken links: {broken:#?}");
}

#[test]
fn every_doc_is_reachable_from_readme_or_agents() {
    let start = [root().join("README.md"), root().join("AGENTS.md")];
    let mut seen: BTreeSet<PathBuf> = BTreeSet::new();
    let mut queue: VecDeque<PathBuf> = start.iter().cloned().collect();
    while let Some(md) = queue.pop_front() {
        let md = normalize(&md);
        if !seen.insert(md.clone()) {
            continue;
        }
        let text = fs::read_to_string(&md).unwrap_or_default();
        let dir = md.parent().unwrap_or(Path::new("")).to_path_buf();
        for link in relative_links(&text) {
            if link.ends_with(".md") {
                queue.push_back(dir.join(link));
            }
        }
    }
    let docs = root().join("docs");
    let unlinked: Vec<String> = markdown_files()
        .into_iter()
        .filter(|p| p.starts_with(&docs) && !seen.contains(&normalize(p)))
        .map(|p| p.display().to_string())
        .collect();
    assert!(
        unlinked.is_empty(),
        "docs nobody links to (link or delete): {unlinked:?}"
    );
}

#[test]
fn removed_spec_is_not_referenced() {
    // SPEC.md was deleted; comments and docs that cite its sections point nowhere.
    if root().join("SPEC.md").exists() {
        return;
    }
    let mut files = markdown_files();
    let mut stack: Vec<PathBuf> = [
        "src", "crates", "launcher", "runtime", "tests", "examples", "scripts", ".github",
    ]
    .iter()
    .map(|d| root().join(d))
    .collect();
    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if p.is_dir() {
                stack.push(p);
            } else if [".rs", ".toml", ".yml", ".ps1"]
                .iter()
                .any(|e| name.ends_with(e))
                && !name.ends_with("_policy.rs")
            {
                files.push(p);
            }
        }
    }
    files.push(root().join("Cargo.toml"));
    files.push(root().join("clippy.toml"));
    let mut refs = Vec::new();
    for path in files {
        if path.ends_with("CHANGELOG.md") {
            continue; // release history may name what existed then
        }
        let text = fs::read_to_string(&path).unwrap_or_default();
        for (n, line) in text.lines().enumerate() {
            if line.contains("SPEC.md") || line.contains("SPEC §") || line.contains("SPEC section")
            {
                refs.push(format!("{}:{}", path.display(), n + 1));
            }
        }
    }
    assert!(
        refs.is_empty(),
        "references to the removed SPEC.md: {refs:?}"
    );
}

/// Plans, handoffs, status/validation logs and archives belong in issues and git history.
fn is_plan_or_archive(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let parts: Vec<&str> = lower.split('/').collect();
    let (dirs, file) = parts.split_at(parts.len().saturating_sub(1));
    let file = file.first().copied().unwrap_or("");
    const DIRS: &[&str] = &[
        "plan",
        "plans",
        ".plans",
        "archive",
        "archives",
        "archived",
        "handoff",
        "handoffs",
        "rfcs-done",
        "old",
        "legacy-docs",
        "screenshots",
    ];
    if dirs.iter().any(|d| DIRS.contains(d)) {
        return true;
    }
    let stem = file.strip_suffix(".md").unwrap_or("");
    let dated = stem
        .as_bytes()
        .windows(8)
        .any(|w| w.starts_with(b"20") && w.iter().filter(|b| b.is_ascii_digit()).count() >= 6);
    let image = [".png", ".jpg", ".jpeg", ".gif", ".webp"]
        .iter()
        .any(|e| file.ends_with(e));
    (file.ends_with(".md")
        && (stem.starts_with("plan")
            || stem.ends_with("plan")
            || stem.starts_with("handoff")
            || stem.starts_with("result_")
            || stem.starts_with("validation")
            || stem == "todo"
            || dated))
        || (image && !(lower.starts_with("installer/") || lower.starts_with("tests/")))
}

#[test]
fn no_plans_logs_or_archives_are_tracked() {
    let Some(files) = tracked() else {
        eprintln!("not a git checkout; skipped");
        return;
    };
    let bad: Vec<&String> = files.iter().filter(|f| is_plan_or_archive(f)).collect();
    assert!(
        bad.is_empty(),
        "plan/log/archive files are tracked: {bad:?}"
    );
}

#[test]
fn plan_detection_examples() {
    for bad in [
        "docs/plans/x.md",
        "PLAN.md",
        "docs/rollout-plan.md",
        "archive/a.md",
        "result_20261115.md",
        "docs/validation-agent.md",
        "docs/2026-11-19-notes.md",
        "docs/pr-12.png",
        "handoff.md",
    ] {
        assert!(is_plan_or_archive(bad), "{bad}");
    }
    for ok in [
        "README.md",
        "docs/vision.md",
        "docs/decisions.md",
        "installer/logo.png",
        "src/plan.rs",
    ] {
        assert!(!is_plan_or_archive(ok), "{ok}");
    }
}
