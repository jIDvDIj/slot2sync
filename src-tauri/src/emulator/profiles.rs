//! Catálogo de emuladores conhecidos, dirigido por dados.
//!
//! Os perfis vivem em `profiles.toml` (embutido no binário via `include_str!`) e
//! são interpretados aqui — substituem os antigos módulos por emulador. Adicionar
//! um emulador conhecido passa a ser editar dados, não escrever código.
//!
//! O catálogo é parseado uma única vez (no primeiro uso) e a validade do TOML
//! embutido é coberta pelo teste `profiles_toml_parseia_*`.

use std::collections::HashSet;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use serde::Deserialize;

use super::{DiscoveredEmulator, DiscoverySource, EmulatorProfile};

/// Especificação declarativa de um emulador — espelha cada `[[emulator]]` do
/// `profiles.toml`.
#[derive(Debug, Clone, Deserialize)]
struct ProfileSpec {
    /// Nome canônico (vira o nome da pasta no Drive).
    name: String,
    /// Nomes de processo do SO, consumidos pelo watcher (só-desktop).
    #[cfg_attr(not(desktop), allow(dead_code))]
    process_names: Vec<String>,
    /// Candidatos a "base" relativos à raiz; o primeiro existente é usado.
    /// Vazio = a própria raiz é a base.
    #[serde(default)]
    base_candidates: Vec<String>,
    /// Pastas (sob a base) das quais TODAS precisam existir para confirmar.
    #[serde(default)]
    required: Vec<String>,
    /// Pastas (sob a base) das quais ao menos UMA precisa existir.
    #[serde(default)]
    markers: Vec<String>,
    /// Pastas de saves, relativas à base.
    saves: Vec<String>,
    /// Pastas de savestates, relativas à base.
    states: Vec<String>,
    /// Pastas de configuração, relativas à base.
    config: Vec<String>,
    /// Padrões glob de arquivos a ignorar no sync (defaults do emulador).
    #[serde(default)]
    exclude: Vec<String>,
    /// Locais padrão de dados por SO (Sinal A da descoberta).
    #[serde(default)]
    data_dirs: DataDirs,
    /// Files that, beside the program, keep its data there too.
    #[serde(default)]
    portable_markers: Vec<String>,
    /// Files that cancel `portable_markers`.
    #[serde(default)]
    portable_unless: Vec<String>,
    /// The program keeps its data in its own folder.
    #[serde(default)]
    data_in_install_dir: bool,
    /// Folder names under a Steam library's `steamapps/common`.
    #[serde(default)]
    steam_dirs: Vec<String>,
    /// Pistas no registro do Windows (Sinal B da descoberta).
    #[serde(default)]
    #[cfg_attr(not(windows), allow(dead_code))]
    registry: RegistryHints,
}

/// Locais padrão de dados, por SO — só o do SO atual é lido em cada build, daí
/// o `allow(dead_code)` (os outros campos ficam ociosos por plataforma).
#[derive(Debug, Clone, Default, Deserialize)]
#[allow(dead_code)]
struct DataDirs {
    #[serde(default)]
    windows: Vec<String>,
    #[serde(default)]
    macos: Vec<String>,
    #[serde(default)]
    linux: Vec<String>,
}

/// Pistas de registro (lidas apenas no Windows).
#[derive(Debug, Clone, Default, Deserialize)]
#[cfg_attr(not(windows), allow(dead_code))]
struct RegistryHints {
    #[serde(default)]
    uninstall_names: Vec<String>,
    #[serde(default)]
    app_paths: Vec<String>,
}

const PROFILES_TOML: &str = include_str!("profiles.toml");

/// Catálogo parseado uma única vez, no primeiro uso.
fn specs() -> &'static [ProfileSpec] {
    static SPECS: OnceLock<Vec<ProfileSpec>> = OnceLock::new();
    SPECS
        .get_or_init(|| {
            #[derive(Deserialize)]
            struct Catalog {
                emulator: Vec<ProfileSpec>,
            }
            toml::from_str::<Catalog>(PROFILES_TOML)
                .expect("profiles.toml embutido deve ser válido")
                .emulator
        })
        .as_slice()
}

/// Identifica o emulador presente em `root` testando cada perfil do catálogo.
pub fn detect(root: &Path) -> Option<EmulatorProfile> {
    specs().iter().find_map(|spec| try_match(root, spec))
}

/// Variante assíncrona de [`detect`], usada no mobile: em vez de checar
/// `is_dir()` no filesystem, delega a existência de cada caminho candidato a
/// `exists` (tipicamente uma chamada ao plugin SAF). `root_display` só é usado
/// para preencher `EmulatorProfile::root_path` no perfil resultante.
#[cfg(mobile)]
pub async fn detect_async<F, Fut>(root_display: &str, mut exists: F) -> Option<EmulatorProfile>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    for spec in specs() {
        if let Some(profile) = try_match_async(root_display, spec, &mut exists).await {
            return Some(profile);
        }
    }
    None
}

#[cfg(any(mobile, test))]
async fn try_match_async<F, Fut>(
    root_display: &str,
    spec: &ProfileSpec,
    exists: &mut F,
) -> Option<EmulatorProfile>
where
    F: FnMut(String) -> Fut,
    Fut: std::future::Future<Output = bool>,
{
    // 1. Resolve a base: primeiro base_candidate existente, ou a própria raiz.
    let mut found = None;
    for c in &spec.base_candidates {
        if exists(c.clone()).await {
            found = Some(c.clone());
            break;
        }
    }
    let base = match found {
        Some(c) => c,
        None if can_match_at_root(spec) => String::new(),
        None => return None,
    };
    let join_base = |d: &str| -> String {
        if base.is_empty() {
            d.to_string()
        } else {
            format!("{base}/{d}")
        }
    };

    // 2. required: todas precisam existir sob a base.
    for d in &spec.required {
        if !exists(join_base(d)).await {
            return None;
        }
    }
    // 3. markers: ao menos uma precisa existir (quando há marcadores).
    if !spec.markers.is_empty() {
        let mut any = false;
        for d in &spec.markers {
            if exists(join_base(d)).await {
                any = true;
                break;
            }
        }
        if !any {
            return None;
        }
    }

    let join_vec = |dirs: &[String]| -> Vec<PathBuf> {
        dirs.iter().map(|d| PathBuf::from(join_base(d))).collect()
    };
    Some(EmulatorProfile {
        name: spec.name.clone(),
        root_path: PathBuf::from(root_display),
        saves_paths: join_vec(&spec.saves),
        config_paths: join_vec(&spec.config),
        state_paths: join_vec(&spec.states),
        exclude_patterns: spec.exclude.clone(),
    })
}

/// Nomes de processo do emulador de nome canônico `name`; vazio se desconhecido.
/// Só-desktop: consumido pelo process watcher, inexistente no mobile.
#[cfg(desktop)]
pub fn process_names(name: &str) -> Vec<String> {
    specs()
        .iter()
        .find(|s| s.name == name)
        .map(|s| s.process_names.clone())
        .unwrap_or_default()
}

/// Varre o catálogo por emuladores instalados no sistema. Não persiste nada.
pub fn discover_installed() -> Vec<DiscoveredEmulator> {
    let libraries = steam_libraries();
    specs()
        .iter()
        .flat_map(|spec| {
            let data_roots = data_roots(spec);
            let registry = registry_match(spec);
            let steam: Vec<PathBuf> = libraries
                .iter()
                .flat_map(|library| {
                    spec.steam_dirs
                        .iter()
                        .map(|dir| library.join("steamapps").join("common").join(dir))
                })
                .filter(|dir| dir.is_dir())
                .collect();
            let registered = registry.installed || !steam.is_empty();
            let install_dirs: Vec<PathBuf> =
                registry.install_dirs.into_iter().chain(steam).collect();
            discover_in(spec, &data_roots, &install_dirs, registered)
        })
        .collect()
}

/// Lists every place one emulator can be added from: each folder that already
/// has saves, or else the folder it would create them in. `registered` means the
/// system reports it installed.
fn discover_in(
    spec: &ProfileSpec,
    data_roots: &[PathBuf],
    install_dirs: &[PathBuf],
    registered: bool,
) -> Vec<DiscoveredEmulator> {
    let entry = |profile, has_saves| DiscoveredEmulator {
        name: spec.name.clone(),
        profile,
        source: match (registered, has_saves) {
            (true, true) => DiscoverySource::Both,
            (true, false) => DiscoverySource::Registry,
            (false, _) => DiscoverySource::DataDir,
        },
        has_saves,
    };

    let mut seen = HashSet::new();
    let mut found = Vec::new();
    for root in data_roots.iter().chain(install_dirs) {
        let existing = try_match(root, spec);
        let in_use = install_dirs.contains(root)
            && root.is_dir()
            && (spec.data_in_install_dir || is_portable(spec, root));
        if (existing.is_none() && !in_use) || !seen.insert(folder_key(root)) {
            continue;
        }
        let has_saves = existing.is_some();
        let profile = existing.unwrap_or_else(|| default_profile(spec, root));
        found.push(entry(Some(profile), has_saves));
    }
    if !found.is_empty() {
        return found;
    }

    let existing = data_roots.iter().find(|root| root.is_dir());
    if !registered && existing.is_none() {
        return found;
    }
    let root = existing.or_else(|| data_roots.first());
    vec![entry(root.map(|root| default_profile(spec, root)), false)]
}

fn is_portable(spec: &ProfileSpec, dir: &Path) -> bool {
    spec.portable_markers.iter().any(|m| dir.join(m).exists())
        && !spec.portable_unless.iter().any(|m| dir.join(m).exists())
}

/// Two spellings of one folder count once; Windows ignores case.
fn folder_key(dir: &Path) -> String {
    let key = dir.to_string_lossy().replace('\\', "/");
    let key = key.trim_end_matches('/');
    if cfg!(windows) {
        key.to_lowercase()
    } else {
        key.to_string()
    }
}

/// Catalog layout for a folder that does not have the save folders yet.
fn default_profile(spec: &ProfileSpec, root: &Path) -> EmulatorProfile {
    if let Some(profile) = try_match(root, spec) {
        return profile;
    }
    let is_base_itself = spec
        .base_candidates
        .first()
        .is_some_and(|c| root.file_name().is_some_and(|name| name == c.as_str()));
    let base = if is_base_itself {
        PathBuf::new()
    } else {
        spec.base_candidates
            .iter()
            .find(|c| {
                c.split_once('/')
                    .is_some_and(|(parent, _)| root.join(parent).is_dir())
            })
            .or_else(|| spec.base_candidates.first())
            .map(PathBuf::from)
            .unwrap_or_default()
    };
    profile_at(spec, root, &base)
}

fn profile_at(spec: &ProfileSpec, root: &Path, base: &Path) -> EmulatorProfile {
    let join = |dirs: &[String]| -> Vec<PathBuf> { dirs.iter().map(|d| base.join(d)).collect() };
    EmulatorProfile {
        name: spec.name.clone(),
        root_path: root.to_path_buf(),
        saves_paths: join(&spec.saves),
        config_paths: join(&spec.config),
        state_paths: join(&spec.states),
        exclude_patterns: spec.exclude.clone(),
    }
}

/// Profile for a folder the user tied to `name`, with or without saves in it.
#[cfg(desktop)]
pub fn profile_for(name: &str, root: &Path) -> Option<EmulatorProfile> {
    let spec = specs().iter().find(|s| s.name == name)?;
    Some(default_profile(spec, root))
}

/// Whether `root` is one of the catalog's own data folders for `name`, which may
/// be created when it does not exist yet.
#[cfg(desktop)]
pub fn is_data_root(name: &str, root: &Path) -> bool {
    specs()
        .iter()
        .find(|s| s.name == name)
        .is_some_and(|spec| data_roots(spec).iter().any(|r| r == root))
}

fn data_roots(spec: &ProfileSpec) -> Vec<PathBuf> {
    data_dirs_for_os(spec)
        .iter()
        .filter_map(|tpl| expand_placeholders(tpl))
        .collect()
}

/// Install folder named by an uninstall command or icon path. `None` for shared
/// launchers, whose folder is not the program's.
#[cfg_attr(not(windows), allow(dead_code))]
fn install_dir_from_command(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    let path = match command.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next()?,
        None => {
            let end = command.to_ascii_lowercase().find(".exe").map(|i| i + 4);
            &command[..end.unwrap_or(command.len())]
        }
    };
    let (dir, file) = path.rsplit_once(['\\', '/'])?;
    let shared = ["steam.exe", "msiexec.exe", "rundll32.exe"];
    if shared.iter().any(|s| file.eq_ignore_ascii_case(s)) {
        return None;
    }
    Some(PathBuf::from(dir))
}

/// Library folders listed in Steam's `libraryfolders.vdf`.
#[cfg_attr(not(windows), allow(dead_code))]
fn parse_library_folders(vdf: &str) -> Vec<PathBuf> {
    vdf.lines()
        .filter_map(|line| {
            let value = line.trim().strip_prefix("\"path\"")?.trim();
            let value = value.strip_prefix('"')?.strip_suffix('"')?;
            Some(PathBuf::from(value.replace("\\\\", "\\")))
        })
        .collect()
}

#[cfg(windows)]
fn steam_libraries() -> Vec<PathBuf> {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    // The per-user value is lowercased with forward slashes, so it comes second.
    let steam = [
        (
            HKEY_LOCAL_MACHINE,
            r"SOFTWARE\WOW6432Node\Valve\Steam",
            "InstallPath",
        ),
        (HKEY_CURRENT_USER, r"SOFTWARE\Valve\Steam", "SteamPath"),
    ]
    .into_iter()
    .find_map(|(hive, key, value)| {
        let key = RegKey::predef(hive).open_subkey(key).ok()?;
        key.get_value::<String, _>(value).ok()
    });
    let Some(steam) = steam.map(PathBuf::from) else {
        return Vec::new();
    };
    let vdf = std::fs::read_to_string(steam.join("steamapps").join("libraryfolders.vdf"))
        .unwrap_or_default();
    let mut libraries = vec![steam];
    libraries.extend(parse_library_folders(&vdf));
    libraries
}

#[cfg(not(windows))]
fn steam_libraries() -> Vec<PathBuf> {
    Vec::new()
}

/// Os `data_dirs` do SO em que o binário roda.
fn data_dirs_for_os(spec: &ProfileSpec) -> &[String] {
    #[cfg(target_os = "windows")]
    {
        spec.data_dirs.windows.as_slice()
    }
    #[cfg(target_os = "macos")]
    {
        spec.data_dirs.macos.as_slice()
    }
    #[cfg(not(any(target_os = "windows", target_os = "macos")))]
    {
        spec.data_dirs.linux.as_slice()
    }
}

/// Resolve um template de `data_dirs` num caminho absoluto. `None` se o
/// placeholder for desconhecido ou o diretório base do SO não existir.
fn expand_placeholders(template: &str) -> Option<PathBuf> {
    let Some((key, rest)) = split_placeholder(template) else {
        // Sem placeholder: caminho literal.
        return Some(PathBuf::from(template));
    };
    let base = resolve_base(key)?;
    Some(if rest.is_empty() {
        base
    } else {
        base.join(rest)
    })
}

/// Separa `"{key}/rest"` em `(key, rest)`. `None` se não começa com `{...}`.
fn split_placeholder(template: &str) -> Option<(&str, &str)> {
    let stripped = template.strip_prefix('{')?;
    let end = stripped.find('}')?;
    let key = &stripped[..end];
    let rest = stripped[end + 1..].trim_start_matches('/');
    Some((key, rest))
}

/// Diretório base de cada placeholder, via crate `dirs`.
fn resolve_base(key: &str) -> Option<PathBuf> {
    match key {
        "documents" => dirs::document_dir(),
        "localappdata" => dirs::data_local_dir(),
        "appdata" | "config" => dirs::config_dir(),
        "home" => dirs::home_dir(),
        _ => None,
    }
}

/// Resultado da consulta ao registro (Sinal B).
struct RegistryMatch {
    installed: bool,
    install_dirs: Vec<PathBuf>,
}

/// Consulta o registro do Windows: App Paths (por executável) e Uninstall
/// (DisplayName). Devolve "não instalado" fora do Windows.
#[cfg(windows)]
fn registry_match(spec: &ProfileSpec) -> RegistryMatch {
    use winreg::enums::{HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE};
    use winreg::RegKey;

    let mut found = RegistryMatch {
        installed: false,
        install_dirs: Vec::new(),
    };

    // App Paths: o valor padrão da chave é o caminho do executável.
    for exe in &spec.registry.app_paths {
        let sub = format!(r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe}");
        for hive in [HKEY_LOCAL_MACHINE, HKEY_CURRENT_USER] {
            if let Ok(key) = RegKey::predef(hive).open_subkey(&sub) {
                found.installed = true;
                if let Ok(path) = key.get_value::<String, _>("") {
                    found.install_dirs.extend(install_dir_from_command(&path));
                }
            }
        }
    }

    if spec.registry.uninstall_names.is_empty() {
        return found;
    }
    let roots = [
        (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            RegKey::predef(HKEY_LOCAL_MACHINE),
            r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
        (
            RegKey::predef(HKEY_CURRENT_USER),
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall",
        ),
    ];
    for (hive, base) in &roots {
        let Ok(root) = hive.open_subkey(base) else {
            continue;
        };
        for sub in root.enum_keys().flatten() {
            let Ok(key) = root.open_subkey(&sub) else {
                continue;
            };
            let Ok(display) = key.get_value::<String, _>("DisplayName") else {
                continue;
            };
            if !spec
                .registry
                .uninstall_names
                .iter()
                .any(|n| display.contains(n.as_str()))
            {
                continue;
            }
            found.installed = true;
            let value = |name: &str| key.get_value::<String, _>(name).ok();
            let dir = value("InstallLocation")
                .filter(|location| !location.trim().is_empty())
                .map(|location| PathBuf::from(location.trim().trim_matches('"')))
                .or_else(|| {
                    ["UninstallString", "DisplayIcon"]
                        .into_iter()
                        .filter_map(value)
                        .find_map(|command| install_dir_from_command(&command))
                });
            found.install_dirs.extend(dir);
        }
    }
    found
}

#[cfg(not(windows))]
fn registry_match(_spec: &ProfileSpec) -> RegistryMatch {
    RegistryMatch {
        installed: false,
        install_dirs: Vec::new(),
    }
}

// The root itself may be the base: Android's tree picker cannot grant the
// storage root, so users pick the emulator folder (e.g. PSP/) directly.
// Without markers or required dirs that fallback would match any folder.
fn can_match_at_root(spec: &ProfileSpec) -> bool {
    spec.base_candidates.is_empty() || !spec.markers.is_empty() || !spec.required.is_empty()
}

/// Tenta casar um perfil com `root`. `None` quando a base ou os marcadores não
/// batem.
fn try_match(root: &Path, spec: &ProfileSpec) -> Option<EmulatorProfile> {
    // 1. Resolve a base: primeiro base_candidate existente, ou a própria raiz.
    let found = spec
        .base_candidates
        .iter()
        .map(PathBuf::from)
        .find(|c| root.join(c).is_dir());
    let base = match found {
        Some(c) => c,
        None if can_match_at_root(spec) => PathBuf::new(),
        None => return None,
    };
    let base_abs = root.join(&base);

    // 2. required: todas precisam existir sob a base.
    if !spec.required.iter().all(|d| base_abs.join(d).is_dir()) {
        return None;
    }
    // 3. markers: ao menos uma precisa existir (quando há marcadores).
    if !spec.markers.is_empty() && !spec.markers.iter().any(|d| base_abs.join(d).is_dir()) {
        return None;
    }

    Some(profile_at(spec, root, &base))
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    /// Monta um `ProfileSpec` sintético com defaults vazios, para exercitar
    /// `try_match`/`discover_in` sem depender do `profiles.toml` real.
    fn synthetic_spec(name: &str) -> ProfileSpec {
        ProfileSpec {
            name: name.to_string(),
            process_names: Vec::new(),
            base_candidates: Vec::new(),
            required: Vec::new(),
            markers: Vec::new(),
            saves: Vec::new(),
            states: Vec::new(),
            config: Vec::new(),
            exclude: Vec::new(),
            portable_markers: Vec::new(),
            portable_unless: Vec::new(),
            data_in_install_dir: false,
            steam_dirs: Vec::new(),
            data_dirs: DataDirs::default(),
            registry: RegistryHints::default(),
        }
    }

    /// Preenche o campo de `data_dirs` do SO em que o teste está rodando
    /// (mesmo critério de `data_dirs_for_os`). Setar sempre `.linux` fazia
    /// esses testes passarem em vazio no CI Windows, sem exercitar nada.
    fn set_data_dir(spec: &mut ProfileSpec, path: String) {
        #[cfg(target_os = "windows")]
        {
            spec.data_dirs.windows = vec![path];
        }
        #[cfg(target_os = "macos")]
        {
            spec.data_dirs.macos = vec![path];
        }
        #[cfg(not(any(target_os = "windows", target_os = "macos")))]
        {
            spec.data_dirs.linux = vec![path];
        }
    }

    #[test]
    fn try_match_aceita_apenas_com_required_quando_markers_vazio() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("saves_dir")).unwrap();

        let mut spec = synthetic_spec("Sintetico");
        spec.required = vec!["saves_dir".into()];
        spec.saves = vec!["saves_dir".into()];

        let profile = try_match(tmp.path(), &spec).expect("markers vazio não deveria bloquear");
        assert_eq!(profile.name, "Sintetico");
        assert_eq!(profile.saves_paths, vec![PathBuf::from("saves_dir")]);
    }

    #[test]
    fn try_match_falha_quando_required_ausente() {
        let tmp = tempfile::tempdir().unwrap();

        let mut spec = synthetic_spec("Sintetico");
        spec.required = vec!["nao_existe".into()];

        assert!(try_match(tmp.path(), &spec).is_none());
    }

    #[test]
    fn try_match_falha_quando_nenhum_base_candidate_existe() {
        let tmp = tempfile::tempdir().unwrap();

        let mut spec = synthetic_spec("Sintetico");
        spec.base_candidates = vec!["a".into(), "b".into()];

        assert!(try_match(tmp.path(), &spec).is_none());
    }

    #[test]
    fn try_match_usa_o_primeiro_base_candidate_existente() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("b").join("SAVEDATA")).unwrap();

        let mut spec = synthetic_spec("Sintetico");
        spec.base_candidates = vec!["a".into(), "b".into()];
        spec.markers = vec!["SAVEDATA".into()];
        spec.saves = vec!["SAVEDATA".into()];

        let profile = try_match(tmp.path(), &spec).expect("deveria casar via base 'b'");
        assert_eq!(profile.saves_paths, vec![Path::new("b").join("SAVEDATA")]);
    }

    fn psp_like_spec() -> ProfileSpec {
        let mut spec = synthetic_spec("Synthetic");
        spec.base_candidates = vec!["PSP".into(), "memstick/PSP".into()];
        spec.markers = vec!["SAVEDATA".into()];
        spec.saves = vec!["SAVEDATA".into()];
        spec
    }

    #[test]
    fn try_match_falls_back_to_root_when_no_base_candidate_exists() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("SAVEDATA")).unwrap();

        let profile = try_match(tmp.path(), &psp_like_spec()).expect("root should be the base");
        assert_eq!(profile.saves_paths, vec![PathBuf::from("SAVEDATA")]);
    }

    #[test]
    fn try_match_prefers_base_candidate_over_root() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("SAVEDATA")).unwrap();
        fs::create_dir_all(tmp.path().join("PSP").join("SAVEDATA")).unwrap();

        let profile = try_match(tmp.path(), &psp_like_spec()).unwrap();
        assert_eq!(profile.saves_paths, vec![Path::new("PSP").join("SAVEDATA")]);
    }

    #[test]
    fn try_match_root_fallback_needs_markers_or_required() {
        let tmp = tempfile::tempdir().unwrap();
        let mut spec = synthetic_spec("Synthetic");
        spec.base_candidates = vec!["PSP".into()];

        assert!(try_match(tmp.path(), &spec).is_none());
    }

    async fn match_in(dirs: &[&str], spec: &ProfileSpec) -> Option<EmulatorProfile> {
        let dirs: std::collections::HashSet<String> = dirs.iter().map(|d| d.to_string()).collect();
        try_match_async("content://tree", spec, &mut |rel: String| {
            let found = dirs.contains(&rel);
            async move { found }
        })
        .await
    }

    #[tokio::test]
    async fn try_match_async_falls_back_to_root_when_no_base_candidate_exists() {
        let profile = match_in(&["SAVEDATA"], &psp_like_spec())
            .await
            .expect("root should be the base");
        assert_eq!(profile.saves_paths, vec![PathBuf::from("SAVEDATA")]);
    }

    #[tokio::test]
    async fn try_match_async_prefers_base_candidate_over_root() {
        let profile = match_in(&["SAVEDATA", "PSP", "PSP/SAVEDATA"], &psp_like_spec())
            .await
            .unwrap();
        assert_eq!(profile.saves_paths, vec![PathBuf::from("PSP/SAVEDATA")]);
    }

    #[tokio::test]
    async fn try_match_async_root_fallback_needs_markers_or_required() {
        let mut spec = synthetic_spec("Synthetic");
        spec.base_candidates = vec!["PSP".into()];

        assert!(match_in(&[], &spec).await.is_none());
    }

    #[test]
    fn discover_one_encontra_via_data_dir_literal() {
        let tmp = tempfile::tempdir().unwrap();
        fs::create_dir_all(tmp.path().join("SAVEDATA")).unwrap();

        let mut spec = synthetic_spec("Sintetico");
        spec.markers = vec!["SAVEDATA".into()];
        spec.saves = vec!["SAVEDATA".into()];
        // Caminho literal (sem placeholder) — evita depender de $HOME/$XDG.
        set_data_dir(&mut spec, tmp.path().to_string_lossy().into_owned());

        let discovered = discover_in(&spec, &data_roots(&spec), &[], false)
            .pop()
            .expect("deveria descobrir via data_dir");
        assert_eq!(discovered.name, "Sintetico");
        let profile = discovered.profile.expect("perfil deveria ter sido montado");
        assert_eq!(profile.saves_paths, vec![PathBuf::from("SAVEDATA")]);
        assert!(matches!(discovered.source, DiscoverySource::DataDir));
    }

    #[test]
    fn discover_one_retorna_none_sem_data_dir_nem_registro() {
        let mut spec = synthetic_spec("Inexistente");
        // data_dirs vazio, sem markers/registry — nada bate.
        set_data_dir(&mut spec, "/caminho/que/nao/existe/em/lugar/nenhum".into());
        spec.markers = vec!["qualquer".into()];
        spec.saves = vec!["qualquer".into()];

        assert!(discover_in(&spec, &data_roots(&spec), &[], false).is_empty());
    }

    #[test]
    fn an_existing_data_folder_without_saves_is_still_offered() {
        let tmp = tempfile::tempdir().unwrap();
        let mut spec = synthetic_spec("Synthetic");
        spec.markers = vec!["SAVEDATA".into()];
        spec.saves = vec!["SAVEDATA".into()];
        set_data_dir(&mut spec, tmp.path().to_string_lossy().into_owned());

        let found = discover_in(&spec, &data_roots(&spec), &[], false);

        assert_eq!(roots(&found), vec![tmp.path().to_path_buf()]);
        assert!(!found[0].has_saves);
    }

    #[cfg(not(windows))]
    #[test]
    fn registry_match_fora_do_windows_nunca_confirma_instalacao() {
        let mut spec = synthetic_spec("Qualquer");
        spec.registry.uninstall_names = vec!["Qualquer".into()];
        spec.registry.app_paths = vec!["qualquer.exe".into()];

        let result = registry_match(&spec);
        assert!(!result.installed);
        assert!(result.install_dirs.is_empty());
    }

    #[test]
    fn discover_installed_nao_panica_e_respeita_o_catalogo() {
        let known_names: Vec<&str> = specs().iter().map(|s| s.name.as_str()).collect();
        for discovered in discover_installed() {
            assert!(
                known_names.contains(&discovered.name.as_str()),
                "descobriu emulador fora do catálogo: {}",
                discovered.name
            );
        }
    }

    #[test]
    fn profiles_toml_parseia_e_contem_perfis_conhecidos() {
        let names: Vec<&str> = specs().iter().map(|s| s.name.as_str()).collect();
        assert!(names.contains(&"PPSSPP"), "esperava PPSSPP no catálogo");
        assert!(names.contains(&"PCSX2"), "esperava PCSX2 no catálogo");
        assert!(
            names.contains(&"RetroArch"),
            "esperava RetroArch no catálogo"
        );
        assert!(
            names.contains(&"DuckStation"),
            "esperava DuckStation no catálogo"
        );
    }

    #[test]
    fn process_names_conhecido_e_desconhecido() {
        assert!(!process_names("PPSSPP").is_empty());
        assert!(process_names("Inexistente").is_empty());
    }

    #[test]
    fn split_placeholder_separa_chave_e_resto() {
        assert_eq!(
            split_placeholder("{documents}/PPSSPP"),
            Some(("documents", "PPSSPP"))
        );
        assert_eq!(
            split_placeholder("{home}/Library/Application Support/PPSSPP"),
            Some(("home", "Library/Application Support/PPSSPP"))
        );
        assert_eq!(split_placeholder("{home}"), Some(("home", "")));
        // Sem placeholder = literal.
        assert_eq!(split_placeholder("/caminho/literal"), None);
    }

    #[test]
    fn expand_placeholders_trata_literal_e_desconhecido() {
        // Placeholder desconhecido não resolve.
        assert_eq!(expand_placeholders("{desconhecido}/x"), None);
        assert_eq!(resolve_base("desconhecido"), None);
        // Caminho literal volta como está.
        assert_eq!(
            expand_placeholders("/abs/literal"),
            Some(PathBuf::from("/abs/literal"))
        );
    }

    #[test]
    fn expand_placeholders_sem_resto_devolve_a_propria_base() {
        // "{home}" sem sufixo: o resultado é a própria pasta base, sem join.
        let home = dirs::home_dir().expect("HOME deveria existir no ambiente de teste");
        assert_eq!(expand_placeholders("{home}"), Some(home));
    }

    #[test]
    fn data_dirs_do_so_atual_nao_sao_vazios_no_catalogo() {
        // Cada perfil deve ter ao menos um data_dir para o SO de teste, senão a
        // descoberta automática nunca o encontraria nesta plataforma. Exceção:
        // RetroArch no Windows roda de forma portátil (zip, Steam ou instalador
        // em qualquer pasta) — não existe pasta de dados fixa lá, só o registro
        // (Sinal B) ajuda a descobrir.
        for spec in specs() {
            if cfg!(target_os = "windows") && spec.name == "RetroArch" {
                continue;
            }
            assert!(
                !data_dirs_for_os(spec).is_empty(),
                "{} sem data_dirs para este SO",
                spec.name
            );
        }
    }

    #[test]
    fn catalogo_inclui_caminhos_flatpak_no_linux_para_steam_deck() {
        // No Steam Deck (EmuDeck) os emuladores rodam como Flatpak; seus saves
        // ficam em ~/.var/app/<app-id>/... — sem isso a descoberta automática
        // não os encontra. Tranca as entradas contra regressão/typo.
        let app_id = |name: &str| -> String {
            specs()
                .iter()
                .find(|s| s.name == name)
                .map(|s| s.data_dirs.linux.join("|"))
                .unwrap_or_default()
        };
        assert!(
            app_id("PPSSPP").contains(".var/app/org.ppsspp.PPSSPP"),
            "PPSSPP deve ter o caminho Flatpak nos data_dirs.linux"
        );
        assert!(
            app_id("PCSX2").contains(".var/app/net.pcsx2.PCSX2"),
            "PCSX2 deve ter o caminho Flatpak nos data_dirs.linux"
        );
    }

    fn spec_of(name: &str) -> &'static ProfileSpec {
        specs().iter().find(|s| s.name == name).unwrap()
    }

    fn make(root: &Path, dirs: &[&str]) -> PathBuf {
        for dir in dirs {
            std::fs::create_dir_all(root.join(dir)).unwrap();
        }
        root.to_path_buf()
    }

    fn roots(found: &[DiscoveredEmulator]) -> Vec<PathBuf> {
        found
            .iter()
            .filter_map(|d| d.profile.as_ref().map(|p| p.root_path.clone()))
            .collect()
    }

    #[test]
    fn install_dir_comes_from_the_uninstaller_or_icon_path() {
        let expected = Some(PathBuf::from(r"C:\RetroArch-Win64"));
        for command in [
            r"C:\RetroArch-Win64\uninstall.exe",
            r#""C:\RetroArch-Win64\uninstall.exe" /S"#,
            r"C:\RetroArch-Win64\retroarch.exe,0",
        ] {
            assert_eq!(install_dir_from_command(command), expected, "{command}");
        }
    }

    #[test]
    fn shared_launchers_do_not_name_an_install_dir() {
        for command in [
            r#""C:\Program Files (x86)\Steam\steam.exe" steam://uninstall/1118310"#,
            "MsiExec.exe /X{0000-0000}",
            r"C:\Windows\System32\msiexec.exe /I{0000}",
            "",
        ] {
            assert_eq!(install_dir_from_command(command), None, "{command}");
        }
    }

    #[test]
    fn steam_libraries_are_read_from_every_drive() {
        let vdf = "\"libraryfolders\"\n{\n\t\"0\"\n\t{\n\t\t\"path\"\t\t\"C:\\\\Program Files (x86)\\\\Steam\"\n\t}\n\t\"1\"\n\t{\n\t\t\"path\"\t\t\"D:\\\\SteamLibrary\"\n\t}\n}\n";

        assert_eq!(
            parse_library_folders(vdf),
            vec![
                PathBuf::from(r"C:\Program Files (x86)\Steam"),
                PathBuf::from(r"D:\SteamLibrary")
            ]
        );
    }

    #[test]
    fn every_installation_with_saves_is_offered() {
        let tmp = tempfile::tempdir().unwrap();
        let standalone = make(&tmp.path().join("standalone"), &["saves/mGBA"]);
        let steam = make(&tmp.path().join("steam"), &["states"]);

        let found = discover_in(
            spec_of("RetroArch"),
            &[],
            &[standalone.clone(), steam.clone(), standalone.clone()],
            true,
        );

        assert_eq!(roots(&found), vec![standalone, steam]);
        assert!(found.iter().all(|d| d.has_saves));
    }

    #[test]
    fn installed_retroarch_without_saves_uses_its_own_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let install = make(&tmp.path().join("ra"), &[]);
        std::fs::create_dir_all(&install).unwrap();

        let found = discover_in(
            spec_of("RetroArch"),
            &[],
            std::slice::from_ref(&install),
            true,
        );

        assert_eq!(roots(&found), vec![install]);
        assert!(!found[0].has_saves);
        assert_eq!(
            found[0].profile.as_ref().unwrap().saves_paths,
            vec![PathBuf::from("saves")]
        );
    }

    #[test]
    fn installed_emulator_without_data_gets_the_default_data_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let default_data = tmp.path().join("Local/DuckStation");
        let legacy = tmp.path().join("Documents/DuckStation");
        let program = make(
            &tmp.path().join("Program Files/DuckStation"),
            &["resources"],
        );

        let found = discover_in(
            spec_of("DuckStation"),
            &[default_data.clone(), legacy],
            &[program],
            true,
        );

        assert_eq!(roots(&found), vec![default_data]);
        assert!(!found[0].has_saves);
    }

    #[test]
    fn portable_installation_keeps_its_data_beside_the_program() {
        let tmp = tempfile::tempdir().unwrap();
        let documents = tmp.path().join("Documents/PCSX2");
        let program = make(&tmp.path().join("pcsx2"), &[]);
        std::fs::create_dir_all(&program).unwrap();
        std::fs::write(program.join("portable.ini"), "").unwrap();

        let found = discover_in(
            spec_of("PCSX2"),
            &[documents],
            std::slice::from_ref(&program),
            true,
        );

        assert_eq!(roots(&found), vec![program]);
    }

    #[test]
    fn nothing_is_offered_for_an_emulator_that_is_not_installed() {
        let tmp = tempfile::tempdir().unwrap();

        let found = discover_in(
            spec_of("PCSX2"),
            &[tmp.path().join("Documents/PCSX2")],
            &[],
            false,
        );

        assert!(found.is_empty());
    }

    #[test]
    fn registered_emulator_with_no_known_location_is_listed_without_a_profile() {
        let found = discover_in(spec_of("RetroArch"), &[], &[], true);

        assert_eq!(found.len(), 1);
        assert_eq!(found[0].profile, None);
    }

    #[test]
    fn default_ppsspp_layout_follows_the_chosen_folder() {
        let tmp = tempfile::tempdir().unwrap();
        let spec = spec_of("PPSSPP");
        let data = make(&tmp.path().join("data"), &[]);
        let portable = make(&tmp.path().join("portable"), &["memstick"]);

        assert_eq!(
            default_profile(spec, &data).saves_paths,
            vec![PathBuf::from("PSP").join("SAVEDATA")]
        );
        assert_eq!(
            default_profile(spec, &portable).saves_paths,
            vec![PathBuf::from("memstick/PSP").join("SAVEDATA")]
        );
        assert_eq!(
            default_profile(spec, &tmp.path().join("x/PSP")).saves_paths,
            vec![PathBuf::from("SAVEDATA")]
        );
    }
}
