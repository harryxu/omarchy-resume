use serde::{Deserialize, Serialize};

#[derive(Deserialize, Serialize)]
pub struct DesktopLauncher {
    pub id: String,
    pub startup_class: Option<String>,
    pub new_window: Option<String>,
}
