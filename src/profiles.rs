use crate::protocol::{MacroStep, MouseButton, StepAction, TargetButton, TriggerMode};
use std::env;
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroProfile {
    pub name: String,
    pub target_button: TargetButton,
    pub trigger_mode: TriggerMode,
    pub steps: Vec<MacroStep>,
}

pub fn profiles_dir() -> PathBuf {
    if let Ok(xdg) = env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("bloody-linux").join("profiles");
        }
    }
    if let Ok(home) = env::var("HOME") {
        if !home.trim().is_empty() {
            return PathBuf::from(home)
                .join(".config")
                .join("bloody-linux")
                .join("profiles");
        }
    }
    PathBuf::from("profiles")
}

fn sanitize_filename(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == ' ' {
                c
            } else {
                '_'
            }
        })
        .collect();
    let trimmed = cleaned.trim().replace(' ', "_");
    if trimmed.is_empty() {
        "profile".to_string()
    } else {
        trimmed
    }
}

fn profile_path(name: &str) -> PathBuf {
    profiles_dir().join(format!("{}.profile", sanitize_filename(name)))
}

fn target_to_str(t: TargetButton) -> &'static str {
    match t {
        TargetButton::Mouse4 => "mouse4",
        TargetButton::Mouse5 => "mouse5",
        TargetButton::Middle => "middle",
        TargetButton::Right => "right",
    }
}

fn str_to_target(s: &str) -> Option<TargetButton> {
    match s.trim().to_ascii_lowercase().as_str() {
        "mouse4" => Some(TargetButton::Mouse4),
        "mouse5" => Some(TargetButton::Mouse5),
        "middle" => Some(TargetButton::Middle),
        "right" => Some(TargetButton::Right),
        _ => None,
    }
}

fn mode_to_str(m: TriggerMode) -> &'static str {
    match m {
        TriggerMode::Toggle => "toggle",
        TriggerMode::HoldToLoop => "hold",
        TriggerMode::OneShot => "oneshot",
    }
}

fn str_to_mode(s: &str) -> Option<TriggerMode> {
    match s.trim().to_ascii_lowercase().as_str() {
        "toggle" => Some(TriggerMode::Toggle),
        "hold" | "holdtoloop" => Some(TriggerMode::HoldToLoop),
        "oneshot" => Some(TriggerMode::OneShot),
        _ => None,
    }
}

fn btn_to_str(b: MouseButton) -> &'static str {
    match b {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
        MouseButton::Back => "mouse4",
        MouseButton::Forward => "mouse5",
    }
}

fn str_to_btn(s: &str) -> Option<MouseButton> {
    match s.trim().to_ascii_lowercase().as_str() {
        "left" => Some(MouseButton::Left),
        "right" => Some(MouseButton::Right),
        "middle" => Some(MouseButton::Middle),
        "mouse4" | "back" => Some(MouseButton::Back),
        "mouse5" | "forward" => Some(MouseButton::Forward),
        _ => None,
    }
}

fn act_to_str(a: StepAction) -> &'static str {
    match a {
        StepAction::Click => "click",
        StepAction::Press => "press",
        StepAction::Release => "release",
    }
}

fn str_to_act(s: &str) -> Option<StepAction> {
    match s.trim().to_ascii_lowercase().as_str() {
        "click" => Some(StepAction::Click),
        "press" | "down" => Some(StepAction::Press),
        "release" | "up" => Some(StepAction::Release),
        _ => None,
    }
}

pub fn serialize_profile(p: &MacroProfile) -> String {
    let mut out = String::new();
    out.push_str(&format!("name = {}\n", p.name.trim()));
    out.push_str(&format!("target = {}\n", target_to_str(p.target_button)));
    out.push_str(&format!("mode = {}\n", mode_to_str(p.trigger_mode)));
    for s in &p.steps {
        out.push_str(&format!(
            "step = {}, {}, {}\n",
            btn_to_str(s.button),
            act_to_str(s.action),
            s.delay_ms
        ));
    }
    out
}

pub fn deserialize_profile(text: &str, fallback_name: &str) -> Result<MacroProfile, String> {
    let mut name = fallback_name.to_string();
    let mut target_button = TargetButton::Mouse4;
    let mut trigger_mode = TriggerMode::Toggle;
    let mut steps = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        let k = k.trim();
        let v = v.trim();
        match k {
            "name" if !v.is_empty() => name = v.to_string(),
            "target" => {
                if let Some(t) = str_to_target(v) {
                    target_button = t;
                }
            }
            "mode" => {
                if let Some(m) = str_to_mode(v) {
                    trigger_mode = m;
                }
            }
            "step" => {
                let parts: Vec<&str> = v.split(',').collect();
                if parts.len() == 3 {
                    if let (Some(button), Some(action), Ok(delay_ms)) = (
                        str_to_btn(parts[0]),
                        str_to_act(parts[1]),
                        parts[2].trim().parse::<u32>(),
                    ) {
                        steps.push(MacroStep {
                            button,
                            action,
                            delay_ms: delay_ms.max(25),
                        });
                    }
                }
            }
            _ => {}
        }
    }

    Ok(MacroProfile {
        name,
        target_button,
        trigger_mode,
        steps,
    })
}

pub fn default_profiles() -> Vec<MacroProfile> {
    vec![
        MacroProfile {
            name: "Profile 1".to_string(),
            target_button: TargetButton::Mouse4,
            trigger_mode: TriggerMode::Toggle,
            steps: vec![MacroStep {
                button: MouseButton::Left,
                action: StepAction::Click,
                delay_ms: 64,
            }],
        },
        MacroProfile {
            name: "Profile 2".to_string(),
            target_button: TargetButton::Mouse5,
            trigger_mode: TriggerMode::HoldToLoop,
            steps: vec![MacroStep {
                button: MouseButton::Right,
                action: StepAction::Click,
                delay_ms: 40,
            }],
        },
    ]
}

pub fn load_all_profiles() -> Vec<MacroProfile> {
    let dir = profiles_dir();
    let mut list = Vec::new();
    if let Ok(entries) = fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("profile") {
                continue;
            }
            let fallback = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("Profile")
                .to_string();
            if let Ok(content) = fs::read_to_string(&path) {
                if let Ok(p) = deserialize_profile(&content, &fallback) {
                    list.push(p);
                }
            }
        }
    }

    if list.is_empty() {
        list = default_profiles();
        for p in &list {
            let _ = save_profile(p);
        }
    }

    list.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    list
}

pub fn save_profile(profile: &MacroProfile) -> Result<PathBuf, String> {
    let name = profile.name.trim();
    if name.is_empty() {
        return Err("Profile name cannot be empty.".to_string());
    }
    let dir = profiles_dir();
    fs::create_dir_all(&dir).map_err(|e| format!("Failed to create profiles directory: {e}"))?;
    let path = profile_path(name);
    fs::write(&path, serialize_profile(profile))
        .map_err(|e| format!("Failed to save profile: {e}"))?;
    Ok(path)
}

pub fn delete_profile(name: &str) -> Result<(), String> {
    let path = profile_path(name);
    if path.exists() {
        fs::remove_file(&path).map_err(|e| format!("Failed to delete profile: {e}"))?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_profile_roundtrip() {
        let p = MacroProfile {
            name: "Rapid Fire".to_string(),
            target_button: TargetButton::Mouse5,
            trigger_mode: TriggerMode::HoldToLoop,
            steps: vec![
                MacroStep {
                    button: MouseButton::Left,
                    action: StepAction::Click,
                    delay_ms: 30,
                },
                MacroStep {
                    button: MouseButton::Middle,
                    action: StepAction::Press,
                    delay_ms: 100,
                },
            ],
        };
        let text = serialize_profile(&p);
        let parsed = deserialize_profile(&text, "fallback").unwrap();
        assert_eq!(parsed, p);
    }
}
