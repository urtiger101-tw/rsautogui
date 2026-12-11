//! Automatic window choice for `window_find` (SPEC §23): friendly app names,
//! and the pure scoring that picks one window when several match (two
//! Chrome windows, Blender's main window and its Preferences, ...).
//!
//! Nothing here touches the OS; `mcp::find` gathers the facts.

/// Friendly names and the executables they mean (base names, lowercase,
/// without `.exe`). A trailing `*` matches as a prefix (`godot*` matches
/// `godot_v4.3-stable_win64`).
const ALIASES: &[(&[&str], &[&str])] = &[
    (&["chrome", "google chrome", "google-chrome"], &["chrome"]),
    (&["edge", "microsoft edge", "msedge"], &["msedge"]),
    (&["firefox", "mozilla firefox"], &["firefox"]),
    (&["brave"], &["brave"]),
    (&["opera"], &["opera"]),
    (&["vivaldi"], &["vivaldi"]),
    (
        &["browser", "web browser", "瀏覽器"],
        &["chrome", "msedge", "firefox", "brave", "opera", "vivaldi"],
    ),
    (&["blender"], &["blender"]),
    (
        &["vscode", "vs code", "visual studio code", "code"],
        &["code"],
    ),
    (&["visual studio", "devenv"], &["devenv"]),
    (&["notepad", "記事本"], &["notepad"]),
    (&["explorer", "file explorer", "檔案總管"], &["explorer"]),
    (&["terminal", "windows terminal"], &["windowsterminal"]),
    (&["word"], &["winword"]),
    (&["excel"], &["excel"]),
    (&["powerpoint"], &["powerpnt"]),
    (&["unity"], &["unity"]),
    (&["unreal", "unreal editor"], &["unrealeditor"]),
    (&["godot"], &["godot*"]),
    (&["photoshop"], &["photoshop"]),
    (&["obs", "obs studio"], &["obs64"]),
    (&["discord"], &["discord"]),
    (&["slack"], &["slack"]),
    (&["telegram"], &["telegram"]),
];

/// Apps that open with a startup screen blocking their main window, and the
/// keys that close it (Blender's splash closes on Escape).
const STARTUP_SCREENS: &[(&str, &[&str])] = &[("blender", &["escape"])];

/// The keys that close `process`'s startup screen, if it has one.
pub(crate) fn startup_keys(process: Option<&str>) -> Option<&'static [&'static str]> {
    let base = exe_base(process?);
    STARTUP_SCREENS
        .iter()
        .find(|(name, _)| *name == base)
        .map(|(_, keys)| *keys)
}

/// Executables whose windows hold tabs worth searching through UI Automation.
const BROWSERS: &[&str] = &["chrome", "msedge", "firefox", "brave", "opera", "vivaldi"];

/// Lowercase executable base name without directory or `.exe`.
pub(crate) fn exe_base(path: &str) -> String {
    let name = path
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(path)
        .to_lowercase();
    name.strip_suffix(".exe").map(str::to_owned).unwrap_or(name)
}

/// The executables an `app` name stands for. An unknown name is taken as an
/// executable name itself (`notepad++` -> `notepad++`).
pub(crate) fn app_processes(app: &str) -> Vec<String> {
    let key = app.trim().to_lowercase();
    let key = key.strip_suffix(".exe").unwrap_or(&key);
    for (names, processes) in ALIASES {
        if names.contains(&key) {
            return processes.iter().map(|p| (*p).to_owned()).collect();
        }
    }
    vec![exe_base(key)]
}

/// Whether `app` is one of the friendly names in [`ALIASES`].
pub(crate) fn is_known_app(app: &str) -> bool {
    let key = app.trim().to_lowercase();
    let key = key.strip_suffix(".exe").unwrap_or(&key);
    ALIASES.iter().any(|(names, _)| names.contains(&key))
}

/// Whether `process` (an executable path or name) is one of `wanted`.
pub(crate) fn process_in(process: &str, wanted: &[String]) -> bool {
    let base = exe_base(process);
    wanted.iter().any(|w| match w.strip_suffix('*') {
        Some(prefix) => !prefix.is_empty() && base.starts_with(prefix),
        None => !w.is_empty() && base == *w,
    })
}

/// Whether windows of this executable have tabs to search.
pub(crate) fn is_browser(process: Option<&str>) -> bool {
    process.is_some_and(|p| BROWSERS.contains(&exe_base(p).as_str()))
}

/// What is known about one candidate window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub title: String,
    /// Executable path or name, when readable.
    pub process: Option<String>,
    /// Position in the top-to-bottom z-order (0 = topmost); the most
    /// recently used windows come first.
    pub z: usize,
    pub foreground: bool,
    pub minimized: bool,
    /// Window area in physical pixels.
    pub area: i64,
    /// Has an owner window (a dialog, a popup, Blender's Preferences, ...).
    pub owned: bool,
    /// `WS_EX_TOOLWINDOW` (floating palettes, helper windows).
    pub tool: bool,
    /// DWM-cloaked: on another virtual desktop or a suspended app.
    pub cloaked: bool,
    /// Browser tab names read through UI Automation (empty when not read).
    pub tabs: Vec<String>,
}

/// One candidate with its score; `reasons` explain it to the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scored {
    /// Index into the candidate slice.
    pub index: usize,
    pub score: i32,
    pub reasons: Vec<&'static str>,
    /// Index into the candidate's `tabs` when a tab name matched the hint
    /// better than the title.
    pub tab: Option<usize>,
}

/// Windows smaller than this (physical pixels) are rarely the app's main window.
const TINY_AREA: i64 = 200 * 120;
/// Two scores this close mean the choice is a guess.
pub(crate) const AMBIGUOUS_MARGIN: i32 = 5;

fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '-' | '|' | '—' | ',' | ':'))
        .filter(|t| t.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect()
}

/// How well `text` matches `hint`: 100 for the whole hint (case-insensitive),
/// otherwise up to `partial` for the share of hint words found.
pub(crate) fn hint_score(text: &str, hint: &str, partial: i32) -> i32 {
    let text = text.to_lowercase();
    let hint = hint.trim().to_lowercase();
    if hint.is_empty() {
        return 0;
    }
    if text.contains(&hint) {
        return 100;
    }
    let words = tokens(&hint);
    if words.is_empty() {
        return 0;
    }
    let found = words.iter().filter(|w| text.contains(w.as_str())).count();
    (partial * found as i32) / words.len() as i32
}

/// Scores every candidate and returns them best first. Ties keep z-order.
pub(crate) fn rank(candidates: &[Candidate], hint: Option<&str>) -> Vec<Scored> {
    let hint = hint.map(str::trim).filter(|h| !h.is_empty());
    let largest = candidates.iter().map(|c| c.area).max().unwrap_or(0);
    let mut by_z: Vec<usize> = (0..candidates.len()).collect();
    by_z.sort_by_key(|&i| candidates[i].z);
    let mut out: Vec<Scored> = candidates
        .iter()
        .enumerate()
        .map(|(index, c)| {
            let mut score = 0;
            let mut reasons = Vec::new();
            let mut tab = None;
            if let Some(hint) = hint {
                let title = hint_score(&c.title, hint, 60);
                let best_tab = c
                    .tabs
                    .iter()
                    .enumerate()
                    .map(|(i, name)| (i, hint_score(name, hint, 50) * 8 / 10))
                    .max_by_key(|&(i, s)| (s, std::cmp::Reverse(i)));
                match best_tab {
                    Some((i, s)) if s > title => {
                        score += s;
                        tab = Some(i);
                        reasons.push("hint matches a tab");
                    }
                    _ if title >= 100 => {
                        score += title;
                        reasons.push("hint in title");
                    }
                    _ if title > 0 => {
                        score += title;
                        reasons.push("some hint words in title");
                    }
                    _ => {}
                }
            }
            if c.foreground {
                score += 15;
                reasons.push("foreground");
            }
            let rank = by_z.iter().position(|&i| i == index).unwrap_or(0) as i32;
            let recent = (10 - 2 * rank).max(0);
            if recent > 0 {
                score += recent;
                reasons.push("recently used");
            }
            if c.area == largest && largest > 0 {
                score += 5;
                reasons.push("largest window");
            }
            if c.minimized {
                score -= 5;
                reasons.push("minimized");
            }
            if c.owned {
                score -= 10;
                reasons.push("owned popup or dialog");
            }
            if c.tool {
                score -= 40;
                reasons.push("tool window");
            }
            if c.cloaked {
                score -= 30;
                reasons.push("cloaked (other virtual desktop or suspended)");
            }
            if c.area < TINY_AREA && !c.minimized {
                score -= 40;
                reasons.push("tiny");
            }
            Scored {
                index,
                score,
                reasons,
                tab,
            }
        })
        .collect();
    out.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(candidates[a.index].z.cmp(&candidates[b.index].z))
    });
    out
}

/// True when the best two scores are within [`AMBIGUOUS_MARGIN`].
pub(crate) fn ambiguous(ranked: &[Scored]) -> bool {
    matches!(ranked, [first, second, ..] if first.score - second.score <= AMBIGUOUS_MARGIN)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn window(title: &str, process: &str, z: usize) -> Candidate {
        Candidate {
            title: title.into(),
            process: Some(format!("C:\\Apps\\{process}.exe")),
            z,
            area: 1600 * 900,
            ..Candidate::default()
        }
    }

    #[test]
    fn aliases_map_to_executables() {
        assert_eq!(app_processes("Chrome"), ["chrome"]);
        assert_eq!(app_processes("google chrome"), ["chrome"]);
        assert_eq!(app_processes("blender.exe"), ["blender"]);
        assert_eq!(app_processes("VS Code"), ["code"]);
        assert_eq!(app_processes("notepad++"), ["notepad++"]);
        assert!(app_processes("browser").contains(&"msedge".to_owned()));
    }

    #[test]
    fn process_matching_is_exact_or_prefix() {
        let chrome = app_processes("chrome");
        assert!(process_in(
            "C:\\Program Files\\Google\\Chrome\\chrome.exe",
            &chrome
        ));
        assert!(!process_in("chromedriver.exe", &chrome));
        let code = app_processes("code");
        assert!(!process_in("codex.exe", &code), "exact match only");
        let godot = app_processes("godot");
        assert!(process_in("D:\\Godot_v4.3-stable_win64.exe", &godot));
        assert!(!process_in("x.exe", &["*".to_owned()]), "empty prefix");
        assert!(is_browser(Some("C:\\x\\msedge.exe")));
        assert!(!is_browser(Some("blender.exe")) && !is_browser(None));
    }

    #[test]
    fn known_apps_are_the_aliases() {
        assert!(is_known_app("Blender") && is_known_app("chrome.exe") && is_known_app("VS Code"));
        assert!(!is_known_app("Antigravity") && !is_known_app("notepad++"));
    }

    #[test]
    fn startup_screens_are_known_per_executable() {
        assert_eq!(
            startup_keys(Some(
                "C:\\Program Files\\Blender Foundation\\Blender 5.2\\blender.exe"
            )),
            Some(&["escape"][..])
        );
        assert_eq!(startup_keys(Some("BLENDER.EXE")), Some(&["escape"][..]));
        assert_eq!(startup_keys(Some("chrome.exe")), None);
        assert_eq!(startup_keys(None), None);
    }

    #[test]
    fn hint_scores_whole_and_partial_matches() {
        assert_eq!(
            hint_score("Inbox - Gmail - Google Chrome", "gmail", 60),
            100
        );
        assert_eq!(hint_score("YouTube Studio", "youtube analytics", 60), 30);
        assert_eq!(hint_score("Anything", "", 60), 0);
        assert_eq!(
            hint_score("Blender [C:\\a\\scene.blend]", "scene.blend", 60),
            100
        );
        assert_eq!(hint_score("新增分頁", "分頁", 60), 100);
        assert_eq!(
            hint_score("Docs", "x", 60),
            0,
            "one-letter words are ignored"
        );
    }

    #[test]
    fn without_hint_most_recent_main_window_wins() {
        let candidates = vec![
            window("Docs - Google Chrome", "chrome", 3),
            window("Mail - Google Chrome", "chrome", 1),
        ];
        let ranked = rank(&candidates, None);
        assert_eq!(ranked[0].index, 1);
        assert!(ambiguous(&ranked), "no hint: a z-order guess");
    }

    #[test]
    fn hint_in_title_beats_recency_and_foreground() {
        let mut front = window("Docs - Google Chrome", "chrome", 0);
        front.foreground = true;
        let candidates = vec![front, window("Gmail - Google Chrome", "chrome", 5)];
        let ranked = rank(&candidates, Some("gmail"));
        assert_eq!(ranked[0].index, 1);
        assert!(ranked[0].reasons.contains(&"hint in title"));
        assert!(!ambiguous(&ranked));
    }

    #[test]
    fn hint_in_a_background_tab_is_found() {
        let mut other = window("Docs - Google Chrome", "chrome", 2);
        other.tabs = vec!["Docs".into(), "YouTube Studio".into()];
        let candidates = vec![window("News - Google Chrome", "chrome", 0), other];
        let ranked = rank(&candidates, Some("youtube studio"));
        assert_eq!(ranked[0].index, 1);
        assert_eq!(ranked[0].tab, Some(1));
        assert!(ranked[0].reasons.contains(&"hint matches a tab"));
    }

    #[test]
    fn title_wins_over_an_equal_tab_match() {
        let mut c = window("Gmail - Google Chrome", "chrome", 0);
        c.tabs = vec!["Gmail".into()];
        let ranked = rank(&[c], Some("gmail"));
        assert_eq!(ranked[0].tab, None, "the active tab is already shown");
    }

    #[test]
    fn blender_main_window_beats_preferences_and_helpers() {
        let mut prefs = window("Blender Preferences", "blender", 0);
        prefs.owned = true;
        prefs.area = 700 * 600;
        let mut main = window("Blender [D:\\scene.blend]", "blender", 1);
        main.area = 2560 * 1400;
        let mut tool = window("Blender", "blender", 2);
        tool.tool = true;
        let ranked = rank(&[prefs, main, tool], None);
        assert_eq!(ranked[0].index, 1);
        assert_eq!(ranked.last().map(|s| s.index), Some(2));
    }

    #[test]
    fn cloaked_tiny_and_minimized_windows_lose() {
        let mut cloaked = window("Settings", "applicationframehost", 0);
        cloaked.cloaked = true;
        let mut tiny = window("Chrome", "chrome", 1);
        tiny.area = 100 * 50;
        let mut minimized = window("Mail", "chrome", 2);
        minimized.minimized = true;
        minimized.area = 100 * 50; // minimized rects are tiny; not penalised twice
        let normal = window("Docs", "chrome", 3);
        let ranked = rank(&[cloaked, tiny, minimized, normal], None);
        assert_eq!(ranked[0].index, 3);
        let tiny_score = ranked.iter().find(|s| s.index == 1).map(|s| s.score);
        let min_score = ranked.iter().find(|s| s.index == 2).map(|s| s.score);
        assert!(min_score > tiny_score);
    }

    #[test]
    fn ambiguity_needs_two_close_scores() {
        assert!(!ambiguous(&[]));
        let one = rank(&[window("a", "x", 0)], None);
        assert!(!ambiguous(&one));
    }
}
