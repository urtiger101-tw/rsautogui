//! Agent host registration checks (Claude, Codex, OpenCode, AGY) and skill runtime.json.
use super::{Check, Status, check, tr};
use crate::help::Lang;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Host {
    ClaudeCode,
    ClaudeDesktop,
    Codex,
    OpenCode,
    Agy,
}

const HOSTS: &[Host] = &[
    Host::ClaudeCode,
    Host::ClaudeDesktop,
    Host::Codex,
    Host::OpenCode,
    Host::Agy,
];

impl Host {
    fn label(self) -> &'static str {
        match self {
            Host::ClaudeCode => "Claude Code",
            Host::ClaudeDesktop => "Claude Desktop",
            Host::Codex => "Codex",
            Host::OpenCode => "OpenCode",
            Host::Agy => "AGY",
        }
    }
    fn id(self) -> &'static str {
        match self {
            Host::ClaudeCode => "claude-code",
            Host::ClaudeDesktop => "claude-desktop",
            Host::Codex => "codex",
            Host::OpenCode => "opencode",
            Host::Agy => "agy",
        }
    }
}

/// Where host configuration lives; tests substitute temp directories.
#[derive(Debug, Clone, Default)]
pub(super) struct HostEnv {
    home: PathBuf,
    appdata: Option<PathBuf>,
    localappdata: Option<PathBuf>,
    codex_home: Option<PathBuf>,
    xdg_config: Option<PathBuf>,
}

impl HostEnv {
    pub(super) fn from_process() -> Self {
        let var = |k: &str| {
            std::env::var_os(k)
                .filter(|v| !v.is_empty())
                .map(PathBuf::from)
        };
        Self {
            home: var("USERPROFILE")
                .or_else(|| var("HOME"))
                .unwrap_or_default(),
            appdata: var("APPDATA"),
            localappdata: var("LOCALAPPDATA"),
            codex_home: var("CODEX_HOME"),
            xdg_config: var("XDG_CONFIG_HOME"),
        }
    }

    fn opencode_home(&self) -> PathBuf {
        match &self.xdg_config {
            Some(x) => x.join("opencode"),
            None => self.home.join(".config").join("opencode"),
        }
    }

    fn codex_dir(&self) -> PathBuf {
        self.codex_home
            .clone()
            .unwrap_or_else(|| self.home.join(".codex"))
    }

    /// `Claude-Data\anthropicpbc.claude_*\claude_desktop_config.json` for the Store build.
    /// Directories are matched by prefix (the publisher-hash suffix differs) in sorted
    /// order; the first one whose file exists wins, else the first directory.
    fn store_claude_desktop_config(&self) -> Option<PathBuf> {
        let local = self.localappdata.as_ref()?;
        let entries = std::fs::read_dir(local.join("Claude-Data")).ok()?;
        let mut dirs: Vec<PathBuf> = entries
            .flatten()
            .filter(|e| {
                e.file_name()
                    .to_string_lossy()
                    .to_ascii_lowercase()
                    .starts_with("anthropicpbc.claude_")
                    && e.path().is_dir()
            })
            .map(|e| e.path())
            .collect();
        dirs.sort();
        let files: Vec<PathBuf> = dirs
            .into_iter()
            .map(|d| d.join("claude_desktop_config.json"))
            .collect();
        files
            .iter()
            .find(|f| f.is_file())
            .or(files.first())
            .cloned()
    }

    /// Candidate config files in preference order (the first that exists wins).
    fn config_paths(&self, host: Host) -> Vec<PathBuf> {
        match host {
            Host::ClaudeCode => vec![self.home.join(".claude.json")],
            Host::ClaudeDesktop => {
                // The Microsoft Store (MSIX) build keeps its live config under
                // %LOCALAPPDATA%\Claude-Data\anthropicpbc.claude_*. It wins when its file
                // exists, or when its directory exists and the classic file does not.
                let classic: Vec<PathBuf> = self
                    .appdata
                    .iter()
                    .map(|a| a.join("Claude").join("claude_desktop_config.json"))
                    .collect();
                let mut paths = Vec::new();
                if let Some(store) = self.store_claude_desktop_config() {
                    if store.is_file() || !classic.iter().any(|c| c.is_file()) {
                        paths.push(store);
                    } else {
                        paths.extend(classic);
                        return paths.into_iter().chain(Some(store)).collect();
                    }
                }
                paths.extend(classic);
                paths
            }
            Host::Codex => vec![self.codex_dir().join("config.toml")],
            Host::OpenCode => {
                let dir = self.opencode_home();
                vec![dir.join("opencode.jsonc"), dir.join("opencode.json")]
            }
            Host::Agy => vec![
                self.home
                    .join(".gemini")
                    .join("config")
                    .join("mcp_config.json"),
            ],
        }
    }

    /// Candidate skill runtime.json files.
    fn skill_runtime_paths(&self) -> Vec<PathBuf> {
        let skill = |root: PathBuf| root.join("autogui-control").join("runtime.json");
        vec![
            skill(self.home.join(".claude").join("skills")),
            skill(self.codex_dir().join("skills")),
            skill(self.opencode_home().join("skills")),
            skill(self.home.join(".gemini").join("config").join("skills")),
        ]
    }
}

#[derive(Debug, PartialEq, Eq)]
enum Registration {
    NoFile,
    NoEntry,
    Entry(String),
    Unreadable(String),
}

/// Removes // and /* */ comments outside strings (OpenCode accepts JSONC).
fn strip_jsonc(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    let mut in_string = false;
    while let Some(c) = chars.next() {
        if in_string {
            out.push(c);
            if c == '\\' {
                if let Some(n) = chars.next() {
                    out.push(n);
                }
            } else if c == '"' {
                in_string = false;
            }
        } else if c == '"' {
            in_string = true;
            out.push(c);
        } else if c == '/' && chars.peek() == Some(&'/') {
            for n in chars.by_ref() {
                if n == '\n' {
                    out.push('\n');
                    break;
                }
            }
        } else if c == '/' && chars.peek() == Some(&'*') {
            chars.next();
            let mut prev = ' ';
            for n in chars.by_ref() {
                if prev == '*' && n == '/' {
                    break;
                }
                prev = n;
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn parse_json(text: &str) -> Result<Value, String> {
    let text = text.trim_start_matches('\u{feff}');
    serde_json::from_str(text)
        .or_else(|_| serde_json::from_str(&strip_jsonc(text)))
        .map_err(|e| e.to_string())
}

/// Extracts command from the [mcp_servers.autogui] table of a Codex config.toml.
fn codex_command(toml: &str) -> Option<String> {
    let mut inside = false;
    for line in toml.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            let name: String = line
                .trim_matches(|c| c == '[' || c == ']' || c == ' ')
                .replace('"', "");
            inside = name == "mcp_servers.autogui";
            continue;
        }
        if inside && let Some(rest) = line.strip_prefix("command") {
            let value = rest.trim_start().strip_prefix('=')?.trim();
            return parse_toml_string(value);
        }
    }
    None
}

fn parse_toml_string(value: &str) -> Option<String> {
    if let Some(body) = value.strip_prefix('\'') {
        return body.split('\'').next().map(str::to_string);
    }
    let body = value.strip_prefix('"')?;
    let mut out = String::new();
    let mut chars = body.chars();
    while let Some(c) = chars.next() {
        match c {
            '"' => return Some(out),
            '\\' => match chars.next()? {
                'n' => out.push('\n'),
                't' => out.push('\t'),
                other => out.push(other),
            },
            _ => out.push(c),
        }
    }
    None
}

fn read_registration(host: Host, path: &Path) -> Registration {
    if !path.is_file() {
        return Registration::NoFile;
    }
    let text = match std::fs::read_to_string(path) {
        Ok(t) => t,
        Err(e) => return Registration::Unreadable(e.to_string()),
    };
    if host == Host::Codex {
        return match codex_command(&text) {
            Some(c) => Registration::Entry(c),
            None => Registration::NoEntry,
        };
    }
    let json = match parse_json(&text) {
        Ok(v) => v,
        Err(e) => return Registration::Unreadable(e),
    };
    let command = if host == Host::OpenCode {
        json["mcp"]["autogui"]["command"][0].as_str()
    } else {
        json["mcpServers"]["autogui"]["command"].as_str()
    };
    match command {
        Some(c) => Registration::Entry(c.to_string()),
        None => Registration::NoEntry,
    }
}

fn check_host(host: Host, registration: &Registration, current_exe: &Path, lang: Lang) -> Check {
    let label = host.label().to_string();
    let id = format!("host.{}", host.id());
    let fix = tr(
        lang,
        &format!("Run: autogui-control mcp config --host {}", host.id()),
        &format!("請執行：autogui-control mcp config --host {}", host.id()),
    );
    match registration {
        Registration::NoFile => check(
            &id,
            label,
            Status::Ok,
            tr(lang, "not installed here (skipped)", "此電腦未安裝（略過）"),
            String::new(),
        ),
        Registration::NoEntry => check(
            &id,
            label,
            Status::Warn,
            tr(
                lang,
                "config found but autogui is not registered",
                "找到設定檔，但尚未註冊 autogui",
            ),
            fix,
        ),
        Registration::Unreadable(e) => check(
            &id,
            label,
            Status::Warn,
            tr(
                lang,
                &format!("config unreadable: {e}"),
                &format!("無法讀取設定：{e}"),
            ),
            fix,
        ),
        Registration::Entry(command) => {
            let path = Path::new(command);
            if !path.is_file() {
                // A stale registration is a warning: another tool's host
                // config must not make doctor fail.
                check(
                    &id,
                    label,
                    Status::Warn,
                    tr(
                        lang,
                        &format!("registered command is missing: {command}"),
                        &format!("註冊的命令不存在：{command}"),
                    ),
                    fix,
                )
            } else if !same_file(path, current_exe) {
                check(
                    &id,
                    label,
                    Status::Warn,
                    tr(
                        lang,
                        &format!("registered, but points at another copy: {command}"),
                        &format!("已註冊，但指向另一份程式：{command}"),
                    ),
                    fix,
                )
            } else {
                check(
                    &id,
                    label,
                    Status::Ok,
                    tr(lang, "registered", "已註冊"),
                    String::new(),
                )
            }
        }
    }
}

fn same_file(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

fn check_skill_runtime(path: &Path, lang: Lang) -> Check {
    let label = tr(lang, "Skill runtime.json", "Skill runtime.json");
    let id = "skill";
    let advice = tr(
        lang,
        "Reinstall the skill or fix runtime.json",
        "請重新安裝 skill 或修正 runtime.json",
    );
    let json = match std::fs::read_to_string(path)
        .map_err(|e| e.to_string())
        .and_then(|t| parse_json(&t))
    {
        Ok(v) => v,
        Err(e) => {
            return check(
                id,
                label,
                Status::Fail,
                format!("{}: {e}", path.display()),
                advice,
            );
        }
    };
    let Some(exe) = json["executable"].as_str() else {
        return check(
            id,
            label,
            Status::Fail,
            tr(
                lang,
                &format!("{}: 'executable' missing", path.display()),
                &format!("{}：缺少 executable", path.display()),
            ),
            advice,
        );
    };
    if json["mcp_args"] != json!(["mcp"]) {
        return check(
            id,
            label,
            Status::Warn,
            tr(
                lang,
                &format!("{}: mcp_args is not [\"mcp\"]", path.display()),
                &format!("{}：mcp_args 不是 [\"mcp\"]", path.display()),
            ),
            advice,
        );
    }
    if !Path::new(exe).is_file() {
        return check(
            id,
            label,
            Status::Fail,
            tr(
                lang,
                &format!("{} points at missing {exe}", path.display()),
                &format!("{} 指向不存在的 {exe}", path.display()),
            ),
            advice,
        );
    }
    check(
        id,
        label,
        Status::Ok,
        path.display().to_string(),
        String::new(),
    )
}

/// All host and skill checks for the given environment.
pub(super) fn host_checks(env: &HostEnv, current_exe: &Path, lang: Lang) -> Vec<Check> {
    let mut out = Vec::new();
    for &host in HOSTS {
        let registration = env
            .config_paths(host)
            .iter()
            .map(|p| read_registration(host, p))
            .find(|r| *r != Registration::NoFile)
            .unwrap_or(Registration::NoFile);
        out.push(check_host(host, &registration, current_exe, lang));
    }
    for path in env.skill_runtime_paths() {
        if path.is_file() {
            out.push(check_skill_runtime(&path, lang));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::doctor::exit_code;
    use crate::doctor::test_util::temp;
    use std::fs;

    #[test]
    fn codex_toml_and_jsonc_parsing() {
        let toml = "[mcp_servers.other]\ncommand = \"x\"\n\n[mcp_servers.autogui]\ncommand = \"C:\\\\Tools\\\\autogui-control.exe\"\nargs = [\"mcp\"]\n";
        assert_eq!(
            codex_command(toml).as_deref(),
            Some("C:\\Tools\\autogui-control.exe")
        );
        assert_eq!(
            codex_command("[mcp_servers.autogui]\ncommand = 'C:\\a.exe'\n").as_deref(),
            Some("C:\\a.exe")
        );
        assert_eq!(
            codex_command("[mcp_servers.other]\ncommand = \"x\"\n"),
            None
        );
        let jsonc = "{\n // note\n \"mcp\": {\"autogui\": {\"command\": [\"a\\\\b.exe\", \"mcp\"]}} /* c */\n}";
        let v = parse_json(jsonc).unwrap();
        assert_eq!(v["mcp"]["autogui"]["command"][0], "a\\b.exe");
        assert_eq!(strip_jsonc("\"//not\" // c"), "\"//not\" ");
    }

    #[test]
    fn host_registration_from_fixture_files() {
        let dir = temp("hosts");
        let exe = dir.join("autogui-control.exe");
        fs::write(&exe, b"x").unwrap();
        let other = dir.join("other.exe");
        fs::write(&other, b"x").unwrap();
        let home = dir.join("home");
        let appdata = dir.join("appdata");
        fs::create_dir_all(appdata.join("Claude")).unwrap();
        fs::create_dir_all(&home).unwrap();
        let esc = |p: &Path| p.display().to_string().replace('\\', "\\\\");
        fs::write(
            home.join(".claude.json"),
            format!(
                "{{\"mcpServers\":{{\"autogui\":{{\"command\":\"{}\",\"args\":[\"mcp\"]}}}}}}",
                esc(&exe)
            ),
        )
        .unwrap();
        fs::write(
            appdata.join("Claude").join("claude_desktop_config.json"),
            format!(
                "{{\"mcpServers\":{{\"autogui\":{{\"command\":\"{}\"}}}}}}",
                esc(&dir.join("gone.exe"))
            ),
        )
        .unwrap();
        fs::create_dir_all(home.join(".codex")).unwrap();
        fs::write(
            home.join(".codex").join("config.toml"),
            format!("[mcp_servers.autogui]\ncommand = \"{}\"\n", esc(&other)),
        )
        .unwrap();
        fs::create_dir_all(home.join(".gemini").join("config")).unwrap();
        fs::write(
            home.join(".gemini").join("config").join("mcp_config.json"),
            "{}",
        )
        .unwrap();
        let skill = home.join(".claude").join("skills").join("autogui-control");
        fs::create_dir_all(&skill).unwrap();
        fs::write(
            skill.join("runtime.json"),
            format!(
                "{{\"executable\":\"{}\",\"mcp_args\":[\"mcp\"]}}",
                esc(&exe)
            ),
        )
        .unwrap();
        let env = HostEnv {
            home,
            appdata: Some(appdata),
            localappdata: None,
            codex_home: None,
            xdg_config: None,
        };
        let checks = host_checks(&env, &exe, Lang::En);
        let status = |id: &str| checks.iter().find(|c| c.id == id).map(|c| c.status);
        assert_eq!(status("host.claude-code"), Some(Status::Ok));
        assert_eq!(status("host.claude-desktop"), Some(Status::Warn));
        assert_eq!(status("host.codex"), Some(Status::Warn));
        assert_eq!(status("host.opencode"), Some(Status::Ok));
        assert_eq!(status("host.agy"), Some(Status::Warn));
        assert_eq!(status("skill"), Some(Status::Ok));
        assert_eq!(exit_code(&checks), 0);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn claude_desktop_config_prefers_store_build_location() {
        let dir = temp("msix");
        let appdata = dir.join("roaming");
        let local = dir.join("local");
        let env = HostEnv {
            home: dir.join("home"),
            appdata: Some(appdata.clone()),
            localappdata: Some(local.clone()),
            codex_home: None,
            xdg_config: None,
        };
        let classic = appdata.join("Claude").join("claude_desktop_config.json");
        // Classic layout only.
        assert_eq!(env.config_paths(Host::ClaudeDesktop), vec![classic.clone()]);
        // Store layout wins and is listed first; the hash suffix is matched by prefix.
        let store = local
            .join("Claude-Data")
            .join("anthropicpbc.claude_fnn82j28hfe8t");
        fs::create_dir_all(&store).unwrap();
        fs::create_dir_all(local.join("Claude-Data").join("other.app_x")).unwrap();
        let paths = env.config_paths(Host::ClaudeDesktop);
        assert_eq!(
            paths,
            vec![store.join("claude_desktop_config.json"), classic.clone()]
        );
        // Leftover Store directory without a file while the classic file exists: classic wins.
        fs::create_dir_all(classic.parent().unwrap()).unwrap();
        fs::write(&classic, "{}").unwrap();
        assert_eq!(env.config_paths(Host::ClaudeDesktop)[0], classic);
        // Both files exist: the Store file wins.
        let store_file = store.join("claude_desktop_config.json");
        fs::write(&store_file, "{}").unwrap();
        assert_eq!(env.config_paths(Host::ClaudeDesktop)[0], store_file);
        let _ = fs::remove_dir_all(dir);
    }

    #[test]
    fn broken_skill_runtime_json_fails() {
        let dir = temp("skill");
        let path = dir.join("runtime.json");
        fs::write(&path, "{not json").unwrap();
        assert_eq!(check_skill_runtime(&path, Lang::En).status, Status::Fail);
        fs::write(
            &path,
            "{\"executable\":\"C:\\\\nope.exe\",\"mcp_args\":[\"mcp\"]}",
        )
        .unwrap();
        assert_eq!(check_skill_runtime(&path, Lang::En).status, Status::Fail);
        let _ = fs::remove_dir_all(dir);
    }
}
