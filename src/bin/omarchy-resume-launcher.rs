#[path = "../desktop.rs"]
mod desktop;

use desktop::DesktopLauncher;
use std::ffi::{CStr, CString, c_char, c_int, c_uint, c_void};
use std::ptr::null_mut;

type Pointer = *mut c_void;

#[repr(C)]
struct List {
    data: Pointer,
    next: *mut List,
    previous: *mut List,
}

#[repr(C)]
struct GError {
    domain: c_uint,
    code: c_int,
    message: *const c_char,
}

#[link(name = "gio-2.0")]
unsafe extern "C" {
    fn g_app_info_get_all() -> *mut List;
    fn g_app_info_get_id(info: Pointer) -> *const c_char;
    fn g_app_info_launch(
        info: Pointer,
        files: *mut List,
        context: Pointer,
        error: *mut *mut GError,
    ) -> c_int;
    fn g_desktop_app_info_new(id: *const c_char) -> Pointer;
    fn g_desktop_app_info_get_is_hidden(info: Pointer) -> c_int;
    fn g_desktop_app_info_get_startup_wm_class(info: Pointer) -> *const c_char;
    fn g_desktop_app_info_list_actions(info: Pointer) -> *const *const c_char;
    fn g_desktop_app_info_launch_action(info: Pointer, action: *const c_char, context: Pointer);
    fn g_bus_get_sync(bus_type: c_int, cancellable: Pointer, error: *mut *mut GError) -> Pointer;
    fn g_dbus_connection_flush_sync(
        connection: Pointer,
        cancellable: Pointer,
        error: *mut *mut GError,
    ) -> c_int;
}

#[link(name = "gobject-2.0")]
unsafe extern "C" {
    fn g_object_unref(object: Pointer);
}

#[link(name = "glib-2.0")]
unsafe extern "C" {
    fn g_list_free(list: *mut List);
    fn g_error_free(error: *mut GError);
}

struct Object(Pointer);

impl Drop for Object {
    fn drop(&mut self) {
        unsafe { g_object_unref(self.0) };
    }
}

fn string(value: *const c_char) -> Option<String> {
    if value.is_null() {
        return None;
    }
    unsafe { CStr::from_ptr(value) }
        .to_str()
        .ok()
        .map(str::to_owned)
}

fn load(id: &str) -> Option<Object> {
    let id = CString::new(id).ok()?;
    let info = unsafe { g_desktop_app_info_new(id.as_ptr()) };
    if info.is_null() {
        return None;
    }
    let info = Object(info);
    (unsafe { g_desktop_app_info_get_is_hidden(info.0) } == 0).then_some(info)
}

fn new_window_action(info: &Object) -> Option<String> {
    let mut actions = unsafe { g_desktop_app_info_list_actions(info.0) };
    if actions.is_null() {
        return None;
    }
    while let Some(action) = string(unsafe { *actions }) {
        let normalized = action.replace(['-', '_'], "");
        if normalized.eq_ignore_ascii_case("newwindow") {
            return Some(action);
        }
        actions = unsafe { actions.add(1) };
    }
    None
}

fn catalog() -> Vec<DesktopLauncher> {
    let list = unsafe { g_app_info_get_all() };
    let mut entry = list;
    let mut launchers = Vec::new();
    while let Some(node) = unsafe { entry.as_ref() } {
        if let Some(id) = string(unsafe { g_app_info_get_id(node.data) })
            && let Some(info) = load(&id)
        {
            launchers.push(DesktopLauncher {
                id,
                startup_class: string(unsafe { g_desktop_app_info_get_startup_wm_class(info.0) }),
                new_window: new_window_action(&info),
            });
        }
        unsafe { g_object_unref(node.data) };
        entry = node.next;
    }
    unsafe { g_list_free(list) };
    launchers.sort_by(|left, right| left.id.cmp(&right.id));
    launchers.dedup_by(|left, right| left.id == right.id);
    launchers
}

fn error_message(error: *mut GError, fallback: &str) -> String {
    if error.is_null() {
        return fallback.to_owned();
    }
    let message = string(unsafe { (*error).message }).unwrap_or_else(|| fallback.to_owned());
    unsafe { g_error_free(error) };
    message
}

fn launch(id: &str, action: Option<&str>) -> Result<(), Box<dyn std::error::Error>> {
    let info = load(id).ok_or_else(|| format!("Desktop launcher {id} is unavailable"))?;
    if let Some(action) = action {
        if new_window_action(&info).as_deref() != Some(action) {
            return Err(format!("Desktop launcher {id} has no matching new-window action").into());
        }
        let action = CString::new(action)?;
        unsafe { g_desktop_app_info_launch_action(info.0, action.as_ptr(), null_mut()) };
    } else {
        let mut error = null_mut();
        if unsafe { g_app_info_launch(info.0, null_mut(), null_mut(), &mut error) } == 0 {
            return Err(error_message(error, "Could not launch application").into());
        }
    }
    // GIO can activate an application over D-Bus. Flush messages queued by that
    // activation before this one-shot helper exits.
    let connection = unsafe { g_bus_get_sync(2, null_mut(), null_mut()) };
    if !connection.is_null() {
        let connection = Object(connection);
        let mut error = null_mut();
        if unsafe { g_dbus_connection_flush_sync(connection.0, null_mut(), &mut error) } == 0 {
            return Err(error_message(error, "Could not flush launch request").into());
        }
    }
    Ok(())
}

fn run() -> Result<(), Box<dyn std::error::Error>> {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    match arguments.as_slice() {
        [command] if command == "catalog" => {
            serde_json::to_writer(std::io::stdout().lock(), &catalog())?
        }
        [command, id] if command == "launch" => launch(id, None)?,
        [command, id, action] if command == "launch" => launch(id, Some(action))?,
        _ => return Err("Invalid launcher command".into()),
    }
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("omarchy-resume-launcher: {error}");
            std::process::ExitCode::FAILURE
        }
    }
}
