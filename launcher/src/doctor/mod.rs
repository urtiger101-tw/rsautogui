//! "doctor": read-only health checks. Never changes settings or sends input.
//! Check builders are pure so they can be tested with fixture files.
use crate::help::Lang;

mod checks;
mod gather;
mod handshake;
mod hosts;
mod render;

use gather::gather;
use render::{render_json, render_table};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Ok,
    Warn,
    Fail,
}

impl Status {
    fn word(self) -> &'static str {
        match self {
            Status::Ok => "ok",
            Status::Warn => "warn",
            Status::Fail => "fail",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Check {
    pub id: String,
    pub label: String,
    pub status: Status,
    pub detail: String,
    pub advice: String,
}

fn tr(lang: Lang, en: &str, zh: &str) -> String {
    match lang {
        Lang::En => en.into(),
        Lang::Zh => zh.into(),
    }
}

fn check(id: &str, label: String, status: Status, detail: String, advice: String) -> Check {
    Check {
        id: id.into(),
        label,
        status,
        detail,
        advice,
    }
}

/// Exit code: 0 unless any check failed (then 5).
pub fn exit_code(checks: &[Check]) -> i32 {
    if checks.iter().any(|c| c.status == Status::Fail) {
        5
    } else {
        0
    }
}

pub fn counts(checks: &[Check]) -> (usize, usize, usize) {
    let n = |s| checks.iter().filter(|c| c.status == s).count();
    (n(Status::Ok), n(Status::Warn), n(Status::Fail))
}
pub fn run(lang: Lang, no_color: bool, json: bool, quiet: bool) -> i32 {
    // JSON stays English and stable; ids identify checks.
    let checks = gather(if json { Lang::En } else { lang });
    if json {
        println!("{}", render_json(&checks));
    } else {
        println!("autogui-control {} doctor\n", crate::VERSION);
        print!("{}", render_table(&checks, lang, no_color, quiet));
    }
    exit_code(&checks)
}

#[cfg(test)]
mod test_util {
    use super::*;
    use std::path::PathBuf;

    pub(super) fn temp(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("autogui-doctor-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    pub(super) fn st(id: &str, status: Status) -> Check {
        check(id, id.into(), status, "d".into(), "a".into())
    }
}

#[cfg(test)]
mod tests {
    use super::test_util::st;
    use super::*;

    #[test]
    fn aggregation_exit_code_and_counts() {
        let ok = [st("a", Status::Ok), st("b", Status::Warn)];
        assert_eq!(exit_code(&ok), 0);
        let bad = [
            st("a", Status::Ok),
            st("b", Status::Warn),
            st("c", Status::Fail),
        ];
        assert_eq!(exit_code(&bad), 5);
        assert_eq!(counts(&bad), (1, 1, 1));
        let json = render_json(&bad);
        assert_eq!(json["ok"], false);
        assert_eq!(json["exit_code"], 5);
        assert_eq!(json["checks"][2]["status"], "fail");
    }
}
