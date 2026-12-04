mod desktop;
mod hypr;
mod record;
mod restore;
mod setup;
mod state;
mod systemd;

use hypr::Hyprland;
use state::{Config, Mode, Session, Store};
use std::error::Error;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

pub fn report<T, E: std::fmt::Display>(result: std::result::Result<T, E>) -> Option<T> {
    match result {
        Ok(value) => Some(value),
        Err(error) => {
            eprintln!("omarchy-resume: {error}");
            None
        }
    }
}

fn session() -> Result<(Hyprland, Store, Session)> {
    let hyprland = Hyprland::connect()?;
    let session = Session::current(&hyprland.signature)?;
    Ok((hyprland, Store::open()?, session))
}

fn start() -> Result<()> {
    let (hyprland, store, session) = session()?;
    let config = Config::load()?;
    let (mode, layout) = store.begin(&session, config.mode)?;
    if mode == Mode::Continuous {
        let status = Command::new("systemctl")
            .args(["--user", "start", "omarchy-resume.service"])
            .status();
        if let Some(status) = report(status)
            && !status.success()
        {
            eprintln!("omarchy-resume: could not start the recording service");
        }
    }
    if let Some(layout) = layout {
        restore::run(&hyprland, &layout, &config)?;
    }
    Ok(())
}

pub fn capture_before_shutdown() -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut child = Command::new(std::env::current_exe()?)
        .arg("capture-final")
        .spawn()?;
    loop {
        if let Some(status) = child.try_wait()? {
            return if status.success() {
                Ok(())
            } else {
                Err("Final capture failed".into())
            };
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            let _ = child.kill();
            let _ = child.try_wait();
            return Err("Final capture timed out".into());
        }
        std::thread::sleep(remaining.min(Duration::from_millis(10)));
    }
}

fn power(action: &str) -> Result<()> {
    report(capture_before_shutdown());
    let status = Command::new("omarchy").args(["system", action]).status();
    if !status.as_ref().is_ok_and(|status| status.success()) {
        if let Ok((_, store, session)) = session() {
            report(store.resume_recording(&session));
        }
        return Err(format!("Omarchy could not {action}: {}", status?).into());
    }
    Ok(())
}

fn run() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.first().map(String::as_str) {
        None | Some("-h" | "--help") => {
            println!(
                "Omarchy Session Restore\n\nUsage: omarchy-resume <setup|start|reboot|shutdown>\n  setup     Enable session restore for the current user\n  start     Restore the preceding session and start recording if enabled\n  reboot    Save the current session and reboot through Omarchy\n  shutdown  Save the current session and power off through Omarchy"
            );
        }
        Some("--version") if arguments.len() == 1 => {
            println!("omarchy-resume {}", env!("CARGO_PKG_VERSION"))
        }
        Some("setup") if arguments.len() == 1 => setup::run()?,
        Some("start") if arguments.len() == 1 => start()?,
        Some("reboot") if arguments.len() == 1 => power("reboot")?,
        Some("shutdown" | "poweroff") if arguments.len() == 1 => power("shutdown")?,
        Some("record") if arguments.len() == 1 => {
            let (hyprland, store, session) = session()?;
            record::run(&hyprland, &store, &session)?;
        }
        Some("capture-final") if arguments.len() == 1 => {
            let (hyprland, store, session) = session()?;
            store.final_capture(&session, || hyprland.capture())?;
        }
        _ => return Err("Invalid command. Run omarchy-resume --help".into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    if report(run()).is_some() {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
