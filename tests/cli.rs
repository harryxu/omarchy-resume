use serde_json::{Value, json};
use std::fs::{self, DirBuilder};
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
        desktop.script("bin/systemctl", "exit 0");
        desktop.script(
            "bin/omarchy",
            "printf '%s\\n' \"$*\" >> \"$TEST_ROOT/power-commands\"",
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
        let bus = format!("unix:path={}", self.root.join("no-dbus").display());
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
fn power_commands_proceed_when_the_session_snapshot_cannot_be_captured() {
    for action in ["reboot", "shutdown"] {
        let desktop = Desktop::new("shutdown-only");
        desktop.run("start");

        let result = desktop.run(action);

        assert!(String::from_utf8_lossy(&result.stderr).contains("Final capture failed"));
        assert_eq!(
            fs::read_to_string(desktop.root.join("power-commands")).unwrap(),
            format!("system {action}\n")
        );
    }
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

struct Request {
    command: String,
    at: Instant,
}

struct Compositor {
    ipc: PathBuf,
    events: UnixListener,
    requests: mpsc::Receiver<Request>,
    windows: Arc<Mutex<Vec<Value>>>,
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
    desktop.run("reboot");
    compositor.observed();

    desktop.use_boot_id("22222222-2222-4222-8222-222222222222\n");
    let editor = window("editor", "0x201", 1, false);
    compositor.set_windows(vec![editor.clone()]);
    let mut restore = RunningCommand::start(&desktop, "start");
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
    let snapshot = desktop.root.join("state/omarchy-resume/session.json");
    desktop.run("start");
    let _recorder = RunningCommand::start(&desktop, "record");
    let mut events = compositor.open_events();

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
}
