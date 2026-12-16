//! Tells the frontend which platform it runs on before its first render.

use tauri::plugin::{Builder, TauriPlugin};
use tauri::Runtime;

use crate::constants::PLATFORM_MOBILE_GLOBAL;

fn init_script(mobile: bool) -> String {
    format!("window.{PLATFORM_MOBILE_GLOBAL} = {mobile};")
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("slot2sync-platform")
        .js_init_script(init_script(cfg!(mobile)))
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn init_script_declares_the_platform_as_a_window_global() {
        assert_eq!(init_script(true), "window.__SLOT2SYNC_MOBILE__ = true;");
        assert_eq!(init_script(false), "window.__SLOT2SYNC_MOBILE__ = false;");
    }
}
