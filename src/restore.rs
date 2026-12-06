use crate::desktop::DesktopLauncher;
use crate::hypr::{Hyprland, Layout, Placement, lua_string};
use crate::state::Config;
use crate::{Result, report};
use std::collections::{BTreeMap, HashSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

struct Catalog {
    helper: PathBuf,
    launchers: Vec<DesktopLauncher>,
}

impl Catalog {
    fn load() -> Result<Self> {
        let helper = std::env::current_exe()?.with_file_name("omarchy-resume-launcher");
        let output = Command::new(&helper).arg("catalog").output()?;
        if !output.status.success() {
            return Err(format!(
                "Could not read desktop launchers: {}",
                String::from_utf8_lossy(&output.stderr).trim()
            )
            .into());
        }
        let launchers = serde_json::from_slice(&output.stdout)?;
        Ok(Self { helper, launchers })
    }

    fn resolve(&self, application: &str, config: &Config) -> Option<&DesktopLauncher> {
        if let Some(id) = config.launchers.get(application) {
            return self.launchers.iter().find(|launcher| launcher.id == *id);
        }
        let id = format!("{application}.desktop");
        if let Some(launcher) = self.launchers.iter().find(|launcher| launcher.id == id) {
            return Some(launcher);
        }
        let mut matches = self.launchers.iter().filter(|launcher| {
            launcher.id.eq_ignore_ascii_case(&id)
                || launcher
                    .startup_class
                    .as_deref()
                    .is_some_and(|class| class.eq_ignore_ascii_case(application))
        });
        let candidate = matches.next()?;
        matches.next().is_none().then_some(candidate)
    }
}

fn launch(helper: &Path, id: &str, action: Option<&str>) -> Result<()> {
    let status = Command::new(helper)
        .args(["launch", id])
        .args(action)
        .status()?;
    if !status.success() {
        return Err(format!("Could not launch {id}").into());
    }
    Ok(())
}

struct Application<'a> {
    launcher: &'a DesktopLauncher,
    placements: Vec<&'a Placement>,
    matched: usize,
}

impl Application<'_> {
    fn remaining(&self) -> usize {
        self.placements.len() - self.matched
    }
}

fn new_window(line: &[u8]) -> bool {
    line.starts_with(b"openwindow>>") || line.starts_with(b"windowtitlev2>>")
}

pub fn run(hyprland: &Hyprland, layout: &Layout, config: &Config) -> Result<()> {
    if layout.windows.is_empty() {
        return Ok(());
    }
    hyprland.wait_for_startup_cover()?;
    let catalog = Catalog::load()?;
    let mut applications = BTreeMap::new();
    let mut unresolved = HashSet::new();
    for placement in &layout.windows {
        if let Some(launcher) = catalog.resolve(&placement.application, config) {
            applications
                .entry(launcher.id.as_str())
                .or_insert_with(|| Application {
                    launcher,
                    placements: Vec::new(),
                    matched: 0,
                })
                .placements
                .push(placement);
        } else if unresolved.insert(placement.application.as_str()) {
            eprintln!(
                "omarchy-resume: no unambiguous desktop launcher for {:?}",
                placement.application
            );
        }
    }
    if applications.is_empty() {
        return Ok(());
    }
    let mut events = hyprland.events()?;
    let mut seen = HashSet::new();
    place_new_windows(
        hyprland,
        layout,
        config,
        &catalog,
        &mut applications,
        &mut seen,
    )?;
    for application in applications
        .values()
        .filter(|application| application.matched == 0)
    {
        report(launch(&catalog.helper, &application.launcher.id, None));
    }
    let start = Instant::now();
    let new_actions_at = start + Duration::from_secs(3);
    let finish_at = start + Duration::from_secs(8);
    let mut actions_sent = false;
    while applications
        .values()
        .any(|application| application.remaining() > 0)
    {
        let now = Instant::now();
        if now >= finish_at {
            break;
        }
        let next = if actions_sent {
            finish_at
        } else {
            new_actions_at
        };
        let changed = events.wait(next.saturating_duration_since(now), new_window)?;
        let grace_elapsed = !actions_sent && Instant::now() >= new_actions_at;
        if changed || grace_elapsed || Instant::now() >= finish_at {
            report(place_new_windows(
                hyprland,
                layout,
                config,
                &catalog,
                &mut applications,
                &mut seen,
            ));
        }
        if grace_elapsed {
            actions_sent = true;
            for application in applications
                .values()
                .filter(|application| application.matched > 0)
            {
                if let Some(action) = &application.launcher.new_window {
                    for _ in 0..application.remaining() {
                        if report(launch(
                            &catalog.helper,
                            &application.launcher.id,
                            Some(action),
                        ))
                        .is_none()
                        {
                            break;
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

fn place_new_windows(
    hyprland: &Hyprland,
    layout: &Layout,
    config: &Config,
    catalog: &Catalog,
    applications: &mut BTreeMap<&str, Application<'_>>,
    seen: &mut HashSet<String>,
) -> Result<()> {
    let mut positions = Vec::new();
    let mut commands = String::new();
    for client in hyprland.clients()? {
        let Some(current_workspace) = client.workspace() else {
            continue;
        };
        if seen.contains(&client.address) {
            continue;
        }
        let Some(launcher) = catalog.resolve(client.application(), config) else {
            continue;
        };
        let Some(application) = applications.get_mut(launcher.id.as_str()) else {
            continue;
        };
        let Some(placement) = application.placements.get(application.matched) else {
            continue;
        };
        application.matched += 1;
        seen.insert(client.address.clone());
        let window = lua_string(&format!("address:{}", client.address));
        if placement.workspace != current_workspace {
            let workspace = lua_string(&placement.workspace);
            writeln!(
                commands,
                "hl.dispatch(hl.dsp.window.move({{window={window},workspace={workspace},follow=false}}))"
            )?;
        }
        let floating = if placement.bounds.is_some() {
            "on"
        } else {
            "off"
        };
        writeln!(
            commands,
            "hl.dispatch(hl.dsp.window.float({{window={window},action=\"{floating}\"}}))"
        )?;
        if placement.bounds.is_some() {
            positions.push((client.address, *placement));
        }
    }
    report(hyprland.apply(&commands));
    if positions.is_empty() {
        return Ok(());
    }

    // Query after moving workspaces because a restored workspace may be on a different screen.
    let outputs = hyprland.outputs()?;
    let clients = hyprland.clients()?;
    let displays_match = outputs.len() == layout.monitors.len()
        && outputs
            .iter()
            .all(|output| layout.monitors.contains(&output.monitor));
    let mut commands = String::new();
    for (address, placement) in positions {
        let Some(client) = clients.iter().find(|client| client.address == address) else {
            continue;
        };
        let mut bounds = placement.bounds.unwrap();
        let current_output = outputs.iter().find(|output| output.id == client.monitor);
        let same_output = current_output
            .is_some_and(|output| Some(&output.monitor.name) == placement.monitor.as_ref());
        if !displays_match || !same_output {
            let output = current_output
                .or_else(|| outputs.iter().find(|output| output.focused))
                .or_else(|| outputs.first());
            let Some(output) = output else { continue };
            let old = layout
                .monitors
                .iter()
                .find(|monitor| Some(&monitor.name) == placement.monitor.as_ref());
            bounds = bounds.on_monitor(old, &output.monitor);
        }
        let window = lua_string(&format!("address:{address}"));
        let [w, h] = bounds.size;
        let [x, y] = bounds.at;
        writeln!(
            commands,
            "hl.dispatch(hl.dsp.window.resize({{window={window},x={w},y={h},relative=false}}))"
        )?;
        writeln!(
            commands,
            "hl.dispatch(hl.dsp.window.move({{window={window},x={x},y={y},relative=false}}))"
        )?;
    }
    report(hyprland.apply(&commands));
    Ok(())
}
