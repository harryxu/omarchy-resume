use std::cell::Cell;
use std::ffi::{c_char, c_int, c_void};
use std::io;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::ptr::null_mut;
use std::time::Duration;

type Pointer = *mut c_void;
type IoHandler = extern "C" fn(Pointer, c_int, u32, Pointer) -> c_int;
type BusHandler = extern "C" fn(Pointer, Pointer, Pointer) -> c_int;

#[link(name = "systemd")]
unsafe extern "C" {
    fn sd_event_new(event: *mut Pointer) -> c_int;
    fn sd_event_run(event: Pointer, timeout: u64) -> c_int;
    fn sd_event_unref(event: Pointer) -> Pointer;
    fn sd_event_add_io(
        event: Pointer,
        source: *mut Pointer,
        fd: c_int,
        events: u32,
        handler: IoHandler,
        data: Pointer,
    ) -> c_int;
    fn sd_bus_open_system(bus: *mut Pointer) -> c_int;
    fn sd_bus_attach_event(bus: Pointer, event: Pointer, priority: i64) -> c_int;
    fn sd_bus_detach_event(bus: Pointer) -> c_int;
    fn sd_bus_unref(bus: Pointer) -> Pointer;
    fn sd_bus_add_match(
        bus: Pointer,
        slot: *mut Pointer,
        rule: *const c_char,
        handler: BusHandler,
        data: Pointer,
    ) -> c_int;
    fn sd_bus_slot_unref(slot: Pointer) -> Pointer;
    fn sd_bus_call_method(
        bus: Pointer,
        destination: *const c_char,
        path: *const c_char,
        interface: *const c_char,
        member: *const c_char,
        error: Pointer,
        reply: *mut Pointer,
        types: *const c_char,
        ...
    ) -> c_int;
    fn sd_bus_message_read(message: Pointer, types: *const c_char, ...) -> c_int;
    fn sd_bus_message_unref(message: Pointer) -> Pointer;
    fn sd_bus_set_method_call_timeout(bus: Pointer, timeout: u64) -> c_int;
}

#[derive(Default)]
pub struct Notifications {
    pub windows: Cell<bool>,
    pub shutdown: Cell<Option<bool>>,
}

impl Notifications {
    fn data(&self) -> Pointer {
        std::ptr::from_ref(self).cast_mut().cast()
    }
}

extern "C" fn window_event(_: Pointer, _: c_int, _: u32, data: Pointer) -> c_int {
    let notifications = unsafe { &*data.cast::<Notifications>() };
    notifications.windows.set(true);
    0
}

extern "C" fn shutdown_event(message: Pointer, data: Pointer, _: Pointer) -> c_int {
    let mut active: c_int = 0;
    if unsafe { sd_bus_message_read(message, c"b".as_ptr(), &mut active as *mut c_int) } > 0 {
        let notifications = unsafe { &*data.cast::<Notifications>() };
        notifications.shutdown.set(Some(active != 0));
    }
    0
}

fn check(status: c_int) -> io::Result<()> {
    if status < 0 {
        Err(io::Error::from_raw_os_error(-status))
    } else {
        Ok(())
    }
}

pub struct EventLoop<'a> {
    raw: Pointer,
    notifications: &'a Notifications,
}

impl<'a> EventLoop<'a> {
    pub fn new(windows: Option<RawFd>, notifications: &'a Notifications) -> io::Result<Self> {
        let mut raw = null_mut();
        unsafe { check(sd_event_new(&mut raw))? };
        let event_loop = Self { raw, notifications };
        // A floating event source is owned by the event loop. The callback only
        // marks work as pending and never borrows the recorder's mutable state.
        if let Some(windows) = windows {
            unsafe {
                check(sd_event_add_io(
                    raw,
                    null_mut(),
                    windows,
                    libc::EPOLLIN as u32,
                    window_event,
                    notifications.data(),
                ))?;
            }
        }
        Ok(event_loop)
    }

    pub fn wait(&self, timeout: Option<Duration>) -> io::Result<()> {
        let timeout = timeout.map_or(u64::MAX, |timeout| {
            timeout.as_micros().min(u64::MAX as u128) as u64
        });
        let status = unsafe { sd_event_run(self.raw, timeout) };
        if status == -libc::EINTR {
            return Ok(());
        }
        check(status)
    }
}

impl Drop for EventLoop<'_> {
    fn drop(&mut self) {
        unsafe { sd_event_unref(self.raw) };
    }
}

pub struct Logind<'a> {
    bus: Pointer,
    slot: Pointer,
    _event_loop: &'a EventLoop<'a>,
    inhibitor: Option<OwnedFd>,
}

impl<'a> Logind<'a> {
    pub fn attach(event_loop: &'a EventLoop<'a>) -> io::Result<Self> {
        let mut bus = null_mut();
        unsafe { check(sd_bus_open_system(&mut bus))? };
        let mut logind = Self {
            bus,
            slot: null_mut(),
            _event_loop: event_loop,
            inhibitor: None,
        };
        let rule = c"type='signal',sender='org.freedesktop.login1',path='/org/freedesktop/login1',interface='org.freedesktop.login1.Manager',member='PrepareForShutdown'";
        unsafe {
            check(sd_bus_set_method_call_timeout(bus, 750_000))?;
            check(sd_bus_attach_event(bus, event_loop.raw, -10))?;
            check(sd_bus_add_match(
                bus,
                &mut logind.slot,
                rule.as_ptr(),
                shutdown_event,
                event_loop.notifications.data(),
            ))?;
        }
        Ok(logind)
    }

    pub fn inhibit(&mut self) -> io::Result<()> {
        let mut reply = Message(null_mut());
        unsafe {
            check(sd_bus_call_method(
                self.bus,
                c"org.freedesktop.login1".as_ptr(),
                c"/org/freedesktop/login1".as_ptr(),
                c"org.freedesktop.login1.Manager".as_ptr(),
                c"Inhibit".as_ptr(),
                null_mut(),
                &mut reply.0,
                c"ssss".as_ptr(),
                c"shutdown".as_ptr(),
                c"Omarchy Session Restore".as_ptr(),
                c"Save the window layout".as_ptr(),
                c"delay".as_ptr(),
            ))?;
            let mut fd: c_int = -1;
            check(sd_bus_message_read(
                reply.0,
                c"h".as_ptr(),
                &mut fd as *mut c_int,
            ))?;
            // The message owns the received descriptor. Retain a separate copy.
            let fd = libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0);
            if fd < 0 {
                return Err(io::Error::last_os_error());
            }
            self.inhibitor = Some(OwnedFd::from_raw_fd(fd));
        }
        Ok(())
    }

    pub fn release(&mut self) {
        self.inhibitor = None;
    }
}

impl Drop for Logind<'_> {
    fn drop(&mut self) {
        unsafe {
            sd_bus_slot_unref(self.slot);
            sd_bus_detach_event(self.bus);
            sd_bus_unref(self.bus);
        }
    }
}

struct Message(Pointer);

impl Drop for Message {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { sd_bus_message_unref(self.0) };
        }
    }
}
