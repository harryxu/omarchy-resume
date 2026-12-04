use crate::hypr::{Hyprland, Layout};
use crate::state::{Mode, Session, Store};
use crate::systemd::{EventLoop, Logind, Notifications};
use crate::{Result, report};
use std::time::{Duration, Instant};

const CAPTURE_DELAY: Duration = Duration::from_secs(10);
const WRITE_DELAY: Duration = Duration::from_secs(30);

enum Work {
    Capture,
    Write(Layout),
}

struct Scheduled {
    at: Instant,
    work: Work,
}

impl Scheduled {
    fn capture() -> Self {
        Self {
            at: Instant::now() + CAPTURE_DELAY,
            work: Work::Capture,
        }
    }

    fn write(layout: Layout) -> Self {
        Self {
            at: Instant::now() + WRITE_DELAY,
            work: Work::Write(layout),
        }
    }
}

fn layout_changed(line: &[u8]) -> bool {
    matches!(
        line.split(|byte| *byte == b'>').next(),
        Some(
            b"openwindow"
                | b"closewindow"
                | b"movewindowv2"
                | b"changefloatingmode"
                | b"monitoraddedv2"
                | b"monitorremovedv2"
                | b"moveworkspacev2"
                | b"renameworkspace"
                | b"fullscreen"
                | b"configreloaded"
        )
    )
}

pub fn run(hyprland: &Hyprland, store: &Store, session: &Session) -> Result<()> {
    let (mode, mut last_written) = store.recorder_state(session)?;
    let mut events = (mode == Mode::Continuous)
        .then(|| hyprland.events())
        .transpose()?;
    let notifications = Notifications::default();
    let event_loop = EventLoop::new(events.as_ref().map(crate::hypr::Events::fd), &notifications)?;
    let mut logind = Logind::attach(&event_loop)?;
    report(logind.inhibit());
    let mut scheduled = events.as_ref().map(|_| Scheduled::capture());
    let mut shutting_down = false;
    loop {
        event_loop.wait(
            scheduled
                .as_ref()
                .map(|task| task.at.saturating_duration_since(Instant::now())),
        )?;
        if let Some(active) = notifications.shutdown.take()
            && active != shutting_down
        {
            shutting_down = active;
            if active {
                scheduled = None;
                report(crate::capture_before_shutdown());
                logind.release();
            } else {
                report(logind.inhibit());
                if events.is_some() {
                    if let Some((_, layout)) = report(store.recorder_state(session)) {
                        last_written = layout;
                    }
                    scheduled = Some(Scheduled::capture());
                }
            }
        }
        let due = scheduled
            .as_ref()
            .is_some_and(|task| task.at <= Instant::now());
        // Drain before running a due task so a competing window event can postpone it.
        if let Some(events) = &mut events
            && (notifications.windows.replace(false) || due)
            && events.drain(layout_changed)?
            && !shutting_down
        {
            scheduled = Some(Scheduled::capture());
        }
        if scheduled
            .as_ref()
            .is_some_and(|task| task.at <= Instant::now())
        {
            match scheduled.take().unwrap().work {
                Work::Capture => {
                    if let Some(layout) = report(hyprland.capture())
                        && last_written.as_ref() != Some(&layout)
                    {
                        scheduled = Some(Scheduled::write(layout));
                    }
                }
                Work::Write(layout) => {
                    if let Some(layout) = report(store.persist(session, layout)) {
                        last_written = Some(layout);
                    }
                }
            }
        }
    }
}
