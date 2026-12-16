use std::path::Path;

#[allow(dead_code)]
#[path = "src/auth/google_scheme.rs"]
mod google_scheme;

/// Caminho do `.env` relativo a `src-tauri/` (cwd dos build scripts).
const DOTENV_PATH: &str = "../.env";

/// Prefixo das variáveis que podem ser embutidas no binário.
const ENV_PREFIX: &str = "SLOT2SYNC_";

/// Variáveis lidas por `option_env!` no código (`auth/oauth.rs`). Precisam ser
/// declaradas como dependências de build **sempre** — inclusive no CI, onde não
/// existe `.env` e o early-return de `load_dotenv` não emitiria nada. Sem isso,
/// o cache do cargo (`rust-cache`) pode servir um binário com credenciais antigas
/// quando uma delas é rotacionada, pois nada invalida a recompilação do crate.
const EMBEDDED_KEYS: &[&str] = &[
    "SLOT2SYNC_GOOGLE_CLIENT_ID",
    "SLOT2SYNC_GOOGLE_CLIENT_SECRET",
    "SLOT2SYNC_GOOGLE_MOBILE_CLIENT_ID",
    "SLOT2SYNC_DROPBOX_CLIENT_ID",
    "SLOT2SYNC_DROPBOX_MOBILE_REDIRECT",
    "SLOT2SYNC_ONEDRIVE_CLIENT_ID",
    "SLOT2SYNC_ONEDRIVE_MOBILE_REDIRECT",
];

const GOOGLE_MOBILE_CLIENT_ID: &str = "SLOT2SYNC_GOOGLE_MOBILE_CLIENT_ID";
/// Set by the Tauri CLI from the merged config, `--config` included.
const DEEP_LINK_CONFIG_ENV: &str = "TAURI_DEEP_LINK_PLUGIN_CONFIG";

fn main() {
    for key in EMBEDDED_KEYS {
        println!("cargo:rerun-if-env-changed={key}");
    }
    let dotenv = load_dotenv();
    check_google_deep_link(&dotenv);
    align_for_16kb_pages();
    tauri_build::build()
}

/// Android devices with 16 KB memory pages need the library segments aligned to
/// that size, and NDK r26 still defaults to 4 KB.
fn align_for_16kb_pages() {
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("android") {
        println!("cargo:rustc-link-arg=-Wl,-z,max-page-size=16384");
    }
}

/// A Google mobile client whose scheme is missing from the deep-link config
/// builds fine but the login never returns to the app, so fail the build.
/// Plain `cargo` builds (no Tauri CLI) have no plugin config to check.
fn check_google_deep_link(dotenv: &[(String, String)]) {
    println!("cargo:rerun-if-env-changed={DEEP_LINK_CONFIG_ENV}");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("android") {
        return;
    }
    let client_id = std::env::var(GOOGLE_MOBILE_CLIENT_ID).ok().or_else(|| {
        dotenv
            .iter()
            .find(|(k, _)| k == GOOGLE_MOBILE_CLIENT_ID)
            .map(|(_, v)| v.clone())
    });
    let Some(client_id) = client_id.filter(|id| !id.trim().is_empty()) else {
        return;
    };
    let Ok(plugin_config) = std::env::var(DEEP_LINK_CONFIG_ENV) else {
        return;
    };
    let scheme = google_scheme::google_mobile_scheme(&client_id);
    match google_scheme::deep_link_registers_scheme(&plugin_config, &scheme) {
        Ok(true) => {}
        Ok(false) => panic!(
            "{GOOGLE_MOBILE_CLIENT_ID} is set, but the deep-link config does not register \
             the scheme `{scheme}`, so the Google login could not return to the app. \
             Pass it with --config (see .env.example)."
        ),
        Err(err) => panic!("{DEEP_LINK_CONFIG_ENV} is not valid JSON: {err}"),
    }
}

/// Lê o `.env` da raiz do repositório e reexporta as variáveis `SLOT2SYNC_*`
/// via `cargo:rustc-env`, tornando-as visíveis ao `option_env!` do código.
/// Variáveis já definidas no ambiente do shell têm precedência sobre o arquivo.
/// Returns the values it exported.
fn load_dotenv() -> Vec<(String, String)> {
    println!("cargo:rerun-if-changed={DOTENV_PATH}");
    let mut exported = Vec::new();

    let Ok(content) = std::fs::read_to_string(Path::new(DOTENV_PATH)) else {
        return exported;
    };

    for line in content.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        if !key.starts_with(ENV_PREFIX) {
            continue;
        }
        println!("cargo:rerun-if-env-changed={key}");
        if std::env::var(key).is_ok() {
            continue;
        }
        let value = value.trim().trim_matches('"').trim_matches('\'');
        if value.is_empty() {
            continue;
        }
        println!("cargo:rustc-env={key}={value}");
        exported.push((key.to_string(), value.to_string()));
    }
    exported
}
