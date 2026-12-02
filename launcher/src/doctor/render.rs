//! Report rendering: JSON and the width-limited text table.
use super::{Check, Status, counts, exit_code, tr};
use crate::help::{Lang, display_width, wrap};
use serde_json::{Value, json};

pub(super) fn render_json(checks: &[Check]) -> Value {
    let (ok, warn, fail) = counts(checks);
    json!({
        "ok": fail == 0,
        "exit_code": exit_code(checks),
        "summary": {"ok": ok, "warn": warn, "fail": fail},
        "checks": checks.iter().map(|c| json!({
            "id": c.id, "name": c.label, "status": c.status.word(),
            "detail": c.detail, "advice": c.advice,
        })).collect::<Vec<_>>(),
    })
}

/// Word wrap that never splits a path-like token (it may overflow instead).
fn wrap_keep_paths(text: &str, width: usize) -> Vec<String> {
    let mut lines: Vec<String> = Vec::new();
    let mut line = String::new();
    for word in text.split(' ').filter(|w| !w.is_empty()) {
        let atomic = word.contains('\\') || word.contains('/');
        let pieces: Vec<String> = if atomic || display_width(word) <= width {
            vec![word.to_string()]
        } else {
            wrap(word, width)
        };
        for piece in pieces {
            let sep = usize::from(!line.is_empty());
            if !line.is_empty() && display_width(&line) + sep + display_width(&piece) > width {
                lines.push(std::mem::take(&mut line));
            }
            if !line.is_empty() {
                line.push(' ');
            }
            line.push_str(&piece);
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

pub(super) fn render_table(checks: &[Check], lang: Lang, ascii: bool, quiet: bool) -> String {
    let marker = |s: Status| match (s, ascii) {
        (Status::Ok, false) => "✔",
        (Status::Warn, false) => "!",
        (Status::Fail, false) => "✘",
        (Status::Ok, true) => "[ok]",
        (Status::Warn, true) => "[!!]",
        (Status::Fail, true) => "[XX]",
    };
    let mark_w = if ascii { 4 } else { 1 };
    let label_w = checks
        .iter()
        .map(|c| display_width(&c.label))
        .max()
        .unwrap_or(0)
        .min(24);
    let detail_col = 2 + mark_w + 2 + label_w + 2;
    let mut out = String::new();
    for c in checks.iter().filter(|c| !(quiet && c.status == Status::Ok)) {
        let pad = " ".repeat(label_w.saturating_sub(display_width(&c.label)));
        let lines = wrap_keep_paths(&c.detail, 78usize.saturating_sub(detail_col).max(20));
        for (i, line) in lines.iter().enumerate() {
            if i == 0 {
                let m = marker(c.status);
                let m_pad = " ".repeat(mark_w - display_width(m));
                out.push_str(&format!("  {m}{m_pad}  {}{pad}  {line}\n", c.label));
            } else {
                out.push_str(&format!("{}{line}\n", " ".repeat(detail_col)));
            }
        }
        if !c.advice.is_empty() && c.status != Status::Ok {
            for line in wrap_keep_paths(
                &format!("-> {}", c.advice),
                78usize.saturating_sub(detail_col).max(20),
            ) {
                out.push_str(&format!("{}{line}\n", " ".repeat(detail_col)));
            }
        }
    }
    let (ok, warn, fail) = counts(checks);
    out.push_str(&format!(
        "\n{}\n",
        tr(
            lang,
            &format!("Summary: {ok} ok, {warn} warn, {fail} fail"),
            &format!("摘要：{ok} 項正常、{warn} 項注意、{fail} 項失敗")
        )
    ));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::{check, test_util::st};

    #[test]
    fn table_uses_ascii_fallback_and_fits_80() {
        let long = check(
            "x",
            "Long".into(),
            Status::Fail,
            "p".repeat(200),
            "fix it".into(),
        );
        let checks = [st("ok", Status::Ok), long];
        for ascii in [true, false] {
            let text = render_table(&checks, Lang::En, ascii, false);
            assert!(text.lines().all(|l| display_width(l) <= 80), "{text}");
            assert_eq!(text.contains("[XX]"), ascii);
            assert_eq!(text.contains('✘'), !ascii);
            assert!(text.contains("Summary: 1 ok, 0 warn, 1 fail"));
        }
        assert!(!render_table(&checks, Lang::En, true, true).contains("[ok]"));
    }

    #[test]
    fn long_paths_are_not_split_in_the_table() {
        let path =
            r"C:\Users\someone\AppData\Local\Programs\autogui\autogui-control-with-a-long-name.exe";
        let c = check(
            "p",
            "Path".into(),
            Status::Warn,
            format!("command is missing: {path}"),
            String::new(),
        );
        let text = render_table(&[c], Lang::En, true, false);
        assert!(text.contains(path), "{text}");
    }
}
