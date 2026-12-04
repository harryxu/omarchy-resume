use crate::Result;
use crate::state::{write_atomic, xdg_directory};
use serde_json::{Value, value::RawValue};
use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;

const FILE_MARKER: &str = "# Created by omarchy-resume setup\n";

pub fn run() -> Result<()> {
    let executable = std::env::current_exe()?;
    if !executable
        .with_file_name("omarchy-resume-launcher")
        .is_file()
    {
        return Err("Install both omarchy-resume binaries before running setup".into());
    }
    let executable = executable
        .to_str()
        .ok_or("The executable path is not UTF-8")?;
    if executable.contains(['\n', '\r']) {
        return Err("Unsupported executable path".into());
    }
    let shell_path = format!("'{}'", executable.replace('\'', "'\\''"));
    let systemd_path = executable
        .replace('\\', "\\\\")
        .replace('"', "\\\"")
        .replace('%', "%%")
        .replace('$', "$$");
    let home = PathBuf::from(std::env::var_os("HOME").ok_or("HOME is unset")?);
    let omarchy = home.join(".config/omarchy");
    let hook = omarchy.join("hooks/post-boot.d/omarchy-resume");
    let menu = omarchy.join("extensions/omarchy-menu.jsonc");
    let unit = xdg_directory("XDG_CONFIG_HOME", ".config")?
        .with_file_name("systemd")
        .join("user/omarchy-resume.service");
    let distribution = std::env::var_os("OMARCHY_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/omarchy"));
    let stock = fs::read_to_string(distribution.join("default/omarchy/omarchy-menu.jsonc"))?;
    let stock = normalize_menu(&stock);
    let (items, _) = menu_items(&stock)?;
    let additions = ["reboot", "shutdown"].map(|action| -> Result<(String, Value)> {
        let id = format!("system.{action}");
        let item = items
            .get(&id)
            .ok_or_else(|| format!("Omarchy menu action {id} is unavailable"))?;
        let mut item: Value = serde_json::from_str(item.get())?;
        item["action"] = Value::String(format!("{shell_path} {action}"));
        Ok((id, item))
    });
    let additions = additions.into_iter().collect::<Result<Vec<_>>>()?;
    let current_menu = read_text(&menu)?;
    let updated = add_menu_items(current_menu.as_deref().unwrap_or("{}"), &additions)?;
    let hook_contents = format!("{FILE_MARKER}exec {shell_path} start\n");
    let unit_contents = format!(
        "{FILE_MARKER}[Unit]\nDescription=Omarchy Session Restore recorder\nPartOf=graphical-session.target\n\n[Service]\nType=exec\nExecStart=\"{systemd_path}\" record\nRestart=on-failure\nRestartSec=2s\n"
    );
    check_owned(&hook, &hook_contents)?;
    check_owned(&unit, &unit_contents)?;
    write_text(&hook, &hook_contents, 0o700)?;
    write_text(&unit, &unit_contents, 0o644)?;
    if let Some(updated) = updated {
        if read_text(&menu)? != current_menu {
            return Err("The Omarchy menu changed during setup. Run setup again".into());
        }
        write_text(&menu, &updated, 0o600)?;
    }
    if !Command::new("systemctl")
        .args(["--user", "daemon-reload"])
        .status()?
        .success()
    {
        return Err("Could not reload the systemd user manager".into());
    }
    println!("Omarchy Session Restore is configured. It starts at the next Omarchy login.");
    Ok(())
}

fn read_text(path: &Path) -> Result<Option<String>> {
    match fs::read_to_string(path) {
        Ok(text) => Ok(Some(text)),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn check_owned(path: &Path, contents: &str) -> Result<()> {
    if let Some(existing) = read_text(path)?
        && existing != contents
        && !existing.starts_with(FILE_MARKER)
    {
        return Err(format!(
            "{} is already used by another configuration",
            path.display()
        )
        .into());
    }
    Ok(())
}

fn write_text(path: &Path, contents: &str, mode: u32) -> Result<()> {
    if read_text(path)?.as_deref() == Some(contents) {
        return Ok(());
    }
    let path = if path.symlink_metadata().is_ok_and(|meta| meta.is_symlink()) {
        path.canonicalize()?
    } else {
        path.to_owned()
    };
    fs::create_dir_all(path.parent().ok_or("Missing configuration directory")?)?;
    write_atomic(&path, mode, |file| {
        file.write_all(contents.as_bytes())?;
        Ok(())
    })
}

// Omarchy accepts line comments and trailing commas. Mask them in a copy so
// the parsed object offsets still point into the original file.
fn normalize_menu(raw: &str) -> Vec<u8> {
    let mut offset = 0;
    let mut bytes = raw.as_bytes().to_vec();
    for line in raw.split_inclusive('\n') {
        if line.trim_start().starts_with("//") {
            bytes[offset..offset + line.trim_end_matches('\n').len()].fill(b' ');
        }
        offset += line.len();
    }
    let mut quoted = false;
    let mut escaped = false;
    for index in 0..bytes.len() {
        let byte = bytes[index];
        if escaped {
            escaped = false;
        } else if quoted && byte == b'\\' {
            escaped = true;
        } else if byte == b'"' {
            quoted = !quoted;
        } else if !quoted
            && byte == b','
            && bytes[index + 1..]
                .iter()
                .find(|byte| !byte.is_ascii_whitespace())
                .is_some_and(|byte| matches!(byte, b'}' | b']'))
        {
            bytes[index] = b' ';
        }
    }
    bytes
}

fn menu_items(normalized: &[u8]) -> Result<(BTreeMap<String, &RawValue>, usize)> {
    let root: BTreeMap<String, &RawValue> = serde_json::from_slice(normalized)?;
    if let Some(items) = root
        .get("items")
        .filter(|items| items.get().starts_with('{'))
    {
        let offset = items.get().as_ptr() as usize - normalized.as_ptr() as usize;
        return Ok((serde_json::from_str(items.get())?, offset));
    }
    let offset = normalized
        .iter()
        .position(|byte| *byte == b'{')
        .ok_or("Missing Omarchy menu object")?;
    Ok((root, offset))
}

fn add_menu_items(raw: &str, additions: &[(String, Value)]) -> Result<Option<String>> {
    let normalized = normalize_menu(raw);
    if normalized.iter().all(u8::is_ascii_whitespace) {
        return add_menu_items(&format!("{raw}\n{{}}"), additions);
    }
    let (existing, offset) = menu_items(&normalized)?;
    let mut lines = Vec::new();
    for (id, row) in additions {
        if let Some(item) = existing.get(id) {
            let item: Value = serde_json::from_str(item.get())?;
            if item["action"] != row["action"] {
                return Err(
                    format!("Omarchy menu action {id} already has a custom override").into(),
                );
            }
        } else {
            lines.push(format!(
                "  {}: {}",
                serde_json::to_string(id)?,
                serde_json::to_string(row)?
            ));
        }
    }
    if lines.is_empty() {
        return Ok(None);
    }
    let (before, after) = raw.split_at(offset + 1);
    let separator = if existing.is_empty() { "" } else { "," };
    Ok(Some(format!(
        "{before}\n{}{separator}\n{after}",
        lines.join(",\n")
    )))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn setup_preserves_nested_menu_comments_and_order() {
        let raw = "{\n  // settings\n  \"items\": {\n    // keep this\n    \"custom\": {\"label\": \"Existing\"},\n  },\n}\n";
        let additions = [(
            "system.reboot".into(),
            serde_json::json!({"action": "omarchy-resume reboot"}),
        )];
        let edited = add_menu_items(raw, &additions).unwrap().unwrap();
        assert!(
            edited.contains(
                "\n    // keep this\n    \"custom\": {\"label\": \"Existing\"},\n  },\n}"
            )
        );
        assert!(add_menu_items(&edited, &additions).unwrap().is_none());
    }

    #[test]
    fn setup_refuses_existing_power_overrides() {
        let raw = "{\"system.reboot\":{\"action\":\"custom reboot\"}}";
        let additions = [(
            "system.reboot".into(),
            serde_json::json!({"action": "omarchy-resume reboot"}),
        )];
        assert!(add_menu_items(raw, &additions).is_err());
    }
}
