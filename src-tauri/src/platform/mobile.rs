//! Inicialização exclusiva do ambiente mobile (Android / iOS).

use tauri::{AppHandle, Manager, Window, WindowEvent};
use tauri_plugin_notification::NotificationExt;

use crate::constants::{TRIGGER_BACKGROUND, TRIGGER_FOREGROUND};
use crate::state::AppState;
use crate::storage::db::Db;
use crate::storage::settings;
use crate::sync::SyncDirection;

pub fn setup(_app: &mut tauri::App) -> Result<(), Box<dyn std::error::Error>> {
    Ok(())
}

/// Mobile has no process watcher or quit sync, so the app syncs when it comes
/// back to the screen and uploads when it leaves it. These are window events:
/// `app.listen` never receives them.
pub fn on_window_event(window: &Window, event: &WindowEvent) {
    let (direction, trigger) = match event {
        WindowEvent::Resumed => (SyncDirection::Bidirectional, TRIGGER_FOREGROUND),
        WindowEvent::Suspended => (SyncDirection::LocalToDrive, TRIGGER_BACKGROUND),
        _ => return,
    };
    let Some(state) = window.try_state::<AppState>() else {
        return;
    };
    let engine = state.engine.clone();
    tauri::async_runtime::spawn(async move {
        if let Err(err) = engine.sync_all(direction, trigger).await {
            tracing::warn!(error = %err, trigger, "lifecycle sync failed");
        }
    });
}

/// Shows the system permission dialog (Android 13+) when it is still allowed to.
/// Runs off the main thread: the plugin call blocks until the user answers.
pub fn request_notification_permission(app: AppHandle) {
    tauri::async_runtime::spawn_blocking(move || {
        if let Err(err) = app.notification().request_permission() {
            tracing::warn!(error = %err, "notification permission request failed");
        }
    });
}

/// First request after a sign-in; later calls do nothing.
pub fn request_notification_permission_once(app: AppHandle, db: Db) {
    tauri::async_runtime::spawn(async move {
        match db
            .with(settings::claim_notification_permission_request)
            .await
        {
            Ok(true) => {}
            Ok(false) => return,
            Err(err) => {
                tracing::warn!(error = %err, "could not check the notification permission flag");
                return;
            }
        }
        let request =
            tauri::async_runtime::spawn_blocking(move || app.notification().request_permission())
                .await;
        if !matches!(request, Ok(Ok(_))) {
            tracing::warn!("notification permission request failed");
            if let Err(err) = db
                .with(settings::release_notification_permission_request)
                .await
            {
                tracing::warn!(error = %err, "could not release the notification permission flag");
            }
        }
    });
}
