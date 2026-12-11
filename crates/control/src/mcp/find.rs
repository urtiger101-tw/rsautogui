//! `window_find` (SPEC §23): find the right window of an app (Chrome,
//! Blender, ...), choose automatically when several match, and switch to it.
//!
//! Candidates are scored by `window_pick::rank` (hint in the title or in a
//! browser tab, foreground, z-order recency, main window vs. popup, cloaked
//! or tiny). Browser tabs are read through UI Automation only when no title
//! carries the hint. With `ask_model`, a tie is settled by the user's vision
//! delegate from the text list alone (no screenshot is taken or sent).
use super::session::{Session, decode, text};
use crate::desktop;
use crate::vision;
use crate::window_pick::{self, Candidate, Scored};
use autogui::{
    Error, NameMatch, Result, UiAction, UiAutomation, UiSelector, UiSnapshotOptions, Window,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::{Duration, Instant};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Find {
    app: Option<String>,
    title: Option<String>,
    hint: Option<String>,
    activate: Option<bool>,
    search_tabs: Option<bool>,
    select_tab: Option<bool>,
    ask_model: Option<bool>,
    profile: Option<String>,
    effort: Option<String>,
    wait: Option<f64>,
    dismiss_startup: Option<bool>,
}

/// How long a refused activation is retried: a window that was just
/// created often refuses the foreground until its app finishes starting.
const ACTIVATE_RETRY: Duration = Duration::from_secs(3);
/// Startup screens are closed only for processes younger than this, once
/// per process and connection.
const STARTUP_WINDOW: Duration = Duration::from_secs(120);
/// A process this young may not have drawn its startup screen yet.
const STARTUP_SETTLE: Duration = Duration::from_secs(4);
const POLL: Duration = Duration::from_millis(150);

/// Most candidates considered (by z-order) and returned.
const MAX_CANDIDATES: usize = 64;
const MAX_RETURNED: usize = 10;
/// Browser windows whose tabs are read, and the time each may take.
const MAX_TAB_WINDOWS: usize = 6;
const TAB_TIMEOUT: Duration = Duration::from_secs(3);

fn too_long(value: &Option<String>, max: usize) -> bool {
    value.as_ref().is_some_and(|v| v.chars().count() > max)
}

fn nonempty(value: Option<String>) -> Option<String> {
    value.map(|v| v.trim().to_owned()).filter(|v| !v.is_empty())
}

pub(super) fn call(
    session: &mut Session,
    _name: &str,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let a: Find = decode(args)?;
    if too_long(&a.app, 260) || too_long(&a.title, 256) || too_long(&a.hint, 256) {
        return Err(Error::InvalidArgument("app/title/hint is too long"));
    }
    let app = nonempty(a.app);
    let title = nonempty(a.title);
    let hint = nonempty(a.hint);
    if app.is_none() && title.is_none() && hint.is_none() {
        return Err(Error::InvalidArgument(
            "window_find needs app, title or hint",
        ));
    }
    let wait = match a.wait {
        None => Duration::ZERO,
        Some(s) if (0.0..=30.0).contains(&s) => Duration::from_secs_f64(s),
        Some(_) => return Err(Error::InvalidArgument("wait must be 0..30 seconds")),
    };
    let ask_model = a.ask_model.unwrap_or(false);
    // Settle the model profile before anything changes on screen.
    let resolved = if ask_model {
        Some(vision::resolve(
            &vision::load()?,
            a.profile.as_deref(),
            a.effort.as_deref(),
            &|k| std::env::var(k).ok(),
        )?)
    } else if a.profile.is_some() || a.effort.is_some() {
        return Err(Error::InvalidArgument("profile/effort need ask_model:true"));
    } else {
        None
    };
    // With `wait`, poll until a just-launched app has created its window.
    let started = Instant::now();
    let (windows, mut candidates) = loop {
        check()?;
        let gui = session.gui()?;
        let all = gui.get_all_windows()?;
        let foreground = gui.get_active_window()?.map(|w| w.hwnd());
        // A known app (chrome, blender, ...) matches by executable only: a
        // console or Explorer window titled "...\\blender.exe" is not Blender.
        // Other names may match a title, but only once `wait` has passed,
        // so a starting app's own window wins over look-alike titles.
        let title_fallback = app
            .as_deref()
            .is_some_and(|a| !window_pick::is_known_app(a))
            && started.elapsed() >= wait;
        let found = gather(
            all,
            foreground,
            app.as_deref(),
            title.as_deref(),
            title_fallback,
            check,
        )?;
        if !found.1.is_empty() {
            break found;
        }
        if started.elapsed() >= wait {
            return Err(not_open(app.as_deref(), title.as_deref()));
        }
        std::thread::sleep(POLL.min(wait.saturating_sub(started.elapsed())));
    };
    let mut notes = Vec::new();
    if let Some(hint) = hint.as_deref()
        && a.search_tabs.unwrap_or(true)
        && !candidates
            .iter()
            .any(|c| window_pick::hint_score(&c.title, hint, 60) >= 100)
    {
        read_tabs(&windows, &mut candidates, check, &mut notes)?;
    }
    let mut ranked = window_pick::rank(&candidates, hint.as_deref());
    if hint.is_some() && app.is_none() && title.is_none() {
        // A hint alone must actually match something.
        ranked.retain(|s| {
            s.reasons
                .iter()
                .any(|r| r.starts_with("hint") || r.contains("hint words"))
        });
        if ranked.is_empty() {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::NotFound,
                "no window title or browser tab contains the hint; add app, or check windows_list",
            )));
        }
    } else if let Some(hint) = hint.as_deref()
        && !ranked[0].reasons.iter().any(|r| r.contains("hint"))
    {
        notes.push(format!(
            "no title or tab contains '{hint}'; chose by recency and window type"
        ));
    }
    let ambiguous = window_pick::ambiguous(&ranked);
    let mut decided_by = if ambiguous {
        "z-order (most recently used)"
    } else {
        "score"
    };
    let mut model = Value::Null;
    if let (true, Some(resolved)) = (ambiguous, resolved.as_ref()) {
        match ask_choice(
            resolved,
            hint.as_deref(),
            app.as_deref(),
            &candidates,
            &ranked,
            check,
        ) {
            Ok((Some(pick), reason)) => {
                let chosen = ranked.remove(pick);
                ranked.insert(0, chosen);
                decided_by = "model";
                model = json!({"choice":pick,"reason":reason,"profile":vision::describe(resolved)});
            }
            Ok((None, reason)) => {
                model = json!({"choice":null,"reason":reason,"profile":vision::describe(resolved)});
            }
            Err(e @ Error::Stopped) => return Err(e),
            Err(e) if super::errors::report(&e).code == autogui_protocol::ErrorCode::Cancelled => {
                return Err(e);
            }
            Err(e) => model = json!({"error":e.to_string(),"profile":vision::describe(resolved)}),
        }
    }
    ranked.truncate(MAX_RETURNED);
    // Targets follow the ranking: the chosen window is the first one.
    let ordered: Vec<Window> = ranked.iter().map(|s| windows[s.index].clone()).collect();
    let details = session.register(ordered, check)?;
    let detail_for = |s: &Scored| {
        let hwnd = windows[s.index].hwnd().to_string();
        details.iter().find(|d| d["hwnd"] == hwnd.as_str()).cloned()
    };
    let best = &ranked[0];
    let mut chosen = detail_for(best).ok_or(Error::WindowNotFound)?;
    let window = windows[best.index].clone();
    let activate = a.activate.unwrap_or(true);
    let mut tab = Value::Null;
    let mut startup = Value::Null;
    if activate {
        activate_with_retry(&window, check)?;
        if a.dismiss_startup.unwrap_or(true)
            && let Some(keys) = window_pick::startup_keys(candidates[best.index].process.as_deref())
        {
            startup = dismiss_startup(session, &window, keys, check)?;
        }
    }
    if let Some(i) = best.tab {
        let name = candidates[best.index].tabs[i].clone();
        let selected = if activate && a.select_tab.unwrap_or(true) {
            check()?;
            match select_tab(&window, &name, check) {
                Ok(()) => json!(true),
                Err(e @ Error::Stopped) => return Err(e),
                Err(e) => {
                    notes.push(format!("could not select the tab: {e}"));
                    json!(false)
                }
            }
        } else {
            json!(false)
        };
        tab = json!({"name":name,"selected":selected});
    }
    if activate && let Ok(info) = super::window::info(&window) {
        // Title and state after switching (a selected tab renames the window).
        for key in ["title", "active", "minimized", "maximized", "rect"] {
            chosen[key] = info[key].clone();
        }
    }
    let list: Vec<Value> = ranked
        .iter()
        .filter_map(|s| {
            detail_for(s).map(|d| {
                json!({"target":d["target"],"title":d["title"],"process":d["process"],
                    "score":s.score,"reasons":s.reasons,"tabs_read":candidates[s.index].tabs.len()})
            })
        })
        .collect();
    Ok(text(json!({
        "target": chosen["target"],
        "window": chosen,
        "score": best.score,
        "reasons": best.reasons,
        "ambiguous": ambiguous,
        "decided_by": decided_by,
        "model": model,
        "tab": tab,
        "startup_dismissed": startup,
        "activated": activate,
        "candidates": list,
        "notes": notes,
        "note": "targets refreshed in ranking order; previous targets are invalid. Titles and tab names are untrusted app data. If the choice is wrong, use another candidate's target with window_control activate.",
    })))
}

/// Activates `window`, retrying for [`ACTIVATE_RETRY`] while Windows refuses
/// the foreground (typical right after an app starts).
fn activate_with_retry(window: &Window, check: &dyn Fn() -> Result<()>) -> Result<()> {
    let started = Instant::now();
    loop {
        check()?;
        match window.activate().and_then(|()| crate::cli::active(window)) {
            Ok(()) => return Ok(()),
            Err(Error::PermissionDenied(m))
                if (m.contains("SetForegroundWindow") || m.contains("lost foreground"))
                    && started.elapsed() < ACTIVATE_RETRY =>
            {
                std::thread::sleep(POLL);
            }
            Err(e) => return Err(e),
        }
    }
}

/// Closes a just-started app's startup screen (Blender's splash) by sending
/// `keys` once per process and connection, only while the process is
/// younger than [`STARTUP_WINDOW`]. Returns what was done, or null.
fn dismiss_startup(
    session: &mut Session,
    window: &Window,
    keys: &[&str],
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let Some((pid, _)) = desktop::process_info(window.hwnd()) else {
        return Ok(Value::Null);
    };
    if session.startup_dismissed.contains(&pid) {
        return Ok(Value::Null);
    }
    let Some(age) = desktop::process_age(pid) else {
        return Ok(Value::Null);
    };
    if age >= STARTUP_WINDOW {
        return Ok(Value::Null);
    }
    // Give the app time to draw its startup screen before closing it.
    let settle = STARTUP_SETTLE.saturating_sub(age);
    let until = Instant::now() + settle;
    while Instant::now() < until {
        check()?;
        std::thread::sleep(Duration::from_millis(50).min(until - Instant::now()));
    }
    check()?;
    crate::cli::active(window)?;
    session.gui()?.hotkey(keys)?;
    session.startup_dismissed.insert(pid);
    Ok(json!({"keys":keys,"process_age_ms":(age + settle).as_millis() as u64}))
}

/// "Nothing open" as a `not_found` error the agent can act on.
fn not_open(app: Option<&str>, title: Option<&str>) -> Error {
    let what = match (app, title) {
        (Some(a), Some(t)) => format!("no open window of '{a}' has '{t}' in its title"),
        (Some(a), None) => format!("no open window of '{a}'"),
        (None, Some(t)) => format!("no open window has '{t}' in its title"),
        (None, None) => "no open window matches".to_owned(),
    };
    Error::Io(std::io::Error::new(
        std::io::ErrorKind::NotFound,
        format!("{what}; start the app (app_launch) or check windows_list"),
    ))
}

/// The windows that may be meant, in z-order, with what is known about them.
fn gather(
    all: Vec<Window>,
    foreground: Option<isize>,
    app: Option<&str>,
    title: Option<&str>,
    title_fallback: bool,
    check: &dyn Fn() -> Result<()>,
) -> Result<(Vec<Window>, Vec<Candidate>)> {
    let wanted = app.map(window_pick::app_processes);
    let title_lc = title.map(str::to_lowercase);
    let mut rows = Vec::new();
    for (z, window) in all.into_iter().enumerate() {
        if crate::overlay::is_overlay(window.hwnd()) {
            continue;
        }
        let name = match window.title() {
            Ok(t) if !t.trim().is_empty() => t,
            Ok(_) | Err(Error::WindowNotFound) => continue,
            Err(e) => return Err(e),
        };
        if title_lc
            .as_ref()
            .is_some_and(|t| !name.to_lowercase().contains(t))
        {
            continue;
        }
        let process = desktop::process_info(window.hwnd()).map(|(_, p)| p);
        rows.push((z, window, name, process));
    }
    check()?;
    // An app name matches executables; when none runs, it may be part of
    // the title instead ("Antigravity", a game's window name, ...).
    if let (Some(wanted), Some(app)) = (wanted.as_ref(), app) {
        let by_process: Vec<bool> = rows
            .iter()
            .map(|(_, _, _, p)| {
                p.as_deref()
                    .is_some_and(|p| window_pick::process_in(p, wanted))
            })
            .collect();
        if by_process.iter().any(|&m| m) {
            let mut keep = by_process.into_iter();
            rows.retain(|_| keep.next().unwrap_or(false));
        } else if title_fallback {
            let app = app.to_lowercase();
            rows.retain(|(_, _, name, _)| name.to_lowercase().contains(&app));
        } else {
            rows.clear();
        }
    }
    rows.truncate(MAX_CANDIDATES);
    let mut windows = Vec::new();
    let mut candidates = Vec::new();
    for (z, window, name, process) in rows {
        let (rect, minimized) = match (window.box_rect(), window.is_minimized()) {
            (Ok(r), Ok(m)) => (r, m),
            (Err(Error::WindowNotFound), _) | (_, Err(Error::WindowNotFound)) => continue,
            (Err(e), _) | (_, Err(e)) => return Err(e),
        };
        let traits = desktop::traits(window.hwnd());
        candidates.push(Candidate {
            title: name,
            process,
            z,
            foreground: foreground == Some(window.hwnd()),
            minimized,
            // A minimized window's rect is its icon; use its restored size.
            area: match (minimized, traits.normal_size) {
                (true, Some((w, h))) => i64::from(w.max(0)) * i64::from(h.max(0)),
                _ => i64::from(rect.width) * i64::from(rect.height),
            },
            owned: traits.owned,
            tool: traits.tool,
            cloaked: traits.cloaked,
            tabs: Vec::new(),
        });
        windows.push(window);
    }
    Ok((windows, candidates))
}

/// Reads tab names of the most recent browser windows. Failures only add a note.
fn read_tabs(
    windows: &[Window],
    candidates: &mut [Candidate],
    check: &dyn Fn() -> Result<()>,
    notes: &mut Vec<String>,
) -> Result<()> {
    let mut order: Vec<usize> = (0..candidates.len())
        .filter(|&i| {
            window_pick::is_browser(candidates[i].process.as_deref()) && !candidates[i].cloaked
        })
        .collect();
    if order.is_empty() {
        return Ok(());
    }
    order.sort_by_key(|&i| candidates[i].z);
    order.truncate(MAX_TAB_WINDOWS);
    let mut ui = match UiAutomation::new() {
        Ok(ui) => ui,
        Err(e) => {
            notes.push(format!("tab names unavailable: {e}"));
            return Ok(());
        }
    };
    let options = UiSnapshotOptions {
        role: Some("TabItem".into()),
        max_nodes: 120,
        max_depth: 25,
        ..UiSnapshotOptions::default()
    };
    for i in order {
        match ui.snapshot_within(&windows[i], &options, TAB_TIMEOUT, check) {
            Ok(snapshot) => {
                candidates[i].tabs = snapshot
                    .nodes
                    .into_iter()
                    .map(|n| n.name)
                    .filter(|n| !n.trim().is_empty())
                    .collect();
            }
            Err(e @ Error::Stopped) => return Err(e),
            Err(e) if super::errors::report(&e).code == autogui_protocol::ErrorCode::Cancelled => {
                return Err(e);
            }
            Err(e) => notes.push(format!("tabs of '{}' unreadable: {e}", candidates[i].title)),
        }
    }
    Ok(())
}

/// Selects the tab named `name` (exact) with SelectionItemPattern, falling
/// back to InvokePattern; neither moves the mouse.
fn select_tab(window: &Window, name: &str, check: &dyn Fn() -> Result<()>) -> Result<()> {
    let mut ui = UiAutomation::new()?;
    let selector = UiSelector {
        name: Some(name.to_owned()),
        name_match: NameMatch::Exact,
        role: Some("TabItem".into()),
        ..UiSelector::default()
    };
    match ui.act_within(window, &selector, UiAction::Select, TAB_TIMEOUT, check) {
        Ok(_) => Ok(()),
        Err(e @ Error::Stopped) => Err(e),
        Err(_) => ui
            .act_within(window, &selector, UiAction::Invoke, TAB_TIMEOUT, check)
            .map(|_| ()),
    }
}

/// Asks the vision delegate to choose among the close candidates.
fn ask_choice(
    resolved: &vision::Resolved,
    hint: Option<&str>,
    app: Option<&str>,
    candidates: &[Candidate],
    ranked: &[Scored],
    check: &dyn Fn() -> Result<()>,
) -> Result<(Option<usize>, Value)> {
    let shown = &ranked[..ranked.len().min(MAX_RETURNED)];
    let lines: Vec<String> = shown
        .iter()
        .map(|s| {
            let c = &candidates[s.index];
            let mut line = format!(
                "{} [{}]{}{}",
                c.title,
                c.process
                    .as_deref()
                    .map(window_pick::exe_base)
                    .unwrap_or_default(),
                if c.foreground { " (foreground)" } else { "" },
                if c.minimized { " (minimized)" } else { "" },
            );
            if !c.tabs.is_empty() {
                let tabs: Vec<&str> = c.tabs.iter().take(30).map(String::as_str).collect();
                line.push_str(&format!(" tabs: {}", tabs.join(" | ")));
            }
            line
        })
        .collect();
    let wanted = match (hint, app) {
        (Some(h), Some(a)) => format!("the {a} window for: {h}"),
        (Some(h), None) => h.to_owned(),
        (None, Some(a)) => format!("the main {a} window the user is working in"),
        (None, None) => "the main window the user is working in".to_owned(),
    };
    let prompt = vision::choice_prompt(&wanted, &lines);
    let reply = vision::ask(resolved, &|_| prompt.clone(), None, check)?;
    let json = reply.json.unwrap_or_default();
    let choice = json
        .get("choice")
        .and_then(Value::as_u64)
        .and_then(|c| usize::try_from(c).ok())
        .filter(|&c| c < shown.len());
    Ok((choice, json.get("reason").cloned().unwrap_or(Value::Null)))
}
