mod desktop;
mod hypr;
mod record;
mod restore;
mod setup;
mod state;
mod systemd;

use hypr::Hyprland;
use state::{Config, Session, SessionNotInitialized, Store};
use std::error::Error;
use std::process::{Command, ExitCode};
use std::time::{Duration, Instant};

type Result<T> = std::result::Result<T, Box<dyn Error>>;

const SESSION_NOT_INITIALIZED_EXIT: u8 = 78;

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
    let layout = store.begin(&session, config.mode)?;
    if !Command::new("systemctl")
        .args(["--user", "start", "omarchy-resume.service"])
        .status()?
        .success()
    {
        return Err("Could not start the recording service".into());
    }
    if let Some(layout) = layout {
        restore::run(&hyprland, &layout, &config)?;
    }
    Ok(())
}

pub fn capture_before_shutdown(preserve_more_windows: bool) -> Result<()> {
    let deadline = Instant::now() + Duration::from_secs(1);
    let mut child = Command::new(std::env::current_exe()?)
        .arg("capture-final")
        .args(preserve_more_windows.then_some("--preserve-more-windows"))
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
    let status = Command::new("systemctl").arg(action).status()?;
    if !status.success() {
        return Err(format!("systemctl {action} failed: {status}").into());
    }
    Ok(())
}

fn run() -> Result<()> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.first().map(String::as_str) {
        None | Some("-h" | "--help") => {
            println!(
                "Omarchy Session Restore\n\nUsage: omarchy-resume <setup|start|reboot|shutdown>\n  setup     Enable session restore for the current user\n  start     Start the recorder and restore the preceding session\n  reboot    Request a reboot through systemd\n  shutdown  Request a poweroff through systemd"
            );
        }
        Some("--version") if arguments.len() == 1 => {
            println!("omarchy-resume {}", env!("CARGO_PKG_VERSION"))
        }
        Some("setup") if arguments.len() == 1 => setup::run()?,
        Some("start") if arguments.len() == 1 => start()?,
        Some("reboot") if arguments.len() == 1 => power("reboot")?,
        Some("shutdown" | "poweroff") if arguments.len() == 1 => power("poweroff")?,
        Some("record") if arguments.len() == 1 => {
            let (hyprland, store, session) = session()?;
            record::run(&hyprland, &store, &session)?;
        }
        Some("capture-final")
            if arguments.len() == 1
                || matches!(arguments.as_slice(), [_, flag] if flag == "--preserve-more-windows") =>
        {
            let (hyprland, store, session) = session()?;
            store.persist(&session, hyprland.capture()?, arguments.len() == 2)?;
        }
        _ => return Err("Invalid command. Run omarchy-resume --help".into()),
    }
    Ok(())
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("omarchy-resume: {error}");
            if error.is::<SessionNotInitialized>() {
                ExitCode::from(SESSION_NOT_INITIALIZED_EXIT)
            } else {
                ExitCode::FAILURE
            }
        }
    }
}
