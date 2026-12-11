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

/// Non-browser executables whose windows expose tabs as UI Automation
/// `TabItem`s (Windows 11 Notepad).
const TABBED_APPS: &[&str] = &["notepad"];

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

/// Whether this executable is a web browser.
pub(crate) fn is_browser(process: Option<&str>) -> bool {
    process.is_some_and(|p| BROWSERS.contains(&exe_base(p).as_str()))
}

/// Whether windows of this executable have tabs to search (browsers and
/// Windows 11 Notepad).
pub(crate) fn has_tabs(process: Option<&str>) -> bool {
    is_browser(process) || process.is_some_and(|p| TABBED_APPS.contains(&exe_base(p).as_str()))
}

/// Whether `text` is a byte size such as `16.7 MB`, `512KB`, `1,024 kB` or `3 G`.
fn is_byte_size(text: &str) -> bool {
    let text = text.trim();
    let digits = text
        .find(|c: char| !(c.is_ascii_digit() || c == '.' || c == ','))
        .unwrap_or(text.len());
    let (number, unit) = text.split_at(digits);
    number.starts_with(|c: char| c.is_ascii_digit())
        && matches!(
            unit.trim().to_ascii_lowercase().as_str(),
            "b" | "k" | "m" | "g" | "kb" | "mb" | "gb" | "tb" | "kib" | "mib" | "gib"
        )
}

/// Words that mark Chrome's memory-usage hover label, lowercase
/// (`Memory usage`, `記憶體用量`, `内存占用`, `メモリ使用量`, `메모리 사용량`).
const MEMORY_LABELS: &[&str] = &["memory", "記憶體", "内存", "メモリ", "메모리"];

/// A tab name without the hover-card suffix Chrome adds while the pointer
/// rests on a tab (`Docs - Memory usage - 16.7 MB`, `Docs - 記憶體用量 -
/// 16.7 MB`): a trailing ` - <memory label> - <size>` is removed. Both parts
/// must look like that suffix, so a title such as `Downloads - ubuntu.iso -
/// 4 GB` is kept as it is.
pub(crate) fn clean_tab_name(name: &str) -> &str {
    let mut parts = name.rsplitn(3, " - ");
    if let (Some(size), Some(label), Some(rest)) = (parts.next(), parts.next(), parts.next())
        && is_byte_size(size)
        && label.chars().count() <= 40
        && MEMORY_LABELS
            .iter()
            .any(|m| label.to_lowercase().contains(m))
        && !rest.trim().is_empty()
    {
        return rest;
    }
    name
}

/// Shell and system processes that start almost everything: the walk up
/// from this server stops there, so File Explorer or the desktop never
/// counts as "the agent's own terminal".
const SHELL_PROCESSES: &[&str] = &[
    "explorer",
    "svchost",
    "sihost",
    "services",
    "wininit",
    "winlogon",
    "userinit",
    "csrss",
    "smss",
    "system",
    "runtimebroker",
];

/// Ancestors followed at most.
const MAX_HOST_CHAIN: usize = 16;

/// The process ids of `start` and its ancestors (agent CLI, shell, terminal),
/// stopping at the desktop shell or system processes, at a parent that no
/// longer runs, and at a parent younger than its child (a reused pid).
/// `entry(pid)` gives `(parent pid, executable name)`, `created(pid)` the
/// process creation time; both return `None` when unreadable.
pub(crate) fn host_chain(
    start: u32,
    entry: &dyn Fn(u32) -> Option<(u32, String)>,
    created: &dyn Fn(u32) -> Option<u64>,
) -> Vec<u32> {
    let mut chain = vec![start];
    let mut pid = start;
    while chain.len() < MAX_HOST_CHAIN {
        let Some((parent, _)) = entry(pid) else { break };
        if parent == 0 || chain.contains(&parent) {
            break;
        }
        let Some((_, exe)) = entry(parent) else { break };
        if SHELL_PROCESSES.contains(&exe_base(&exe).as_str()) {
            break;
        }
        match (created(parent), created(pid)) {
            (Some(p), Some(c)) if p <= c => {}
            _ => break,
        }
        chain.push(parent);
        pid = parent;
    }
    chain
}

/// What is known about one candidate window.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Candidate {
    pub title: String,
    /// Executable path or name, when readable.
    pub process: Option<String>,
    /// Owning process id, when readable.
    pub pid: Option<u32>,
    /// Position in the top-to-bottom z-order (0 = topmost); the most
    /// recently used windows come first.
    pub z: usize,
    pub foreground: bool,
    pub minimized: bool,
    /// Window area in physical pixels, on the same basis for every window:
    /// the restored (`GetWindowPlacement`) size when readable, otherwise
    /// the window rectangle. Used only to find the largest window.
    pub area: i64,
    /// Area of the window rectangle as shown, for the "tiny" check of
    /// windows that are not minimized; `None` means the same as `area`.
    pub visible_area: Option<i64>,
    /// Has an owner window (a dialog, a popup, Blender's Preferences, ...).
    pub owned: bool,
    /// `WS_EX_TOOLWINDOW` (floating palettes, helper windows).
    pub tool: bool,
    /// DWM-cloaked: on another virtual desktop or a suspended app.
    pub cloaked: bool,
    /// Tab names read through UI Automation (empty when not read).
    pub tabs: Vec<String>,
}

/// One candidate with its score; `reasons` explain it to the agent.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Scored {
    /// Index into the candidate slice.
    pub index: usize,
    pub score: i32,
    /// The part of `score` earned by the hint (title or tab); 0 = no match.
    pub hint: i32,
    pub reasons: Vec<&'static str>,
    /// Index into the candidate's `tabs` when a tab name matched the hint
    /// better than the title.
    pub tab: Option<usize>,
}

/// Windows smaller than this (physical pixels) are rarely the app's main window.
const TINY_AREA: i64 = 200 * 120;
/// Two scores this close mean the choice is a guess.
pub(crate) const AMBIGUOUS_MARGIN: i32 = 5;
/// A window of the process chain running this server (the agent's own
/// terminal or host app). Larger than every other bonus difference between
/// two ordinary windows plus the margin, so such a window ranks below any
/// other untool, uncloaked, non-tiny window of equal hint strength.
const HOST_PENALTY: i32 = 40;
/// Reason given for [`HOST_PENALTY`].
pub(crate) const HOST_REASON: &str = "agent's own terminal or host app";

/// File extensions and title boilerplate: hint words that would match
/// almost every title (`txt` in every `*.txt - Notepad`) and so earn no
/// partial credit. The whole hint still matches as a substring.
const COMMON_WORDS: &[&str] = &[
    "txt",
    "md",
    "log",
    "json",
    "xml",
    "csv",
    "pdf",
    "doc",
    "docx",
    "xls",
    "xlsx",
    "ppt",
    "pptx",
    "png",
    "jpg",
    "jpeg",
    "gif",
    "bmp",
    "svg",
    "webp",
    "html",
    "htm",
    "ini",
    "cfg",
    "toml",
    "yaml",
    "yml",
    "rs",
    "py",
    "js",
    "ts",
    "cpp",
    "cs",
    "exe",
    "zip",
    "the",
    "and",
    "google",
    "chrome",
    "microsoft",
    "edge",
    "mozilla",
    "firefox",
    "notepad",
    "記事本",
    "window",
    "視窗",
];

fn tokens(text: &str) -> Vec<String> {
    text.split(|c: char| c.is_whitespace() || matches!(c, '-' | '|' | '—' | ',' | ':'))
        .filter(|t| t.chars().count() >= 2)
        .map(str::to_lowercase)
        .collect()
}

/// Whether a hint word says something about which window is meant.
fn distinctive(word: &str) -> bool {
    let bare = word.trim_start_matches(['.', '*']);
    bare.chars().count() >= 2 && !COMMON_WORDS.contains(&bare)
}

/// How well `text` matches `hint`: 100 for the whole hint (case-insensitive),
/// otherwise up to `partial` for the share of distinctive hint words found
/// (file extensions and title boilerplate such as `txt` or `chrome` are
/// not counted; a hint made only of them earns no partial credit).
pub(crate) fn hint_score(text: &str, hint: &str, partial: i32) -> i32 {
    let text = text.to_lowercase();
    let hint = hint.trim().to_lowercase();
    if hint.is_empty() {
        return 0;
    }
    if text.contains(&hint) {
        return 100;
    }
    let words: Vec<String> = tokens(&hint)
        .into_iter()
        .filter(|w| distinctive(w))
        .collect();
    if words.is_empty() {
        return 0;
    }
    let found = words.iter().filter(|w| text.contains(w.as_str())).count();
    (partial * found as i32) / words.len() as i32
}

/// Scores every candidate and returns them best first (see [`break_ties`]).
/// `hosts` are the process ids of the chain running this server
/// ([`host_chain`]); their windows get no foreground bonus and
/// [`HOST_PENALTY`].
pub(crate) fn rank(candidates: &[Candidate], hint: Option<&str>, hosts: &[u32]) -> Vec<Scored> {
    let hint = hint.map(str::trim).filter(|h| !h.is_empty());
    let largest = candidates.iter().map(|c| c.area).max().unwrap_or(0);
    let mut by_z: Vec<usize> = (0..candidates.len()).collect();
    by_z.sort_by_key(|&i| candidates[i].z);
    let mut out: Vec<Scored> = candidates
        .iter()
        .enumerate()
        .map(|(index, c)| {
            let mut score = 0;
            let mut hint_part = 0;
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
                        hint_part = s;
                        tab = Some(i);
                        reasons.push("hint matches a tab");
                    }
                    _ if title >= 100 => {
                        hint_part = title;
                        reasons.push("hint in title");
                    }
                    _ if title > 0 => {
                        hint_part = title;
                        reasons.push("some hint words in title");
                    }
                    _ => {}
                }
                score += hint_part;
            }
            let host = c.pid.is_some_and(|pid| hosts.contains(&pid));
            if c.foreground && !host {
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
            if c.visible_area.unwrap_or(c.area) < TINY_AREA && !c.minimized {
                score -= 40;
                reasons.push("tiny");
            }
            if host {
                score -= HOST_PENALTY;
                reasons.push(HOST_REASON);
            }
            Scored {
                index,
                score,
                hint: hint_part,
                reasons,
                tab,
            }
        })
        .collect();
    break_ties(&mut out, candidates);
    out
}

/// Whether `s` is in the tie group of `top` (the best score; on equal
/// scores the stronger hint match): within [`AMBIGUOUS_MARGIN`] and with
/// the same hint score, so a window that matches the hint less never wins
/// a tie.
fn ties_with(top: &Scored, s: &Scored) -> bool {
    top.score - s.score <= AMBIGUOUS_MARGIN && s.hint == top.hint
}

/// Orders `ranked` best score first (on equal scores the stronger hint
/// match), then applies the tie rule of SPEC §23.1: among the candidates
/// tying with the top one ([`ties_with`]), the one earliest in z-order (most
/// recently used) comes first, so small bonuses (largest window, minimized)
/// never override recency inside the margin. Call it again after filtering
/// a ranking.
pub(crate) fn break_ties(ranked: &mut Vec<Scored>, candidates: &[Candidate]) {
    ranked.sort_by(|a, b| {
        b.score
            .cmp(&a.score)
            .then(b.hint.cmp(&a.hint))
            .then(candidates[a.index].z.cmp(&candidates[b.index].z))
    });
    let Some(top) = ranked.first().cloned() else {
        return;
    };
    let front = ranked
        .iter()
        .enumerate()
        .filter(|(_, s)| ties_with(&top, s))
        .min_by_key(|(_, s)| candidates[s.index].z)
        .map(|(i, _)| i);
    if let Some(i) = front
        && i > 0
    {
        let chosen = ranked.remove(i);
        ranked.insert(0, chosen);
    }
}

/// True when another candidate ties with the best one ([`ties_with`]; the
/// choice was then made by z-order, see [`break_ties`]).
pub(crate) fn ambiguous(ranked: &[Scored]) -> bool {
    let Some(top) = ranked.iter().max_by_key(|s| (s.score, s.hint)) else {
        return false;
    };
    ranked.iter().filter(|s| ties_with(top, s)).count() >= 2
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
        let ranked = rank(&candidates, None, &[]);
        assert_eq!(ranked[0].index, 1);
        assert!(ambiguous(&ranked), "no hint: a z-order guess");
    }

    #[test]
    fn hint_in_title_beats_recency_and_foreground() {
        let mut front = window("Docs - Google Chrome", "chrome", 0);
        front.foreground = true;
        let candidates = vec![front, window("Gmail - Google Chrome", "chrome", 5)];
        let ranked = rank(&candidates, Some("gmail"), &[]);
        assert_eq!(ranked[0].index, 1);
        assert!(ranked[0].reasons.contains(&"hint in title"));
        assert!(!ambiguous(&ranked));
    }

    #[test]
    fn hint_in_a_background_tab_is_found() {
        let mut other = window("Docs - Google Chrome", "chrome", 2);
        other.tabs = vec!["Docs".into(), "YouTube Studio".into()];
        let candidates = vec![window("News - Google Chrome", "chrome", 0), other];
        let ranked = rank(&candidates, Some("youtube studio"), &[]);
        assert_eq!(ranked[0].index, 1);
        assert_eq!(ranked[0].tab, Some(1));
        assert!(ranked[0].reasons.contains(&"hint matches a tab"));
    }

    #[test]
    fn title_wins_over_an_equal_tab_match() {
        let mut c = window("Gmail - Google Chrome", "chrome", 0);
        c.tabs = vec!["Gmail".into()];
        let ranked = rank(&[c], Some("gmail"), &[]);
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
        let ranked = rank(&[prefs, main, tool], None, &[]);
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
        let ranked = rank(&[cloaked, tiny, minimized, normal], None, &[]);
        assert_eq!(ranked[0].index, 3);
        let tiny_score = ranked.iter().find(|s| s.index == 1).map(|s| s.score);
        let min_score = ranked.iter().find(|s| s.index == 2).map(|s| s.score);
        assert!(min_score > tiny_score);
    }

    #[test]
    fn ambiguity_needs_two_close_scores() {
        assert!(!ambiguous(&[]));
        let one = rank(&[window("a", "x", 0)], None, &[]);
        assert!(!ambiguous(&one));
    }

    /// review-a M2 (SPEC §23.1: a tie keeps the window earlier in z-order):
    /// the "largest window" bonus must not override recency in the margin.
    #[test]
    fn tie_keeps_the_most_recent_window_over_a_larger_one() {
        let mut recent = window("Mail - Google Chrome", "chrome", 0);
        recent.area = 1200 * 800;
        let mut older_max = window("Docs - Google Chrome", "chrome", 1);
        older_max.area = 1920 * 1040;
        let ranked = rank(&[recent, older_max], None, &[]);
        assert!(ambiguous(&ranked));
        assert_eq!(ranked[0].index, 0, "z-order front wins on a tie");
        assert!(ranked[0].score < ranked[1].score, "won by the tie rule");
        // review-a: app:"explorer" with one File Explorer window open; the
        // desktop-sized Program Manager behind it must not win on size.
        let explorer = Candidate {
            area: 1200 * 800,
            ..window("Downloads - File Explorer", "explorer", 0)
        };
        let progman = Candidate {
            area: 2560 * 1440,
            ..window("Program Manager", "explorer", 1)
        };
        assert_eq!(rank(&[explorer, progman], None, &[])[0].index, 0);
    }

    /// The tie group is measured from the best score, not from the winner.
    #[test]
    fn ambiguity_is_measured_from_the_best_score() {
        let mut recent = window("a", "x", 0);
        recent.area = 1200 * 800;
        recent.minimized = true;
        let mut big = window("b", "x", 1);
        big.area = 1920 * 1040;
        let ranked = rank(&[recent, big], None, &[]);
        // recent: 10 - 5 = 5; big: 8 + 5 = 13 -> 8 apart, no tie.
        assert!(!ambiguous(&ranked));
        assert_eq!(ranked[0].index, 1);
        let mut filtered = ranked.clone();
        filtered.retain(|s| s.index == 1);
        break_ties(&mut filtered, &[window("a", "x", 0), window("b", "x", 1)]);
        assert_eq!(filtered[0].index, 1);
    }

    /// review-a L1: the agent's own terminal, foreground and with the hint
    /// echoed in its title, must not beat the window that shows the hint.
    #[test]
    fn agent_terminal_loses_to_an_equal_hint_match() {
        let mut term = window("Open Gmail and summarise inbox", "windowsterminal", 0);
        term.foreground = true;
        term.pid = Some(42);
        let mut chrome = window("Inbox - Gmail - Google Chrome", "chrome", 1);
        chrome.pid = Some(7);
        let ranked = rank(&[term.clone(), chrome.clone()], Some("gmail"), &[1, 42]);
        assert_eq!(ranked[0].index, 1, "browser should win");
        assert!(!ambiguous(&ranked), "not a close call");
        let host = ranked.iter().find(|s| s.index == 0).expect("terminal");
        assert!(host.reasons.contains(&HOST_REASON));
        assert!(!host.reasons.contains(&"foreground"));
        // Without the host set the terminal still wins (the old behaviour).
        assert_eq!(rank(&[term, chrome], Some("gmail"), &[])[0].index, 0);
    }

    /// The host window ranks below the worst ordinary window of equal hint
    /// strength (minimized, owned, far back in z-order), and still wins when
    /// it is the only candidate.
    #[test]
    fn host_penalty_outweighs_ordinary_bonuses() {
        let mut host = window("Gmail notes", "windowsterminal", 0);
        host.foreground = true;
        host.pid = Some(9);
        host.area = 4000 * 3000;
        let mut others: Vec<Candidate> = (1..7)
            .map(|z| window(&format!("Gmail {z}"), "chrome", z))
            .collect();
        others[5].minimized = true;
        others[5].owned = true;
        let mut all = vec![host.clone()];
        all.extend(others);
        let ranked = rank(&all, Some("gmail"), &[9]);
        assert_eq!(ranked.last().map(|s| s.index), Some(0));
        let worst_other = ranked.iter().find(|s| s.index == 6).map(|s| s.score);
        let host_score = ranked.iter().find(|s| s.index == 0).map(|s| s.score);
        assert!(
            worst_other
                .zip(host_score)
                .is_some_and(|(o, h)| o - h > AMBIGUOUS_MARGIN)
        );
        assert_eq!(rank(&[host], Some("gmail"), &[9])[0].index, 0);
    }

    #[test]
    fn host_chain_walks_up_to_the_shell() {
        // 10 server <- 20 claude <- 30 pwsh <- 40 WindowsTerminal <- 50 explorer
        let table = |pid: u32| match pid {
            10 => Some((20, "autogui-control.exe".to_owned())),
            20 => Some((30, "claude.exe".to_owned())),
            30 => Some((40, "pwsh.exe".to_owned())),
            40 => Some((50, "WindowsTerminal.exe".to_owned())),
            50 => Some((4, "C:\\Windows\\explorer.exe".to_owned())),
            _ => None,
        };
        let born = |pid: u32| Some(u64::from(100 - pid));
        assert_eq!(host_chain(10, &table, &born), [10, 20, 30, 40]);
        // A parent that exited ends the chain.
        let gone = |pid: u32| if pid == 30 { None } else { table(pid) };
        assert_eq!(host_chain(10, &gone, &born), [10, 20]);
        // A parent younger than its child holds a reused pid.
        let reused = |pid: u32| if pid == 30 { Some(99) } else { born(pid) };
        assert_eq!(host_chain(10, &table, &reused), [10, 20]);
        // Unreadable creation times end the chain; loops are cut.
        assert_eq!(host_chain(10, &table, &|_| None), [10]);
        let looped = |pid: u32| Some((if pid == 10 { 20 } else { 10 }, "x.exe".to_owned()));
        assert_eq!(host_chain(10, &looped, &|_| Some(1)), [10, 20]);
    }

    /// live B5: a hint word that is only a file extension (or title
    /// boilerplate) gives no partial credit to every title.
    #[test]
    fn extension_words_earn_no_partial_credit() {
        assert_eq!(hint_score("測試視窗.txt - 記事本", "beta txt", 60), 0);
        assert_eq!(hint_score("beta.txt - 記事本", "beta txt", 60), 60);
        assert_eq!(hint_score("notes.md - Notepad", ".txt notes", 60), 60);
        assert_eq!(hint_score("a.txt - Notepad", "txt notepad", 60), 0);
        assert_eq!(hint_score("a.txt - Notepad", "txt", 60), 100, "whole hint");
        let candidates = vec![
            window("測試視窗.txt - 記事本", "notepad", 0),
            window("beta.txt - 記事本", "notepad", 1),
        ];
        let ranked = rank(&candidates, Some("beta txt"), &[]);
        assert_eq!(ranked[0].index, 1);
        assert_eq!(ranked[1].hint, 0);
        assert!(!ambiguous(&ranked));
    }

    #[test]
    fn hint_part_is_reported() {
        let mut tabbed = window("News", "chrome", 0);
        tabbed.tabs = vec!["Gmail".into()];
        let ranked = rank(&[tabbed, window("Other", "chrome", 1)], Some("gmail"), &[]);
        assert_eq!(ranked[0].hint, 80);
        assert_eq!(ranked[1].hint, 0);
    }

    /// review-f2a M1: the tie group holds only candidates with the top
    /// scorer's hint score, so a non-matching foreground window cannot beat
    /// the only window that matches the hint.
    #[test]
    fn tie_group_needs_the_same_hint_score() {
        let mut front = window("News - Google Chrome", "chrome", 0);
        front.foreground = true;
        front.area = 1920 * 1040;
        let mut a = window("Docs - Google Chrome", "chrome", 1);
        a.area = 1200 * 800;
        let mut b = window("Mail - Google Chrome", "chrome", 2);
        b.area = 1200 * 800;
        let mut gmail = window("Gmail - Google Chrome", "chrome", 3);
        gmail.area = 1200 * 800;
        let candidates = [front, a, b, gmail];
        let ranked = rank(&candidates, Some("gmail inbox"), &[]);
        let s: Vec<(usize, i32, i32)> = ranked.iter().map(|s| (s.index, s.score, s.hint)).collect();
        assert_eq!(ranked[0].index, 3, "the only hint match wins: {s:?}");
        assert!(ranked[0].hint > 0);
        assert!(
            !ambiguous(&ranked),
            "a different hint score is no tie: {s:?}"
        );
        // Equal scores: the hint match comes first, whatever its z-order.
        let mut equal = vec![
            Scored {
                index: 0,
                score: 30,
                hint: 0,
                reasons: Vec::new(),
                tab: None,
            },
            Scored {
                index: 3,
                score: 30,
                hint: 30,
                reasons: Vec::new(),
                tab: None,
            },
        ];
        break_ties(&mut equal, &candidates);
        assert_eq!(equal[0].index, 3);
    }

    /// review-f2a L2: "tiny" looks at the window as shown; the restored
    /// size only decides "largest window".
    #[test]
    fn tiny_uses_the_visible_rect() {
        let mut maximized = window("Main", "app", 0);
        maximized.area = 150 * 100; // restored size
        maximized.visible_area = Some(2560 * 1400);
        let mut small = window("Popup", "app", 1);
        small.visible_area = Some(150 * 100); // restored 1600x900
        let ranked = rank(&[maximized, small], None, &[]);
        let reasons = |i: usize| {
            ranked
                .iter()
                .find(|s| s.index == i)
                .map(|s| s.reasons.clone())
        };
        assert!(!reasons(0).unwrap_or_default().contains(&"tiny"));
        assert!(reasons(1).unwrap_or_default().contains(&"tiny"));
        assert!(reasons(1).unwrap_or_default().contains(&"largest window"));
        assert_eq!(ranked[0].index, 0);
    }

    /// live B8: Chrome's hover-card suffix is not part of the tab name.
    #[test]
    fn chrome_hover_suffix_is_removed() {
        assert_eq!(
            clean_tab_name("AutoGui Tab One - 記憶體用量 - 16.7 MB"),
            "AutoGui Tab One"
        );
        assert_eq!(clean_tab_name("Docs - Memory usage - 512 KB"), "Docs");
        assert_eq!(clean_tab_name("A - B - Memory usage - 1,024MB"), "A - B");
        assert_eq!(clean_tab_name("Docs - Google Docs"), "Docs - Google Docs");
        // review-f2a L3: only a memory label with a real size is stripped.
        assert_eq!(
            clean_tab_name("Downloads - ubuntu.iso - 4 GB"),
            "Downloads - ubuntu.iso - 4 GB"
        );
        assert_eq!(clean_tab_name("Mail - 内存占用 - 3 G"), "Mail");
        assert_eq!(
            clean_tab_name("Mail - Memory usage - lots"),
            "Mail - Memory usage - lots"
        );
        assert_eq!(
            clean_tab_name("Report - 2024 - 5 MB"),
            "Report - 2024 - 5 MB"
        );
        assert_eq!(
            clean_tab_name(" - Memory usage - 5 MB"),
            " - Memory usage - 5 MB"
        );
        assert_eq!(clean_tab_name("Size - 5 apples"), "Size - 5 apples");
    }

    /// live B7: Windows 11 Notepad tabs are searched like browser tabs.
    #[test]
    fn notepad_and_browsers_have_tabs() {
        assert!(has_tabs(Some(
            "C:\\Program Files\\WindowsApps\\Microsoft.WindowsNotepad_11\\Notepad\\Notepad.exe"
        )));
        assert!(has_tabs(Some("chrome.exe")));
        assert!(!has_tabs(Some("blender.exe")) && !has_tabs(None));
        assert!(!is_browser(Some("notepad.exe")));
    }
}
