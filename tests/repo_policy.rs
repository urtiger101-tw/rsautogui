//! Repository rules that used to live as prose in AGENTS.md, checked
//! on every `cargo test`. Pure std, so it also runs on the Linux job.
//! Lints for the same rules live in clippy.toml and the crate roots.

use std::fs;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
}

fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()))
}

/// `.rs` files under `dir`, recursively.
fn rust_files(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(entries) = fs::read_dir(&d) else {
            continue;
        };
        for entry in entries.flatten() {
            let p = entry.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|e| e == "rs") {
                out.push(p);
            }
        }
    }
    out.sort();
    out
}

/// Source lines with `//` comments removed (good enough for these checks).
fn code_lines(text: &str) -> impl Iterator<Item = (usize, &str)> {
    text.lines()
        .enumerate()
        .map(|(i, l)| (i + 1, l.split("//").next().unwrap_or("")))
}

#[test]
fn live_tests_are_ignored_by_default() {
    // Tests that drive the real desktop run only with AUTOGUI_LIVE=1 cargo test -- --ignored.
    let mut bad = Vec::new();
    for path in rust_files(&root().join("tests")) {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let text = read(&path);
        // AutoGui::new() opens the OS backend, so any test using it is a live test.
        let live = name.starts_with("live_")
            || (name != "repo_policy.rs" && text.contains("AutoGui::new()"));
        if !live {
            continue;
        }
        let lines: Vec<&str> = text.lines().map(str::trim).collect();
        for (i, line) in lines.iter().enumerate() {
            if *line == "#[test]" {
                let ignored = lines[i + 1..]
                    .iter()
                    .take_while(|l| l.starts_with("#[") || l.starts_with("//"))
                    .any(|l| l.starts_with("#[ignore"));
                if !ignored {
                    bad.push(format!("{}:{}", path.display(), i + 1));
                }
            }
        }
    }
    assert!(bad.is_empty(), "live tests without #[ignore]: {bad:?}");
}

#[test]
fn examples_keep_the_fail_safe_on() {
    // Only an example whose file name contains "unsafe" may turn the corner fail-safe off.
    for path in rust_files(&root().join("examples")) {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name.contains("unsafe") {
            continue;
        }
        for (n, line) in code_lines(&read(&path)) {
            let squashed: String = line.chars().filter(|c| !c.is_whitespace()).collect();
            assert!(
                !squashed.contains("failsafe=false") && !squashed.contains("failsafe:false"),
                "{}:{n} disables the fail-safe",
                path.display()
            );
        }
    }
}

#[test]
fn no_network_crates() {
    // The server opens no socket; sockets in our code are a clippy disallowed_types error.
    const NETWORK: &[&str] = &[
        "reqwest",
        "hyper",
        "ureq",
        "curl",
        "isahc",
        "surf",
        "attohttpc",
        "h2",
        "tokio",
        "native-tls",
        "rustls",
        "openssl",
        "tungstenite",
        "websocket",
    ];
    let lock = read(&root().join("Cargo.lock"));
    let found: Vec<&str> = lock
        .lines()
        .filter_map(|l| l.strip_prefix("name = \""))
        .filter_map(|l| l.strip_suffix('"'))
        .filter(|name| NETWORK.contains(name))
        .collect();
    assert!(found.is_empty(), "network crates in Cargo.lock: {found:?}");
}

#[test]
fn win32_stays_out_of_gui_rs() {
    // Win32 calls live in the *_win.rs backends; gui.rs only orchestrates.
    for (n, line) in code_lines(&read(&root().join("src/gui.rs"))) {
        assert!(
            !line.contains("windows_sys") && !line.contains("windows::"),
            "src/gui.rs:{n} calls Win32 directly"
        );
    }
}

#[test]
fn enigo_types_stay_private() {
    // enigo is wrapped; no public item or re-export names it.
    for path in rust_files(&root().join("src")) {
        for (n, line) in code_lines(&read(&path)) {
            let t = line.trim_start();
            assert!(
                !(t.starts_with("pub ") && t.contains("enigo")),
                "{}:{n} exposes an enigo type",
                path.display()
            );
        }
    }
}

#[test]
fn ui_automation_walk_stays_bounded() {
    // Tree reads are a bounded breadth-first walk; FindAll(TreeScope_Subtree) can hang on large trees.
    let mut files = rust_files(&root().join("src/uia_win"));
    files.push(root().join("src/uia_win.rs"));
    for path in files {
        for (n, line) in code_lines(&read(&path)) {
            assert!(
                !line.contains("TreeScope_Subtree") && !line.contains("TreeScope_Descendants"),
                "{}:{n} uses an unbounded UI Automation search",
                path.display()
            );
        }
    }
}
