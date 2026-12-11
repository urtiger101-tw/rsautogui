//! `autogui-control vision ...` (SPEC §23): set up and test the vision
//! delegate profiles in settings.json. The MCP tools can only use them.
//!
//! ```text
//! vision [list]
//! vision preset <codex|claude|agy> [--name N] [--model M] [--effort E] [--timeout S] [--default]
//! vision default <name>
//! vision remove <name>
//! vision test [name] [--effort E] [--image file.png|jpg] [--question Q]
//! ```
use crate::cli::lang::tr;
use crate::user_config;
use crate::vision::{self, VisionConfig};
use autogui::{Error, Result};
use serde_json::{Value, json};

const USAGE: &str = "vision [list] | vision preset <codex|claude|agy> [--name N] [--model M] [--effort E] [--timeout S] [--default] | vision default <name> | vision remove <name> | vision test [name] [--effort E] [--image file] [--question Q]";

/// Positionals, `--key value` pairs and whether `--default` was given.
type Parsed = (Vec<String>, Vec<(String, String)>, bool);

/// Splits `--key value` options (and the `--default` switch) from positionals.
fn options(args: &[String], keys: &[&str]) -> Result<Parsed> {
    let mut positional = Vec::new();
    let mut pairs = Vec::new();
    let mut default = false;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        if arg == "--default" {
            default = true;
        } else if let Some(key) = arg.strip_prefix("--") {
            if !keys.contains(&key) {
                return Err(Error::InvalidArgument(USAGE));
            }
            let value = iter.next().ok_or(Error::InvalidArgument(USAGE))?;
            pairs.push((key.to_owned(), value.clone()));
        } else {
            positional.push(arg.clone());
        }
    }
    Ok((positional, pairs, default))
}

fn get<'a>(pairs: &'a [(String, String)], key: &str) -> Option<&'a str> {
    pairs
        .iter()
        .rev()
        .find(|(k, _)| k == key)
        .map(|(_, v)| v.as_str())
}

/// Applies `edit` to the vision section of settings.json and saves it.
fn edit(edit: impl FnOnce(&mut VisionConfig) -> Result<()>) -> Result<VisionConfig> {
    let mut result = VisionConfig::default();
    user_config::update_file(|map| {
        let mut config: VisionConfig = match map.get("vision") {
            None | Some(Value::Null) => VisionConfig::default(),
            Some(v) => serde_json::from_value(v.clone()).map_err(|_| {
                Error::InvalidArgument(
                    "the vision section of settings.json is invalid; fix it first",
                )
            })?,
        };
        edit(&mut config)?;
        map.insert(
            "vision".into(),
            serde_json::to_value(&config).map_err(|e| Error::Io(e.into()))?,
        );
        result = config;
        Ok(())
    })?;
    Ok(result)
}

fn valid_name(name: &str) -> bool {
    (1..=40).contains(&name.len())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "._-".contains(c))
}

pub(crate) fn run(args: &[String], json_output: bool) -> Result<()> {
    match args.first().map(String::as_str) {
        None | Some("list") if args.len() <= 1 => list(json_output),
        Some("preset") => {
            let (positional, pairs, make_default) =
                options(&args[1..], &["name", "model", "effort", "timeout"])?;
            let [kind] = positional.as_slice() else {
                return Err(Error::InvalidArgument(USAGE));
            };
            let mut profile = vision::preset(kind, get(&pairs, "model"), get(&pairs, "effort"))?;
            if let Some(t) = get(&pairs, "timeout") {
                let seconds: f64 = t
                    .parse()
                    .map_err(|_| Error::InvalidArgument("timeout must be a number of seconds"))?;
                if !(1.0..=vision::MAX_TIMEOUT_SECS).contains(&seconds) {
                    return Err(Error::InvalidArgument("timeout must be 1..600 seconds"));
                }
                profile.timeout = Some(seconds);
            }
            let name = get(&pairs, "name").unwrap_or(kind).to_owned();
            if !valid_name(&name) {
                return Err(Error::InvalidArgument(
                    "profile names use letters, digits and ._- (at most 40)",
                ));
            }
            let config = edit(|config| {
                config.profiles.insert(name.clone(), profile);
                if make_default || config.default.is_none() {
                    config.default = Some(name.clone());
                }
                Ok(())
            })?;
            report(
                &config,
                &tr!("Saved profile {}", "已儲存設定檔 {}", name),
                json_output,
            );
            Ok(())
        }
        Some("default") => {
            let [_, name] = args else {
                return Err(Error::InvalidArgument(USAGE));
            };
            let config = edit(|config| {
                if !config.profiles.contains_key(name) {
                    return Err(Error::InvalidArgument("unknown vision profile"));
                }
                config.default = Some(name.clone());
                Ok(())
            })?;
            report(
                &config,
                &tr!("Default profile: {}", "預設設定檔：{}", name),
                json_output,
            );
            Ok(())
        }
        Some("remove") => {
            let [_, name] = args else {
                return Err(Error::InvalidArgument(USAGE));
            };
            let config = edit(|config| {
                if config.profiles.remove(name).is_none() {
                    return Err(Error::InvalidArgument("unknown vision profile"));
                }
                if config.default.as_deref() == Some(name.as_str()) {
                    config.default = config.profiles.keys().next().cloned();
                }
                Ok(())
            })?;
            report(
                &config,
                &tr!("Removed profile {}", "已移除設定檔 {}", name),
                json_output,
            );
            Ok(())
        }
        Some("test") => test(&args[1..], json_output),
        _ => Err(Error::InvalidArgument(USAGE)),
    }
}

fn profiles_json(config: &VisionConfig) -> Value {
    let env = |k: &str| std::env::var(k).ok();
    let effective = vision::resolve(config, None, None, &env)
        .ok()
        .map(|r| vision::describe(&r));
    let profiles: serde_json::Map<String, Value> = config
        .profiles
        .iter()
        .map(|(name, p)| {
            let detail = json!({
                "program": p.command.first(), "model": p.model, "effort": p.effort,
                "timeout": p.timeout, "description": p.description,
            });
            (name.clone(), detail)
        })
        .collect();
    let overrides: serde_json::Map<String, Value> =
        [vision::PROFILE_ENV, vision::MODEL_ENV, vision::EFFORT_ENV]
            .into_iter()
            .filter_map(|k| std::env::var(k).ok().map(|v| (k.to_owned(), json!(v))))
            .collect();
    json!({
        "default": config.default,
        "effective": effective,
        "profiles": profiles,
        "env_overrides": overrides,
        "settings_path": user_config::settings_path(),
        "warnings": warnings(config),
    })
}

fn report(config: &VisionConfig, message: &str, json_output: bool) {
    if json_output {
        println!(
            "{}",
            json!({"action":"vision","message":message,"vision":profiles_json(config)})
        );
    } else {
        if !crate::cli::quiet() {
            println!("{message}");
        }
        print_profiles(config);
    }
}

/// Misspelt keys, then profiles saved by an older preset (with the command
/// that upgrades each one; the file is never rewritten automatically).
fn warnings(config: &VisionConfig) -> Vec<String> {
    let mut all = vision::key_warnings(config);
    all.extend(
        config
            .profiles
            .iter()
            .filter_map(|(name, profile)| vision::outdated_preset(name, profile)),
    );
    all
}

fn print_profiles(config: &VisionConfig) {
    for warning in warnings(config) {
        eprintln!("{}: {warning}", tr!("warning", "警告"));
    }
    if config.profiles.is_empty() {
        println!(
            "{}",
            tr!(
                "No vision profile. Example: autogui-control vision preset codex --model <model> --effort medium (without --model/--effort the CLI's own default is used)",
                "尚無視覺設定檔。範例：autogui-control vision preset codex --model <模型> --effort medium（不給 --model／--effort 時使用該 CLI 自己的預設值）"
            )
        );
        return;
    }
    for (name, p) in &config.profiles {
        let mark = if config.default.as_deref() == Some(name) {
            "*"
        } else {
            " "
        };
        println!(
            "{mark} {name}\t{}\tmodel={}\teffort={}",
            p.command.first().map_or("", String::as_str),
            p.model.as_deref().unwrap_or("(CLI default)"),
            p.effort.as_deref().unwrap_or("(CLI default)"),
        );
    }
}

fn list(json_output: bool) -> Result<()> {
    let config = vision::load()?;
    if json_output {
        println!(
            "{}",
            json!({"action":"vision","vision":profiles_json(&config)})
        );
        return Ok(());
    }
    print_profiles(&config);
    for k in [vision::PROFILE_ENV, vision::MODEL_ENV, vision::EFFORT_ENV] {
        if let Ok(v) = std::env::var(k) {
            println!("{k}={v}");
        }
    }
    Ok(())
}

/// Runs one delegate call: a text-only round trip, or a question about an image file.
fn test(args: &[String], json_output: bool) -> Result<()> {
    let (positional, pairs, _) = options(args, &["effort", "image", "question"])?;
    if positional.len() > 1 {
        return Err(Error::InvalidArgument(USAGE));
    }
    let resolved = vision::resolve(
        &vision::load()?,
        positional.first().map(String::as_str),
        get(&pairs, "effort"),
        &|k| std::env::var(k).ok(),
    )?;
    let image = match get(&pairs, "image") {
        Some(path) => {
            let bytes = std::fs::read(path)?;
            let ext = std::path::Path::new(path)
                .extension()
                .and_then(|e| e.to_str())
                .map(str::to_ascii_lowercase)
                .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg"))
                .ok_or(Error::InvalidArgument(
                    "--image must be a .png or .jpg file",
                ))?;
            let size = image::load_from_memory(&bytes)
                .map(|i| (i.width(), i.height()))
                .map_err(|e| Error::Screenshot(e.to_string()))?;
            Some((bytes, ext, size))
        }
        None => None,
    };
    let question =
        get(&pairs, "question").unwrap_or("What application is shown? Answer in a few words.");
    let prompt_for = |path: Option<&str>| match (&image, path) {
        (Some((_, _, size)), Some(path)) => vision::image_prompt(question, path, *size, &[]),
        _ => String::from(
            "Connectivity check for a desktop automation tool. Do not run commands or call tools. \
             Reply with exactly this JSON object and nothing else: {\"found\": true, \"answer\": \"ok\"}",
        ),
    };
    let reply = vision::ask(
        &resolved,
        &prompt_for,
        image.as_ref().map(|(b, e, _)| (b.as_slice(), e.as_str())),
        &|| Ok(()),
    )?;
    let outdated = vision::outdated_preset(&resolved.name, &resolved.profile);
    let out = json!({
        "action": "vision-test",
        "warning": outdated,
        "model": vision::describe(&resolved),
        "elapsed_ms": reply.elapsed.as_millis() as u64,
        "json": reply.json,
        "text": reply.text,
    });
    if json_output {
        println!("{out}");
    } else {
        if let Some(warning) = &outdated {
            eprintln!("{}: {warning}", tr!("warning", "警告"));
        }
        println!(
            "{} {} ({} ms)",
            tr!("Profile", "設定檔"),
            resolved.name,
            reply.elapsed.as_millis()
        );
        match &reply.json {
            Some(json) => println!("{}", Value::Object(json.clone())),
            None => println!("{}", reply.text),
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn strings(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| (*s).to_owned()).collect()
    }

    #[test]
    fn options_split_pairs_and_switches() {
        let (pos, pairs, default) = options(
            &strings(&[
                "codex",
                "--model",
                "gpt-6.2-sol",
                "--default",
                "--effort",
                "low",
            ]),
            &["model", "effort"],
        )
        .expect("options");
        assert_eq!(pos, ["codex"]);
        assert_eq!(get(&pairs, "model"), Some("gpt-6.2-sol"));
        assert_eq!(get(&pairs, "effort"), Some("low"));
        assert!(default);
        assert!(
            options(&strings(&["--model"]), &["model"]).is_err(),
            "missing value"
        );
        assert!(
            options(&strings(&["--colour", "x"]), &["model"]).is_err(),
            "unknown key"
        );
    }

    /// review M2: `vision list` names outdated presets and their upgrade.
    #[test]
    fn list_warns_about_outdated_presets_and_typos() {
        let mut config = VisionConfig::default();
        let mut old = vision::preset("codex", Some("m1"), None).expect("codex");
        old.command.retain(|a| a != "--disable" && a != "apps");
        config.profiles.insert("old".into(), old);
        config.profiles.insert(
            "new".into(),
            vision::preset("claude", None, None).expect("claude"),
        );
        config.extra.insert("defualt".into(), json!("old"));
        let all = warnings(&config);
        assert_eq!(all.len(), 2, "{all:?}");
        assert!(all.iter().any(|w| w.contains("\"defualt\"")));
        assert!(
            all.iter()
                .any(|w| w.contains("vision preset codex --name old --model m1`")),
            "{all:?}"
        );
        assert_eq!(
            profiles_json(&config)["warnings"].as_array().map(Vec::len),
            Some(2)
        );
    }

    #[test]
    fn profile_names_are_plain() {
        assert!(valid_name("sol-medium") && valid_name("haiku_5.5"));
        assert!(!valid_name("") && !valid_name("a b") && !valid_name(&"x".repeat(41)));
    }

    #[test]
    fn bad_usage_is_rejected_before_any_file_access() {
        for args in [
            strings(&["preset"]),
            strings(&["preset", "codex", "extra"]),
            strings(&["default"]),
            strings(&["remove", "a", "b"]),
            strings(&["list", "x"]),
            strings(&["frobnicate"]),
        ] {
            assert!(run(&args, false).is_err(), "{args:?}");
        }
        assert!(
            run(&strings(&["preset", "gpt"]), false).is_err(),
            "unknown preset"
        );
        assert!(run(&strings(&["preset", "codex", "--timeout", "0"]), false).is_err());
        assert!(run(&strings(&["preset", "codex", "--name", "a b"]), false).is_err());
    }
}
