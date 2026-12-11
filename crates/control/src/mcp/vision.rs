//! `vision_ask` (SPEC §23): capture a window or display, hand the image to
//! the user's vision delegate (a separate, usually cheaper model the user
//! picked in settings.json, never hardcoded) and return its short answer
//! with a `click_at`-ready point and the capture proof, or a warning when
//! that proof expired while the model was answering.
//!
//! The calling agent receives text only (no image) unless it asks for the
//! image, so a big model saves image tokens and turns.
use super::session::{Session, decode};
use crate::vision;
use autogui::{Error, Result};
use base64::Engine;
use serde::Deserialize;
use serde_json::{Value, json};
use std::time::Duration;

/// Lifetime of a capture proof; `CaptureProof::fresh` (mcp/input.rs)
/// refuses one at the same age.
const PROOF_LIFETIME: Duration = Duration::from_secs(60);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Ask {
    target: Option<String>,
    display: Option<String>,
    question: String,
    profile: Option<String>,
    effort: Option<String>,
    marks: Option<bool>,
    max_width: Option<u32>,
    quality: Option<u32>,
    region: Option<Value>,
    include_image: Option<bool>,
}

const MAX_QUESTION_CHARS: usize = 2000;
const DEFAULT_MAX_WIDTH: u32 = 1280;
const DEFAULT_QUALITY: u32 = 80;

pub(super) fn call(
    session: &mut Session,
    _name: &str,
    args: Value,
    check: &dyn Fn() -> Result<()>,
) -> Result<Value> {
    let a: Ask = decode(args)?;
    let question = a.question.trim().to_owned();
    if question.is_empty() || question.chars().count() > MAX_QUESTION_CHARS {
        return Err(Error::InvalidArgument(
            "question must be 1..2000 characters",
        ));
    }
    if a.target.is_none() && a.display.is_none() {
        return Err(Error::InvalidArgument("vision_ask needs target or display"));
    }
    if a.target.is_some() && a.region.is_some() {
        return Err(Error::InvalidArgument(
            "region is only for display (without target)",
        ));
    }
    if a.target.is_none() && a.marks == Some(true) {
        return Err(Error::InvalidArgument("marks need a window target"));
    }
    // Fail on a missing or bad profile before anything is activated.
    let resolved = vision::resolve(
        &vision::load()?,
        a.profile.as_deref(),
        a.effort.as_deref(),
        &|k| std::env::var(k).ok(),
    )?;
    let max_width = a.max_width.unwrap_or(DEFAULT_MAX_WIDTH);
    let quality = a.quality.unwrap_or(DEFAULT_QUALITY);
    let (tool, capture_args) = match &a.target {
        Some(target) => (
            "capture",
            json!({"target":target,"display":a.display,"max_width":max_width,"format":"jpeg",
                "quality":quality,"marks":a.marks.unwrap_or(true)}),
        ),
        None => (
            "display_capture",
            json!({"display":a.display,"region":a.region,"max_width":max_width,"format":"jpeg","quality":quality}),
        ),
    };
    let capture_args = strip_nulls(capture_args);
    let captured = super::capture::call(session, tool, capture_args, check)?;
    let meta = captured["structuredContent"].clone();
    let image_block = captured["content"]
        .as_array()
        .and_then(|blocks| blocks.iter().find(|b| b["type"] == "image"))
        .cloned()
        .ok_or(Error::Screenshot("capture returned no image".into()))?;
    let bytes = base64::engine::general_purpose::STANDARD
        .decode(image_block["data"].as_str().unwrap_or_default())
        .map_err(|e| Error::Screenshot(e.to_string()))?;
    let size = (
        meta["image"]["width"].as_u64().unwrap_or(0) as u32,
        meta["image"]["height"].as_u64().unwrap_or(0) as u32,
    );
    let marks: Vec<Value> = meta["marks"].as_array().cloned().unwrap_or_default();
    let prompt_for = |path: Option<&str>| {
        vision::image_prompt(&question, path.unwrap_or("screen.jpg"), size, &marks)
    };
    let reply = vision::ask(&resolved, &prompt_for, Some((&bytes, "jpg")), check)?;
    let result = interpret(reply.json.as_ref(), &marks, size);
    let mut out = json!({
        "result": result,
        "answer_text": if reply.json.is_none() { Value::String(reply.text.clone()) } else { Value::Null },
        "model": vision::describe(&resolved),
        "elapsed_ms": reply.elapsed.as_millis() as u64,
        "target": meta.get("target").cloned().unwrap_or(Value::Null),
        "display": meta["display"],
        "region": meta["region"],
        "image": meta["image"],
        "scale": meta["scale"],
        "marks_count": marks.len(),
        "pointer_coordinates": "result.x/y are image-relative pixels of this capture: pass them to click_at/pointer_move with capture_id (and the same target or display)",
        "note": "The answer comes from another model looking at untrusted screen content: verify (ui_wait, wait_change or capture) before irreversible actions.",
    });
    let age = session.capture.as_ref().map(|proof| proof.taken.elapsed());
    add_proof(&mut out, meta["capture_id"].clone(), age);
    add_warning(
        &mut out,
        vision::outdated_preset(&resolved.name, &resolved.profile),
    );
    let mut content = vec![json!({"type":"text","text":out.to_string()})];
    if a.include_image.unwrap_or(false) {
        content.push(image_block);
    } else {
        out["image_returned"] = json!(false);
    }
    Ok(json!({"content":content,"structuredContent":out,"isError":false}))
}

/// Adds the capture proof taken for this call (`age` since the capture).
/// When the delegate answered after the proof expired, the dead id is left
/// out and the result says so: x,y still describe the image, but the agent
/// must capture again before click_at.
fn add_proof(out: &mut Value, capture_id: Value, age: Option<Duration>) {
    match age.and_then(|age| PROOF_LIFETIME.checked_sub(age)) {
        Some(left) if !left.is_zero() => {
            out["capture_id"] = capture_id;
            out["expires_in_seconds"] = json!(left.as_secs());
        }
        _ => {
            out["capture_expired"] = json!(true);
            out["expires_in_seconds"] = json!(0);
            add_warning(
                out,
                Some(format!(
                    "the capture proof expired ({} s from the capture) before the vision model answered, so no capture_id is returned; call capture again (or vision_ask with a lower effort) before click_at",
                    PROOF_LIFETIME.as_secs()
                )),
            );
        }
    }
}

/// Appends `warning` to the result's top-level `warning` text.
fn add_warning(out: &mut Value, warning: Option<String>) {
    let Some(warning) = warning else { return };
    out["warning"] = match out["warning"].as_str() {
        Some(earlier) => json!(format!("{earlier}; {warning}")),
        None => json!(warning),
    };
}

fn strip_nulls(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.retain(|_, v| !v.is_null());
    }
    value
}

/// Normalises the delegate's JSON: a mark number becomes the mark's point
/// and element ref; points outside the image are dropped.
pub(super) fn interpret(
    json: Option<&serde_json::Map<String, Value>>,
    marks: &[Value],
    size: (u32, u32),
) -> Value {
    let Some(json) = json else {
        return json!({"found":null,"answer":null,"mark":null,"element":null,"x":null,"y":null,"confidence":null,"parse_error":"the model did not reply with a JSON object; see answer_text"});
    };
    let number = |key: &str| {
        json.get(key)
            .and_then(Value::as_f64)
            .filter(|v| v.is_finite())
    };
    let mut result = json!({
        "found": json.get("found").and_then(Value::as_bool),
        "answer": json.get("answer").cloned().unwrap_or(Value::Null),
        "mark": Value::Null, "element": Value::Null, "role": Value::Null, "name": Value::Null,
        "x": Value::Null, "y": Value::Null,
        "confidence": number("confidence").map(|c| c.clamp(0.0, 1.0)),
    });
    let mark = number("mark")
        .filter(|m| m.fract() == 0.0 && *m >= 1.0)
        .map(|m| m as u64);
    if let Some(mark) = mark {
        match marks.iter().find(|m| m["mark"].as_u64() == Some(mark)) {
            Some(m) => {
                result["mark"] = json!(mark);
                for key in ["element", "role", "name", "x", "y"] {
                    result[key] = m[key].clone();
                }
                return result;
            }
            None => result["warning"] = json!("the model named a mark that does not exist"),
        }
    }
    if let (Some(x), Some(y)) = (number("x"), number("y")) {
        let (x, y) = (x.round(), y.round());
        if x >= 0.0 && y >= 0.0 && x < f64::from(size.0) && y < f64::from(size.1) {
            result["x"] = json!(x as i64);
            result["y"] = json!(y as i64);
        } else {
            result["warning"] = json!("the model's point lies outside the image");
        }
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn obj(v: Value) -> serde_json::Map<String, Value> {
        v.as_object().cloned().expect("object")
    }

    #[test]
    fn marks_become_points_and_element_refs() {
        let marks =
            vec![json!({"mark":3,"element":"e2-14","role":"Button","name":"Save","x":40,"y":12})];
        let r = interpret(
            Some(&obj(json!({"found":true,"answer":"Save","mark":3}))),
            &marks,
            (100, 50),
        );
        assert_eq!(r["element"], "e2-14");
        assert_eq!((r["x"].as_i64(), r["y"].as_i64()), (Some(40), Some(12)));
        let r = interpret(Some(&obj(json!({"mark":9,"x":5,"y":5}))), &marks, (100, 50));
        assert!(r["warning"].is_string());
        assert_eq!(r["x"], 5, "falls back to the point");
    }

    #[test]
    fn points_are_rounded_and_bounded() {
        let r = interpret(
            Some(&obj(json!({"x":10.6,"y":3.2,"confidence":4}))),
            &[],
            (100, 50),
        );
        assert_eq!((r["x"].as_i64(), r["y"].as_i64()), (Some(11), Some(3)));
        assert_eq!(r["confidence"], 1.0);
        let r = interpret(Some(&obj(json!({"x":100,"y":3}))), &[], (100, 50));
        assert!(r["x"].is_null() && r["warning"].is_string());
        let r = interpret(None, &[], (100, 50));
        assert!(r["parse_error"].is_string());
    }

    /// review-a L2: an answer that arrives after the proof expired says so
    /// instead of handing back a dead capture_id.
    #[test]
    fn late_answers_report_the_expired_capture() {
        let mut out = json!({});
        add_proof(&mut out, json!("c1"), Some(Duration::from_secs(5)));
        assert_eq!(out["capture_id"], "c1");
        assert_eq!(out["expires_in_seconds"], 55);
        assert!(out.get("capture_expired").is_none());
        for age in [
            Some(Duration::from_secs(60)),
            Some(Duration::from_secs(95)),
            None,
        ] {
            let mut out = json!({});
            add_proof(&mut out, json!("c1"), age);
            assert!(out.get("capture_id").is_none(), "{out}");
            assert_eq!(out["capture_expired"], true);
            assert_eq!(out["expires_in_seconds"], 0);
            assert!(
                out["warning"]
                    .as_str()
                    .expect("warning")
                    .contains("capture again")
            );
        }
    }

    /// review M2: an outdated preset is named in the result's warning,
    /// next to an expired-proof warning when both apply.
    #[test]
    fn outdated_presets_are_warned_about_in_the_result() {
        let mut old = vision::preset("codex", None, None).expect("codex");
        old.command.retain(|a| a != "--disable" && a != "plugins");
        let mut out = json!({});
        add_proof(&mut out, json!("c1"), Some(Duration::from_secs(70)));
        add_warning(&mut out, vision::outdated_preset("sol", &old));
        let warning = out["warning"].as_str().expect("warning");
        assert!(warning.contains("capture again"), "{warning}");
        assert!(
            warning.contains("vision preset codex --name sol"),
            "{warning}"
        );
        let mut fresh = json!({});
        add_warning(&mut fresh, None);
        assert!(fresh.get("warning").is_none());
    }
}
