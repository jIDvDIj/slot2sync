//! Android Keystore cipher for `SqliteSecretStore`, backed by `SecretCipherPlugin.kt`.

use std::sync::Arc;

use serde::Deserialize;
use tauri::plugin::mobile::PluginInvokeError;
use tauri::plugin::{Builder, PluginHandle, TauriPlugin};
use tauri::{Manager, Runtime};

use crate::error::{AppError, AppResult};
use crate::secrets::{DecryptError, SecretCipher};

struct CipherState(Arc<dyn SecretCipher>);

#[derive(Deserialize)]
struct CipherResponse {
    value: String,
}

struct KeystoreCipher<R: Runtime> {
    handle: PluginHandle<R>,
}

impl<R: Runtime> KeystoreCipher<R> {
    /// Blocks until the plugin answers. The plugin runs on the UI thread, so
    /// callers must be off it: every `SecretStore` call goes through
    /// `spawn_blocking`.
    fn call(&self, command: &str, value: &str) -> Result<String, PluginInvokeError> {
        self.handle
            .run_mobile_plugin::<CipherResponse>(command, serde_json::json!({ "value": value }))
            .map(|r| r.value)
    }
}

impl<R: Runtime> SecretCipher for KeystoreCipher<R> {
    fn encrypt(&self, plain: &str) -> AppResult<String> {
        self.call("encrypt", plain)
            .map_err(|e| AppError::Other(format!("secret cipher failed (encrypt): {e}")))
    }

    fn decrypt(&self, sealed: &str) -> Result<String, DecryptError> {
        self.call("decrypt", sealed).map_err(|e| {
            let code = match &e {
                PluginInvokeError::InvokeRejected(rejection) => rejection.code.as_deref(),
                _ => None,
            };
            DecryptError::from_rejection(code, format!("secret cipher failed (decrypt): {e}"))
        })
    }
}

pub fn init<R: Runtime>() -> TauriPlugin<R> {
    Builder::new("slot2sync-secrets")
        .setup(|app, _api| {
            #[cfg(target_os = "android")]
            let handle = _api.register_android_plugin("com.slot2sync.app", "SecretCipherPlugin")?;
            #[cfg(target_os = "ios")]
            let handle: PluginHandle<R> = todo!("secret cipher plugin on iOS (macOS/Xcode)");

            let cipher: Arc<dyn SecretCipher> = Arc::new(KeystoreCipher { handle });
            app.manage(CipherState(cipher));
            Ok(())
        })
        .build()
}

pub fn cipher<R: Runtime>(app: &tauri::AppHandle<R>) -> AppResult<Arc<dyn SecretCipher>> {
    app.try_state::<CipherState>()
        .map(|state| state.0.clone())
        .ok_or_else(|| AppError::Other("secret cipher plugin not initialized".into()))
}
