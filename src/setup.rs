use crate::Result;
use crate::state::{write_atomic, xdg_directory};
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
    let unit = xdg_directory("XDG_CONFIG_HOME", ".config")?
        .with_file_name("systemd")
        .join("user/omarchy-resume.service");
    let hook_contents = format!("{FILE_MARKER}exec {shell_path} start\n");
    let unit_contents = format!(
        "{FILE_MARKER}[Unit]\nDescription=Omarchy Session Restore recorder\nPartOf=graphical-session.target\n\n[Service]\nType=exec\nExecStart=\"{systemd_path}\" record\nRestart=on-failure\nRestartPreventExitStatus={}\nRestartSec=2s\n",
        crate::SESSION_NOT_INITIALIZED_EXIT
    );
    check_owned(&hook, &hook_contents)?;
    check_owned(&unit, &unit_contents)?;
    write_text(&hook, &hook_contents, 0o700)?;
    write_text(&unit, &unit_contents, 0o644)?;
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
