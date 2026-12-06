use serde_json::{Value, json};
use std::fs::{self, DirBuilder, File};
use std::io::{Read, Write};
use std::os::unix::fs::{DirBuilderExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, mpsc};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

struct Desktop {
    root: PathBuf,
}

impl Desktop {
    fn new(mode: &str) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = loop {
            let id = NEXT.fetch_add(1, Ordering::Relaxed);
            let directory =
                Path::new("/tmp").join(format!("resume-test-{}-{id}", std::process::id()));
            match DirBuilder::new().mode(0o700).create(&directory) {
                Ok(()) => break directory,
                Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(error) => panic!("could not create test desktop: {error}"),
            }
        };
        let desktop = Self { root };
        desktop.write(
            "config/omarchy-resume/config.json",
            &format!(r#"{{"mode":"{mode}"}}"#),
        );
        desktop.script(
            "bin/systemctl",
            "printf '%s\\n' \"$*\" >> \"$TEST_ROOT/systemctl-commands\"",
        );
        desktop
    }

    fn write(&self, path: &str, contents: &str) {
        let path = self.root.join(path);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, contents).unwrap();
    }

    fn script(&self, path: &str, body: &str) {
        self.write(path, &format!("#!/bin/sh\n{body}\n"));
        fs::set_permissions(self.root.join(path), fs::Permissions::from_mode(0o700)).unwrap();
    }

    fn command(&self, subcommand: &str) -> Command {
        let mut command = Command::new(env!("CARGO_BIN_EXE_omarchy-resume"));
        let bus = self.bus_address();
        command
            .env_clear()
            .env("HOME", &self.root)
            .env("LANG", "C.UTF-8")
            .env("PATH", self.root.join("bin"))
            .env("XDG_CONFIG_HOME", self.root.join("config"))
            .env("XDG_RUNTIME_DIR", self.root.join("r"))
            .env("XDG_STATE_HOME", self.root.join("state"))
            .env("XDG_DATA_HOME", self.root.join("data"))
            .env("XDG_DATA_DIRS", self.root.join("data"))
            .env("HYPRLAND_INSTANCE_SIGNATURE", "test")
            .env("DBUS_SESSION_BUS_ADDRESS", &bus)
            .env("DBUS_SYSTEM_BUS_ADDRESS", &bus)
            .env("TEST_ROOT", &self.root)
            .arg(subcommand);
        if self.root.join("boot-id.so").exists() {
            command
                .env("LD_PRELOAD", self.root.join("boot-id.so"))
                .env("OMARCHY_RESUME_TEST_BOOT_ID", self.root.join("boot-id"));
        }
        command
    }

    fn bus_address(&self) -> String {
        format!("unix:path={}", self.root.join("dbus.sock").display())
    }

    fn snapshot(&self) -> PathBuf {
        self.root.join("state/omarchy-resume/session.json")
    }

    fn run(&self, subcommand: &str) -> Output {
        let output = self.command(subcommand).output().unwrap();
        assert!(
            output.status.success(),
            "{subcommand} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        );
        output
    }

    fn use_boot_id(&self, id: &str) {
        self.write("boot-id", id);
        let shim = self.root.join("boot-id.so");
        if !shim.exists() {
            self.write("boot-id.c", include_str!("fixtures/boot_id.c"));
            let output = Command::new("cc")
                .args(["-shared", "-fPIC", "-o", "boot-id.so", "boot-id.c", "-ldl"])
                .current_dir(&self.root)
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "{}",
                String::from_utf8_lossy(&output.stderr)
            );
        }
    }

    fn launcher(&self, application: &str, id: &str, new_window: bool) {
        self.script(
            "bin/launch-app",
            "printf '%s\\n' \"$*\" >> \"$TEST_ROOT/launches\"",
        );
        let launch = self.root.join("bin/launch-app").display().to_string();
        let mut entry = format!(
            "[Desktop Entry]\nType=Application\nName=Test {application}\nExec={launch} {application} launch\nStartupWMClass={application}\n"
        );
        if new_window {
            entry.push_str(&format!(
                "Actions=new-window;\n[Desktop Action new-window]\nName=New Window\nExec={launch} {application} new-window\n"
            ));
        }
        self.write(&format!("data/applications/{id}.desktop"), &entry);
    }

    fn launches(&self) -> String {
        match fs::read_to_string(self.root.join("launches")) {
            Ok(contents) => contents,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => panic!("could not read launch requests: {error}"),
        }
    }
}

impl Drop for Desktop {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

#[test]
fn power_commands_forward_to_systemctl_without_a_recorder() {
    let desktop = Desktop::new("shutdown-only");
    desktop.run("reboot");
    desktop.run("shutdown");

    assert_eq!(
        fs::read_to_string(desktop.root.join("systemctl-commands")).unwrap(),
        "reboot\npoweroff\n"
    );
    assert!(!desktop.root.join("state").exists());
}

#[test]
fn recorder_requires_session_initialization_without_retrying() {
    let desktop = Desktop::new("shutdown-only");
    desktop.run("setup");
    let result = desktop.command("record").output().unwrap();
    assert_eq!(result.status.code(), Some(78));
    assert!(String::from_utf8_lossy(&result.stderr).contains("omarchy-resume start"));
    let unit = fs::read_to_string(
        desktop
            .root
            .join("config/systemd/user/omarchy-resume.service"),
    )
    .unwrap();
    assert!(
        unit.lines()
            .any(|line| line == "RestartPreventExitStatus=78")
    );
}

#[test]
fn setup_only_installs_the_recorder_and_startup_hook() {
    let desktop = Desktop::new("shutdown-only");
    desktop.run("setup");

    assert!(
        desktop
            .root
            .join("config/systemd/user/omarchy-resume.service")
            .exists()
    );
    assert!(
        desktop
            .root
            .join(".config/omarchy/hooks/post-boot.d/omarchy-resume")
            .exists()
    );
    assert!(!desktop.root.join(".config/omarchy/extensions").exists());

    let menu = ".config/omarchy/extensions/omarchy-menu.jsonc";
    desktop.write(menu, r#"{"system.shutdown":{"action":"my-power-command"}}"#);
    desktop.run("setup");
    assert_eq!(
        fs::read_to_string(desktop.root.join(menu)).unwrap(),
        r#"{"system.shutdown":{"action":"my-power-command"}}"#
    );
}

struct RunningCommand(Child);

impl RunningCommand {
    fn start(desktop: &Desktop, command: &str) -> Self {
        Self(
            desktop
                .command(command)
                .stderr(Stdio::piped())
                .spawn()
                .unwrap(),
        )
    }

    fn expect_success(&mut self) {
        let status = wait_for(Duration::from_secs(8), "command to finish", || {
            self.0.try_wait().unwrap()
        });
        let mut stderr = String::new();
        self.0
            .stderr
            .take()
            .unwrap()
            .read_to_string(&mut stderr)
            .unwrap();
        assert!(status.success(), "command failed: {stderr}");
    }
}

impl Drop for RunningCommand {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Logind {
    service: RunningCommand,
    _bus: RunningCommand,
    report: PathBuf,
}

impl Logind {
    fn start(desktop: &Desktop) -> Self {
        desktop.write("logind.c", include_str!("fixtures/logind.c"));
        let output = Command::new("cc")
            .args(["logind.c", "-lsystemd", "-o", "logind"])
            .current_dir(&desktop.root)
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );

        let address = desktop.bus_address();
        let bus = RunningCommand(
            Command::new("dbus-daemon")
                .args(["--session", "--nofork", "--address", &address])
                .env("XDG_RUNTIME_DIR", &desktop.root)
                .spawn()
                .unwrap(),
        );
        wait_for(Duration::from_secs(5), "the private D-Bus socket", || {
            desktop.root.join("dbus.sock").exists().then_some(())
        });

        let report = desktop.root.join("logind-report");
        let service = RunningCommand(
            Command::new(desktop.root.join("logind"))
                .env("DBUS_SESSION_BUS_ADDRESS", address)
                .stdin(Stdio::piped())
                .stdout(File::create(&report).unwrap())
                .spawn()
                .unwrap(),
        );
        let logind = Self {
            service,
            _bus: bus,
            report,
        };
        logind.wait_for("ready", 1);
        logind
    }

    fn wait_for(&self, message: &str, count: usize) {
        wait_for(Duration::from_secs(5), message, || {
            (fs::read_to_string(&self.report)
                .unwrap()
                .lines()
                .filter(|line| *line == message)
                .count()
                >= count)
                .then_some(())
        });
    }

    fn prepare_for_shutdown(&mut self, active: bool) {
        self.service
            .0
            .stdin
            .as_mut()
            .unwrap()
            .write_all(if active { b"1" } else { b"0" })
            .unwrap();
    }
}

struct Request {
    command: String,
    at: Instant,
}

struct Compositor {
    ipc: PathBuf,
    events: UnixListener,
    requests: mpsc::Receiver<Request>,
    windows: Arc<Mutex<Vec<Value>>>,
    startup_cover: Arc<Mutex<bool>>,
    thread: Option<JoinHandle<()>>,
}

impl Compositor {
    fn new(desktop: &Desktop, windows: Vec<Value>) -> Self {
        let directory = desktop.root.join("r/hypr/test");
        fs::create_dir_all(&directory).unwrap();
        let ipc = directory.join(".socket.sock");
        let listener = UnixListener::bind(&ipc).unwrap();
        let events = UnixListener::bind(directory.join(".socket2.sock")).unwrap();
        events.set_nonblocking(true).unwrap();
        let windows = Arc::new(Mutex::new(windows));
        let clients = Arc::clone(&windows);
        let startup_cover = Arc::new(Mutex::new(false));
        let cover = Arc::clone(&startup_cover);
        let (send, requests) = mpsc::channel();
        let thread = thread::spawn(move || {
            for connection in listener.incoming() {
                let mut stream = connection.unwrap();
                let mut buffer = [0; 8192];
                let length = stream.read(&mut buffer).unwrap();
                if length == 0 {
                    break;
                }
                let command = String::from_utf8(buffer[..length].to_vec()).unwrap();
                let at = Instant::now();
                let reply = match command.as_str() {
                    "j/monitors" => json!([{
                        "id": 1, "name": "Test-1", "x": 0, "y": 0,
                        "width": 1920, "height": 1080, "scale": 1, "transform": 0, "focused": true
                    }])
                    .to_string(),
                    "j/clients" => serde_json::to_string(&*clients.lock().unwrap()).unwrap(),
                    "j/layers" => {
                        let background = json!({"namespace": "omarchy-background"});
                        let overlay = if *cover.lock().unwrap() {
                            vec![background.clone()]
                        } else {
                            Vec::new()
                        };
                        json!({ "Test-1": { "levels": { "0": [background], "3": overlay } } })
                            .to_string()
                    }
                    request if request.starts_with("/eval ") => "ok".into(),
                    _ => panic!("unexpected Hyprland IPC request: {command}"),
                };
                stream.write_all(reply.as_bytes()).unwrap();
                send.send(Request { command, at }).unwrap();
            }
        });
        Self {
            ipc,
            events,
            requests,
            windows,
            startup_cover,
            thread: Some(thread),
        }
    }

    fn set_windows(&self, windows: Vec<Value>) {
        *self.windows.lock().unwrap() = windows;
    }

    fn open_events(&self) -> UnixStream {
        wait_for(
            Duration::from_secs(5),
            "Hyprland event connection",
            || match self.events.accept() {
                Ok((stream, _)) => Some(stream),
                Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => None,
                Err(error) => panic!("could not accept event connection: {error}"),
            },
        )
    }

    fn observed(&self) -> Vec<Request> {
        self.requests.try_iter().collect()
    }

    fn wait_for_capture(&self) -> Instant {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let request = self
                .requests
                .recv_timeout(deadline.saturating_duration_since(Instant::now()))
                .expect("timed out waiting for a Hyprland snapshot query");
            if request.command == "j/clients" {
                return request.at;
            }
        }
    }
}

impl Drop for Compositor {
    fn drop(&mut self) {
        if UnixStream::connect(&self.ipc).is_ok() {
            let result = self.thread.take().unwrap().join();
            if !thread::panicking() {
                result.unwrap();
            }
        }
    }
}

fn wait_for<T>(
    timeout: Duration,
    description: &str,
    mut condition: impl FnMut() -> Option<T>,
) -> T {
    let deadline = Instant::now() + timeout;
    loop {
        if let Some(value) = condition() {
            return value;
        }
        assert!(
            Instant::now() < deadline,
            "timed out waiting for {description}"
        );
        thread::sleep(Duration::from_millis(15));
    }
}

fn window(application: &str, address: &str, workspace: u32, floating: bool) -> Value {
    json!({
        "class": application, "initialClass": application, "address": address, "mapped": true,
        "workspace": { "id": workspace, "name": workspace.to_string() }, "monitor": 1,
        "floating": floating, "at": [90, 140], "size": [600, 420]
    })
}

#[test]
fn a_new_boot_restores_the_preceding_session_once_and_reuses_existing_windows() {
    let desktop = Desktop::new("shutdown-only");
    desktop.use_boot_id("11111111-1111-4111-8111-111111111111\n");
    desktop.launcher("editor", "org.example.Editor", true);
    desktop.launcher("viewer", "viewer", false);
    let compositor = Compositor::new(
        &desktop,
        vec![
            window("editor", "0x101", 2, true),
            window("editor", "0x102", 4, false),
            window("viewer", "0x103", 6, false),
        ],
    );
    desktop.run("start");
    let mut logind = Logind::start(&desktop);
    {
        let _recorder = RunningCommand::start(&desktop, "record");
        logind.wait_for("inhibited", 1);
        logind.prepare_for_shutdown(true);
        wait_for(Duration::from_secs(5), "shutdown snapshot", || {
            desktop.snapshot().exists().then_some(())
        });
    }
    compositor.observed();

    desktop.use_boot_id("22222222-2222-4222-8222-222222222222\n");
    let editor = window("editor", "0x201", 1, false);
    compositor.set_windows(vec![editor.clone()]);
    *compositor.startup_cover.lock().unwrap() = true;
    let mut restore = RunningCommand::start(&desktop, "start");
    for _ in 0..2 {
        let request = compositor
            .requests
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        assert_eq!(request.command, "j/layers");
        assert!(desktop.launches().is_empty());
    }
    *compositor.startup_cover.lock().unwrap() = false;
    let mut events = compositor.open_events();
    wait_for(Duration::from_secs(5), "viewer desktop launcher", || {
        desktop.launches().contains("viewer launch\n").then_some(())
    });
    let viewer = window("viewer", "0x202", 1, false);
    compositor.set_windows(vec![editor.clone(), viewer.clone()]);
    writeln!(events, "openwindow>>202,1,viewer,Viewer").unwrap();
    wait_for(Duration::from_secs(5), "editor new-window action", || {
        desktop
            .launches()
            .contains("editor new-window\n")
            .then_some(())
    });
    compositor.set_windows(vec![editor, viewer, window("editor", "0x203", 1, false)]);
    writeln!(events, "openwindow>>203,1,editor,Editor").unwrap();
    restore.expect_success();

    let placement = compositor
        .observed()
        .into_iter()
        .map(|request| request.command)
        .collect::<Vec<_>>()
        .join("\n");
    assert!(placement.contains(r#"window="address:0x201",workspace="2",follow=false"#));
    assert!(placement.contains(r#"window="address:0x201",x=90,y=140,relative=false"#));
    assert!(placement.contains(r#"window="address:0x201",x=600,y=420,relative=false"#));
    assert!(placement.contains(r#"window="address:0x202",workspace="6",follow=false"#));
    assert!(placement.contains(r#"window="address:0x203",workspace="4",follow=false"#));
    assert_eq!(desktop.launches(), "viewer launch\neditor new-window\n");

    desktop.run("start");
    assert!(
        compositor.observed().is_empty(),
        "the session snapshot was restored twice"
    );
    assert_eq!(desktop.launches(), "viewer launch\neditor new-window\n");
}

#[test]
fn continuous_recording_restarts_capture_and_discards_a_pending_write_after_an_event() {
    let desktop = Desktop::new("continuous");
    let compositor = Compositor::new(&desktop, vec![window("editor", "0x101", 1, false)]);
    let snapshot = desktop.snapshot();
    desktop.run("start");
    let mut logind = Logind::start(&desktop);
    let _recorder = RunningCommand::start(&desktop, "record");
    let mut events = compositor.open_events();
    logind.wait_for("inhibited", 1);

    writeln!(events, "openwindow>>101,1,editor,Editor").unwrap();
    thread::sleep(Duration::from_secs(1));
    compositor.set_windows(vec![window("editor", "0x101", 3, false)]);
    let last_event = Instant::now();
    writeln!(events, "movewindowv2>>101,3,3").unwrap();
    let first_capture = compositor.wait_for_capture();
    assert!(
        first_capture >= last_event + Duration::from_secs(10),
        "a relevant event did not restart the capture delay"
    );
    assert!(
        !snapshot.exists(),
        "the snapshot was written during capture"
    );

    compositor.set_windows(vec![window("editor", "0x101", 5, false)]);
    let moved = Instant::now();
    writeln!(events, "movewindowv2>>101,5,5").unwrap();
    let second_capture = compositor.wait_for_capture();
    assert!(
        second_capture >= moved + Duration::from_secs(10),
        "the pending write prevented a fresh capture"
    );

    wait_for(
        Duration::from_secs(35),
        "session snapshot to be written",
        || snapshot.exists().then_some(()),
    );
    assert!(
        Instant::now() >= second_capture + Duration::from_secs(30),
        "the session snapshot was written before the new deadline"
    );
    let saved: Value = serde_json::from_str(&fs::read_to_string(snapshot).unwrap()).unwrap();
    assert_eq!(saved["layout"]["windows"][0]["workspace"], "5");

    compositor.set_windows(vec![window("editor", "0x101", 6, false)]);
    logind.prepare_for_shutdown(true);
    wait_for(
        Duration::from_secs(5),
        "continuous mode final snapshot",
        || {
            let saved: Value = serde_json::from_slice(&fs::read(desktop.snapshot()).ok()?).ok()?;
            (saved["layout"]["windows"][0]["workspace"] == "6").then_some(())
        },
    );
}

#[test]
fn continuous_recording_keeps_the_checkpoint_when_shutdown_follows_window_closures() {
    let desktop = Desktop::new("continuous");
    let ghostty = window("ghostty", "0x101", 1, false);
    let compositor = Compositor::new(
        &desktop,
        vec![ghostty.clone(), window("editor", "0x102", 2, false)],
    );
    desktop.run("start");
    desktop.run("capture-final");
    let saved = fs::read(desktop.snapshot()).unwrap();
    compositor.observed();
    let mut logind = Logind::start(&desktop);
    let _recorder = RunningCommand::start(&desktop, "record");
    let mut events = compositor.open_events();
    logind.wait_for("inhibited", 1);

    compositor.set_windows(vec![ghostty]);
    writeln!(events, "closewindow>>102").unwrap();
    logind.prepare_for_shutdown(true);
    compositor.wait_for_capture();
    logind.prepare_for_shutdown(false);
    logind.wait_for("inhibited", 2);
    assert_eq!(fs::read(desktop.snapshot()).unwrap(), saved);
}

#[test]
fn shutdown_only_waits_for_logind_and_captures_once_per_shutdown() {
    let desktop = Desktop::new("shutdown-only");
    let compositor = Compositor::new(&desktop, vec![window("editor", "0x101", 1, false)]);
    let snapshot = desktop.snapshot();
    desktop.run("start");
    assert_eq!(
        fs::read_to_string(desktop.root.join("systemctl-commands")).unwrap(),
        "--user start omarchy-resume.service\n"
    );
    let mut logind = Logind::start(&desktop);
    let _recorder = RunningCommand::start(&desktop, "record");
    logind.wait_for("inhibited", 1);

    // Wait past the normal capture delay to catch accidental background work.
    thread::sleep(Duration::from_secs(11));
    assert_eq!(
        compositor.events.accept().unwrap_err().kind(),
        std::io::ErrorKind::WouldBlock
    );
    assert!(compositor.observed().is_empty());
    assert!(!snapshot.exists());

    logind.prepare_for_shutdown(true);
    wait_for(Duration::from_secs(5), "shutdown-only snapshot", || {
        snapshot.exists().then_some(())
    });
    let saved: Value = serde_json::from_slice(&fs::read(&snapshot).unwrap()).unwrap();
    assert_eq!(saved["layout"]["windows"][0]["workspace"], "1");

    compositor.set_windows(vec![window("editor", "0x101", 4, false)]);
    logind.prepare_for_shutdown(true);
    logind.prepare_for_shutdown(false);
    logind.wait_for("inhibited", 2);
    assert_eq!(
        compositor
            .observed()
            .iter()
            .filter(|request| request.command == "j/clients")
            .count(),
        1
    );
    assert_eq!(
        serde_json::from_slice::<Value>(&fs::read(snapshot).unwrap()).unwrap(),
        saved
    );
}
