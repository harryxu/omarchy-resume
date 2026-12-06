use crate::Result;
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::UnixStream;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq)]
pub struct Layout {
    pub windows: Vec<Placement>,
    pub monitors: Vec<Monitor>,
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Placement {
    pub application: String,
    pub workspace: String,
    pub bounds: Option<Bounds>,
    pub monitor: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Serialize, PartialEq)]
pub struct Bounds {
    pub at: [i32; 2],
    pub size: [i32; 2],
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Monitor {
    pub name: String,
    pub x: i32,
    pub y: i32,
    pub width: i32,
    pub height: i32,
    pub scale: f64,
    pub transform: u8,
    #[serde(default)]
    pub reserved: [i32; 4],
}

#[derive(Deserialize)]
pub struct Output {
    pub id: i32,
    pub focused: bool,
    #[serde(flatten)]
    pub monitor: Monitor,
}

#[derive(Deserialize)]
struct Workspace {
    id: i32,
    name: String,
}

#[derive(Deserialize)]
pub struct Client {
    pub address: String,
    mapped: bool,
    at: [i32; 2],
    size: [i32; 2],
    workspace: Workspace,
    floating: bool,
    pub monitor: i32,
    class: String,
    #[serde(rename = "initialClass")]
    initial_class: String,
}

impl Client {
    pub fn application(&self) -> &str {
        if self.initial_class.is_empty() {
            &self.class
        } else {
            &self.initial_class
        }
    }

    pub fn workspace(&self) -> Option<String> {
        let name = &self.workspace.name;
        if !self.mapped || self.application().is_empty() || name.is_empty() {
            return None;
        }
        if name == "special:scratchpad" {
            return Some(name.clone());
        }
        if name.starts_with("special:") || name == "special" {
            return None;
        }
        Some(if self.workspace.id > 0 {
            self.workspace.id.to_string()
        } else {
            format!("name:{name}")
        })
    }

    fn placement(&self, outputs: &[Output]) -> Option<Placement> {
        Some(Placement {
            application: self.application().to_owned(),
            workspace: self.workspace()?,
            bounds: self.floating.then_some(Bounds {
                at: self.at,
                size: self.size,
            }),
            monitor: outputs
                .iter()
                .find(|output| output.id == self.monitor)
                .map(|output| output.monitor.name.clone()),
        })
    }
}

pub struct Hyprland {
    directory: PathBuf,
    pub signature: String,
}

#[derive(Deserialize)]
struct LayerSummary {
    namespace: String,
}

#[derive(Deserialize)]
struct MonitorLayers {
    levels: HashMap<String, Vec<LayerSummary>>,
}

impl Hyprland {
    pub fn connect() -> Result<Self> {
        let signature = std::env::var("HYPRLAND_INSTANCE_SIGNATURE")?;
        let mut components = Path::new(&signature).components();
        if !matches!(components.next(), Some(Component::Normal(_))) || components.next().is_some() {
            return Err("Invalid Hyprland instance signature".into());
        }
        let runtime =
            PathBuf::from(std::env::var_os("XDG_RUNTIME_DIR").ok_or("XDG_RUNTIME_DIR is unset")?);
        Ok(Self {
            directory: runtime.join("hypr").join(&signature),
            signature,
        })
    }

    fn request(&self, command: &str) -> Result<Vec<u8>> {
        const MAX_REPLY: u64 = 4 * 1024 * 1024;
        let mut socket = UnixStream::connect(self.directory.join(".socket.sock"))?;
        let timeout = Some(Duration::from_millis(450));
        socket.set_read_timeout(timeout)?;
        socket.set_write_timeout(timeout)?;
        socket.write_all(command.as_bytes())?;
        let mut reply = Vec::new();
        socket.take(MAX_REPLY + 1).read_to_end(&mut reply)?;
        if reply.len() as u64 > MAX_REPLY {
            return Err("Hyprland reply exceeds the size limit".into());
        }
        Ok(reply)
    }

    fn query<T: DeserializeOwned>(&self, command: &str) -> Result<T> {
        serde_json::from_slice(&self.request(command)?)
            .map_err(|error| format!("Hyprland {command}: {error}").into())
    }

    pub fn clients(&self) -> Result<Vec<Client>> {
        self.query("j/clients")
    }

    pub fn outputs(&self) -> Result<Vec<Output>> {
        self.query("j/monitors")
    }

    pub fn wait_for_startup_cover(&self) -> Result<()> {
        let deadline = Instant::now() + Duration::from_secs(15);
        loop {
            let monitors: HashMap<String, MonitorLayers> = self.query("j/layers")?;
            // Omarchy uses the same namespace for its wallpaper on lower layers.
            let covered = monitors.values().any(|monitor| {
                monitor.levels.get("3").is_some_and(|overlay| {
                    overlay
                        .iter()
                        .any(|layer| layer.namespace == "omarchy-background")
                })
            });
            if !covered {
                return Ok(());
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return Err("Omarchy's startup cover did not disappear in time".into());
            }
            std::thread::sleep(remaining.min(Duration::from_millis(100)));
        }
    }

    pub fn capture(&self) -> Result<Layout> {
        let outputs = self.outputs()?;
        let windows = self
            .clients()?
            .iter()
            .filter_map(|client| client.placement(&outputs))
            .collect();
        let mut monitors = outputs
            .into_iter()
            .map(|output| output.monitor)
            .collect::<Vec<_>>();
        monitors.sort_by(|left, right| left.name.cmp(&right.name));
        Ok(Layout { windows, monitors })
    }

    pub fn apply(&self, lua: &str) -> Result<()> {
        if lua.is_empty() {
            return Ok(());
        }
        let reply = self.request(&format!("/eval {lua}"))?;
        let reply = String::from_utf8_lossy(&reply);
        if reply.trim() == "ok" {
            Ok(())
        } else {
            Err(format!("Hyprland placement failed: {}", reply.trim()).into())
        }
    }

    pub fn events(&self) -> Result<Events> {
        let socket = UnixStream::connect(self.directory.join(".socket2.sock"))?;
        socket.set_nonblocking(true)?;
        Ok(Events {
            socket,
            partial: Vec::new(),
        })
    }
}

pub struct Events {
    socket: UnixStream,
    partial: Vec<u8>,
}

impl Events {
    pub fn fd(&self) -> RawFd {
        self.socket.as_raw_fd()
    }

    pub fn drain(&mut self, mut relevant: impl FnMut(&[u8]) -> bool) -> io::Result<bool> {
        let mut changed = false;
        let mut bytes = [0; 4096];
        for _ in 0..16 {
            match self.socket.read(&mut bytes) {
                Ok(0) => {
                    return Err(io::Error::new(
                        io::ErrorKind::UnexpectedEof,
                        "Hyprland event socket closed",
                    ));
                }
                Ok(count) => {
                    self.partial.extend_from_slice(&bytes[..count]);
                    if let Some(last) = self.partial.iter().rposition(|byte| *byte == b'\n') {
                        for line in self.partial[..last].split(|byte| *byte == b'\n') {
                            changed |= relevant(line);
                        }
                        self.partial.drain(..=last);
                    }
                    if self.partial.len() > bytes.len() {
                        return Err(io::Error::new(
                            io::ErrorKind::InvalidData,
                            "Invalid Hyprland event frame",
                        ));
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => break,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            }
        }
        Ok(changed)
    }

    pub fn wait(&mut self, timeout: Duration, relevant: fn(&[u8]) -> bool) -> io::Result<bool> {
        let mut poll = libc::pollfd {
            fd: self.fd(),
            events: libc::POLLIN,
            revents: 0,
        };
        let timeout = timeout.as_millis().clamp(1, i32::MAX as u128) as i32;
        match unsafe { libc::poll(&mut poll, 1, timeout) } {
            result if result > 0 => self.drain(relevant),
            0 => Ok(false),
            _ => Err(io::Error::last_os_error()),
        }
    }
}

pub fn lua_string(value: &str) -> String {
    use std::fmt::Write;
    let mut output = String::from("\"");
    for byte in value.bytes() {
        match byte {
            b' '..=b'~' if byte != b'\\' && byte != b'"' => output.push(char::from(byte)),
            _ => write!(output, "\\{byte:03}").unwrap(),
        }
    }
    output.push('"');
    output
}

impl Bounds {
    pub fn on_monitor(self, old: Option<&Monitor>, output: &Monitor) -> Self {
        let [left, top, right, bottom] = output.reserved;
        let [width, height] = if output.transform.is_multiple_of(2) {
            [output.width, output.height]
        } else {
            [output.height, output.width]
        };
        let scale = output.scale.max(0.01);
        let width = (width as f64 / scale).round() as i32;
        let height = (height as f64 / scale).round() as i32;
        let working_width = (width - left - right).max(1);
        let working_height = (height - top - bottom).max(1);
        let [w, h] = [
            self.size[0].clamp(1, working_width),
            self.size[1].clamp(1, working_height),
        ];
        let origin = [output.x + left, output.y + top];
        let offset = old.map_or([0, 0], |monitor| {
            [self.at[0] - monitor.x, self.at[1] - monitor.y]
        });
        let x = (output.x + offset[0]).clamp(origin[0], origin[0] + working_width - w);
        let y = (output.y + offset[1]).clamp(origin[1], origin[1] + working_height - h);
        Self {
            at: [x, y],
            size: [w, h],
        }
    }
}
