use crate::{Result, hypr::Layout};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use std::collections::BTreeMap;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum Mode {
    #[default]
    Continuous,
    ShutdownOnly,
}

#[derive(Default, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub mode: Mode,
    pub launchers: BTreeMap<String, String>,
}

impl Config {
    pub fn load() -> Result<Self> {
        let path = xdg_directory("XDG_CONFIG_HOME", ".config")?.join("config.json");
        read_optional(&path).map(|config| config.unwrap_or_default())
    }
}

pub fn xdg_directory(variable: &str, fallback: &str) -> Result<PathBuf> {
    let base = std::env::var_os(variable)
        .map(PathBuf::from)
        .filter(|path| path.is_absolute());
    let base = match base {
        Some(path) => path,
        None => PathBuf::from(std::env::var_os("HOME").ok_or("HOME is unset")?).join(fallback),
    };
    Ok(base.join("omarchy-resume"))
}

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq, Eq)]
pub struct Session {
    pub boot: String,
    pub compositor: String,
}

impl Session {
    pub fn current(compositor: &str) -> Result<Self> {
        Ok(Self {
            boot: fs::read_to_string("/proc/sys/kernel/random/boot_id")?
                .trim()
                .to_owned(),
            compositor: compositor.to_owned(),
        })
    }
}

#[derive(Deserialize, Serialize)]
struct Active {
    session: Session,
    mode: Mode,
    #[serde(default)]
    final_until: u64,
}

#[derive(Deserialize, Serialize)]
struct Snapshot {
    version: u32,
    session: Session,
    layout: Layout,
}

pub struct Store(PathBuf);

impl Store {
    pub fn open() -> Result<Self> {
        Self::at(xdg_directory("XDG_STATE_HOME", ".local/state")?)
    }

    fn at(path: PathBuf) -> Result<Self> {
        fs::DirBuilder::new()
            .mode(0o700)
            .recursive(true)
            .create(&path)?;
        Ok(Self(path))
    }

    fn lock(&self) -> Result<File> {
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(self.0.join("session.lock"))?;
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX) } < 0 {
            return Err(io::Error::last_os_error().into());
        }
        Ok(file)
    }

    fn active(&self) -> Result<Option<Active>> {
        read_optional(&self.0.join("active.json"))
    }

    fn snapshot(&self) -> Option<Snapshot> {
        crate::report(read_optional(&self.0.join("session.json"))).flatten()
    }

    pub fn begin(&self, session: &Session, mode: Mode) -> Result<(Mode, Option<Layout>)> {
        let _lock = self.lock()?;
        let previous = crate::report(self.active()).flatten();
        if let Some(active) = &previous
            && active.session == *session
        {
            return Ok((active.mode, None));
        }
        let layout = self.snapshot().and_then(|snapshot| {
            let belongs_to_preceding_session = previous.is_some_and(|active| {
                active.session == snapshot.session && active.session.boot != session.boot
            });
            (snapshot.version == 1 && belongs_to_preceding_session).then_some(snapshot.layout)
        });
        // Advancing the active session consumes the old snapshot, even if restoration fails.
        self.write_active(&Active {
            session: session.clone(),
            mode,
            final_until: 0,
        })?;
        Ok((mode, layout))
    }

    pub fn recorder_state(&self, session: &Session) -> Result<(Mode, Option<Layout>)> {
        let _lock = self.lock()?;
        let active = self.require_active(session)?;
        let layout = self.snapshot().and_then(|snapshot| {
            (snapshot.session == *session && snapshot.version == 1).then_some(snapshot.layout)
        });
        Ok((active.mode, layout))
    }

    pub fn can_record(&self, session: &Session) -> Result<bool> {
        let _lock = self.lock()?;
        Ok(self.require_active(session)?.final_until <= monotonic_seconds()?)
    }

    fn require_active(&self, session: &Session) -> Result<Active> {
        self.active()?
            .filter(|active| active.session == *session)
            .ok_or_else(|| "This Omarchy session has not started session restore".into())
    }

    pub fn final_capture(
        &self,
        session: &Session,
        capture: impl FnOnce() -> Result<Layout>,
    ) -> Result<()> {
        let _lock = self.lock()?;
        let mut active = self.require_active(session)?;
        let now = monotonic_seconds()?;
        if active.final_until > now {
            return Ok(());
        }
        // Omarchy closes its windows before asking logind to shut down. Preserve the
        // pre-close snapshot through that second path and the recorder's pending work.
        active.final_until = now + 60;
        self.write_active(&active)?;
        self.write_if_changed(session, capture()?)?;
        Ok(())
    }

    pub fn resume_recording(&self, session: &Session) -> Result<()> {
        let _lock = self.lock()?;
        let mut active = self.require_active(session)?;
        if active.final_until != 0 {
            active.final_until = 0;
            self.write_active(&active)?;
        }
        Ok(())
    }

    pub fn persist(&self, session: &Session, layout: Layout) -> Result<Option<Layout>> {
        let _lock = self.lock()?;
        let active = self.require_active(session)?;
        if active.final_until > monotonic_seconds()? {
            return Ok(None);
        }
        self.write_if_changed(session, layout).map(Some)
    }

    fn write_active(&self, active: &Active) -> Result<()> {
        write_json(&self.0, "active.json", active)
    }

    fn write_if_changed(&self, session: &Session, layout: Layout) -> Result<Layout> {
        let unchanged = self.snapshot().is_some_and(|snapshot| {
            snapshot.version == 1 && snapshot.session == *session && snapshot.layout == layout
        });
        if unchanged {
            return Ok(layout);
        }
        let snapshot = Snapshot {
            version: 1,
            session: session.clone(),
            layout,
        };
        write_json(&self.0, "session.json", &snapshot)?;
        Ok(snapshot.layout)
    }
}

fn monotonic_seconds() -> io::Result<u64> {
    let mut now = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    if unsafe { libc::clock_gettime(libc::CLOCK_BOOTTIME, &mut now) } < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(now.tv_sec as u64)
}

pub fn read_optional<T: DeserializeOwned>(path: &Path) -> Result<Option<T>> {
    match fs::read(path) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .map(Some)
            .map_err(|error| format!("{}: {error}", path.display()).into()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.into()),
    }
}

fn write_json(directory: &Path, filename: &str, data: &impl Serialize) -> Result<()> {
    write_atomic(&directory.join(filename), 0o600, |file| {
        serde_json::to_writer(&mut *file, data)?;
        file.write_all(b"\n")?;
        Ok(())
    })
}

pub fn write_atomic(
    path: &Path,
    mode: u32,
    write: impl FnOnce(&mut File) -> Result<()>,
) -> Result<()> {
    static SEQUENCE: AtomicU64 = AtomicU64::new(0);
    let directory = path.parent().ok_or("Missing output directory")?;
    let (temporary, mut file) = loop {
        let sequence = SEQUENCE.fetch_add(1, Ordering::Relaxed);
        let temporary = directory.join(format!(
            ".omarchy-resume.{}.{sequence}.tmp",
            std::process::id()
        ));
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&temporary)
        {
            Ok(file) => break (temporary, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error.into()),
        }
    };
    let result = (|| {
        write(&mut file)?;
        file.sync_all()?;
        fs::rename(&temporary, path)?;
        File::open(directory)?.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hypr::Placement;

    struct Fixture(Store);

    impl Fixture {
        fn new(name: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("omarchy-resume-{name}-{}", std::process::id()));
            fs::create_dir(&path).unwrap();
            Self(Store::at(path).unwrap())
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            fs::remove_dir_all(&self.0.0).unwrap();
        }
    }

    fn session(boot: &str, compositor: &str) -> Session {
        Session {
            boot: boot.into(),
            compositor: compositor.into(),
        }
    }

    fn layout() -> Layout {
        Layout {
            windows: vec![Placement {
                application: "firefox".into(),
                workspace: "2".into(),
                bounds: None,
                monitor: None,
            }],
            monitors: vec![],
        }
    }

    #[test]
    fn restore_consumes_the_preceding_sessions_snapshot_once() {
        let fixture = Fixture::new("preceding");
        let store = &fixture.0;
        let first = session("boot-one", "one");
        let second = session("boot-two", "two");
        let third = session("boot-three", "three");
        assert!(store.begin(&first, Mode::Continuous).unwrap().1.is_none());
        store.persist(&first, layout()).unwrap();
        assert_eq!(
            store.begin(&second, Mode::ShutdownOnly).unwrap().1,
            Some(layout())
        );
        assert_eq!(
            store.begin(&second, Mode::Continuous).unwrap(),
            (Mode::ShutdownOnly, None)
        );
        assert!(store.begin(&third, Mode::Continuous).unwrap().1.is_none());
    }

    #[test]
    fn final_capture_survives_the_close_all_sequence() {
        let fixture = Fixture::new("final");
        let store = &fixture.0;
        let previous = session("boot-one", "one");
        store.begin(&previous, Mode::Continuous).unwrap();
        store.final_capture(&previous, || Ok(layout())).unwrap();
        assert!(
            store
                .persist(&previous, Layout::default())
                .unwrap()
                .is_none()
        );
        store
            .final_capture(&previous, || {
                panic!("The final snapshot was already captured")
            })
            .unwrap();
        assert_eq!(
            store
                .begin(&session("boot-two", "two"), Mode::Continuous)
                .unwrap()
                .1,
            Some(layout())
        );
    }

    #[test]
    fn logging_in_again_on_the_same_boot_does_not_restore() {
        let fixture = Fixture::new("same-boot");
        let store = &fixture.0;
        let first = session("boot-one", "one");
        store.begin(&first, Mode::Continuous).unwrap();
        store.persist(&first, layout()).unwrap();
        assert!(
            store
                .begin(&session("boot-one", "two"), Mode::Continuous)
                .unwrap()
                .1
                .is_none()
        );
    }
}
