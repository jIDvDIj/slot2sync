//! Cenários de integração do `SyncEngine`: engine real de ponta a ponta —
//! SQLite em memória e filesystem em `tempdir` — com o Drive substituído pelo
//! [`MockDrive`] em memória. O engine não depende do runtime do Tauri: os
//! eventos que ele produz vão para um [`EventBus`] sem assinantes.
//! Sem rede e sem credenciais; testes com credenciais reais ficam atrás da
//! feature `integration-tests` (hoje vazia).

use std::path::PathBuf;
use std::sync::atomic::Ordering;
use std::sync::Arc;

use super::engine::{ConflictChoice, ConflictChoiceResult, ConflictResolution, ResolveOutcome};
use super::{
    DesktopStorage, LastSyncStore, Layout, SyncCategory, SyncDirection, SyncEngine, SyncState,
    SyncSummary, SyncTarget,
};
use crate::constants::{
    REMOTE_BATCH_MIN_OPS, REMOTE_MANIFEST_FILE, TRIGGER_MANUAL, TRIGGER_SCHEDULED,
};
use crate::drive::mock::MockDrive;
use crate::emulator::EmulatorProfile;
use crate::events::bus::{AppEvent, EventBus};
use crate::remote::RemoteProvider;
use crate::secrets::{MemSecrets, SecretStore};
use crate::storage::db::Db;
use crate::storage::settings::NotificationLevel;
use crate::storage::{conflicts, emulators, manifest, settings};
use crate::sync::queue::SyncQueueSnapshot;
use crate::sync::FileLoc;

const EMU: &str = "PPSSPP";
const T: i64 = 1_700_000_000_000;
const S10: i64 = 10_000; // 10s — bem além da tolerância de ±2s do diff.

/// Fixture completa: engine pronto para sincronizar um emulador com uma
/// categoria de saves, contra um Drive falso.
struct Harness {
    _tmp: tempfile::TempDir,
    db: Db,
    bus: EventBus,
    drive: Arc<MockDrive>,
    engine: SyncEngine,
    saves_dir: PathBuf,
    backups_dir: PathBuf,
    device_id: String,
}

impl Harness {
    async fn new() -> Self {
        Self::with_storage(Arc::new(DesktopStorage)).await
    }

    /// Fixture com um [`LocalStorage`] escolhido pelo teste — usado pelo
    /// cenário de FAT32, que precisa de um filesystem que arredonde o mtime.
    async fn with_storage(storage: Arc<dyn crate::sync::LocalStorage>) -> Self {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("emulador");
        let saves_dir = root.join("saves");
        std::fs::create_dir_all(&saves_dir).unwrap();
        let backups_dir = tmp.path().join("backups");

        let db = Db::open_in_memory().unwrap();
        let profile = EmulatorProfile {
            name: EMU.to_string(),
            root_path: root,
            saves_paths: vec![PathBuf::from("saves")],
            config_paths: vec![],
            state_paths: vec![],
            exclude_patterns: vec!["*.tmp".into()],
        };
        db.with(move |conn| emulators::upsert(conn, &profile))
            .await
            .unwrap();
        // Sem notificações nativas: nada assina o barramento nestes testes,
        // mas o nível `None` deixa isso explícito no cenário.
        db.with(|conn| settings::set_notification_level(conn, NotificationLevel::None))
            .await
            .unwrap();

        let secrets: Arc<dyn SecretStore> = Arc::new(MemSecrets::default());
        let device_id = crate::device::get_or_create(&*secrets).unwrap();

        let drive = Arc::new(MockDrive::new());

        let bus = EventBus::new();
        let remote_provider = drive.clone() as Arc<dyn RemoteProvider>;
        let engine = SyncEngine::new(
            db.clone(),
            Some(remote_provider),
            bus.clone(),
            LastSyncStore::default(),
            backups_dir.clone(),
            storage,
            secrets,
        );

        Self {
            _tmp: tmp,
            db,
            bus,
            drive,
            engine,
            saves_dir,
            backups_dir,
            device_id,
        }
    }

    /// Assina o barramento. O canal bufferiza até a capacidade dele, então o
    /// teste pode assinar, rodar o sync e só depois drenar o que foi
    /// publicado.
    fn subscribe(&self) -> tokio::sync::broadcast::Receiver<AppEvent> {
        self.bus.subscribe()
    }

    /// Grava um save local com mtime controlado.
    fn write_local(&self, rel_path: &str, content: &[u8], mtime_ms: i64) {
        let path = self.saves_dir.join(rel_path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        let ft = filetime::FileTime::from_unix_time(
            mtime_ms / 1000,
            ((mtime_ms % 1000) * 1_000_000) as u32,
        );
        filetime::set_file_mtime(&path, ft).unwrap();
    }

    fn read_local(&self, rel_path: &str) -> Vec<u8> {
        std::fs::read(self.saves_dir.join(rel_path)).unwrap()
    }

    fn seed_remote(&self, rel_path: &str, content: &[u8], mtime_ms: i64, device_id: Option<&str>) {
        self.drive.seed_category_file(
            EMU,
            SyncCategory::Saves,
            rel_path,
            content,
            mtime_ms,
            device_id,
        );
    }

    fn remote_content(&self, rel_path: &str) -> Option<Vec<u8>> {
        self.drive
            .file_by_path(EMU, SyncCategory::Saves, rel_path)
            .map(|f| f.content)
    }

    async fn sync(&self) -> SyncSummary {
        self.sync_dir(SyncDirection::Bidirectional).await
    }

    async fn sync_dir(&self, direction: SyncDirection) -> SyncSummary {
        self.engine.sync_all(direction, "teste").await.unwrap()
    }

    async fn sync_with_layout(&self, template: &str) -> SyncSummary {
        self.sync_target(self.layout_target(template).await).await
    }

    /// Profiles carry no layouts until detection exists, so layout scenarios
    /// build the target themselves and drive `sync_target` directly.
    async fn layout_target(&self, template: &str) -> SyncTarget {
        let profile = self
            .db
            .with(emulators::list)
            .await
            .unwrap()
            .into_iter()
            .find(|p| p.name == EMU)
            .unwrap();
        let mut target = SyncTarget::from_profile(&profile);
        target.layouts = vec![(SyncCategory::Saves, Layout::parse(template).unwrap())];
        target
    }

    async fn sync_target(&self, target: SyncTarget) -> SyncSummary {
        self.engine
            .sync_target(
                &target,
                SyncDirection::Bidirectional,
                "test",
                None,
                Some(&self.device_id),
                5,
            )
            .await
            .unwrap()
    }

    async fn pending_ops(&self) -> i64 {
        self.db.with(crate::storage::queue::count).await.unwrap()
    }

    async fn manifest_len(&self) -> usize {
        self.db.with(manifest::list_all).await.unwrap().len()
    }

    async fn has_conflict(&self) -> bool {
        self.db
            .with(|conn| conflicts::has_for_emulator(conn, EMU))
            .await
            .unwrap()
    }

    /// Procura `name` recursivamente na pasta de backups.
    fn backup_of(&self, name: &str) -> Option<Vec<u8>> {
        fn walk(dir: &std::path::Path, name: &str) -> Option<PathBuf> {
            for entry in std::fs::read_dir(dir).ok()? {
                let path = entry.ok()?.path();
                if path.is_dir() {
                    if let Some(found) = walk(&path, name) {
                        return Some(found);
                    }
                } else if path.file_name().is_some_and(|n| n == name) {
                    return Some(path);
                }
            }
            None
        }
        walk(&self.backups_dir, name).map(|p| std::fs::read(p).unwrap())
    }
}

/// A freshly added emulator has empty or not yet created save folders: the
/// remote saves come down and the remote keeps every file.
#[tokio::test]
async fn first_sync_of_an_empty_folder_downloads_and_deletes_nothing() {
    for create_folder in [true, false] {
        let h = Harness::new().await;
        if !create_folder {
            std::fs::remove_dir(&h.saves_dir).unwrap();
        }
        h.seed_remote("game.srm", b"remote", T, None);
        h.seed_remote("core/other.srm", b"nested", T, None);

        let summary = h.sync().await;

        assert_eq!((summary.downloaded, summary.uploaded), (2, 0));
        assert_eq!(h.read_local("game.srm"), b"remote");
        assert_eq!(h.read_local("core/other.srm"), b"nested");
        assert_eq!(h.remote_content("game.srm"), Some(b"remote".to_vec()));
        assert_eq!(h.remote_content("core/other.srm"), Some(b"nested".to_vec()));
    }
}

/// Primeiro sync com arquivos dos dois lados: o só-local sobe, o só-remoto
/// desce e o que existe nos dois lados com mtimes divergentes é baixado COM
/// backup do local (Drive vence).
#[tokio::test]
async fn primeiro_sync_mescla_local_e_drive_com_backup() {
    let h = Harness::new().await;
    h.write_local("a.bin", b"local-a", T);
    h.seed_remote("b.bin", b"drive-b", T, None);
    h.write_local("c.bin", b"local-c", T);
    h.seed_remote("c.bin", b"drive-c", T + S10, None);

    let summary = h.sync().await;

    assert_eq!(summary.uploaded, 1, "a.bin sobe");
    assert_eq!(summary.downloaded, 2, "b.bin e c.bin descem");
    assert_eq!(summary.backed_up, 1, "c.bin gera backup antes de descer");
    assert_eq!(summary.conflicts, 0);
    assert_eq!(summary.failed, 0);

    assert_eq!(h.remote_content("a.bin").unwrap(), b"local-a");
    assert_eq!(h.read_local("b.bin"), b"drive-b");
    assert_eq!(
        h.read_local("c.bin"),
        b"drive-c",
        "Drive vence no primeiro sync"
    );
    assert_eq!(h.backup_of("c.bin").unwrap(), b"local-c");

    assert_eq!(h.manifest_len().await, 3);
    // Snapshot de auditoria publicado na raiz Slot2Sync/.
    assert!(h.drive.root_file(REMOTE_MANIFEST_FILE).is_some());
}

/// Primeiro sync de um arquivo divergente publicado por OUTRO dispositivo:
/// ninguém vence sozinho — vira conflito.
#[tokio::test]
async fn primeiro_sync_divergente_de_outro_dispositivo_vira_conflito() {
    let h = Harness::new().await;
    h.write_local("save.bin", b"deste-pc", T);
    h.seed_remote(
        "save.bin",
        b"do-outro-pc",
        T + S10,
        Some("outro-dispositivo"),
    );
    assert_ne!(h.device_id, "outro-dispositivo");

    let summary = h.sync().await;

    assert_eq!(summary.conflicts, 1);
    assert_eq!(summary.downloaded, 0, "nada é sobrescrito num conflito");
    assert_eq!(summary.uploaded, 0);
    assert!(h.has_conflict().await);
    assert_eq!(h.read_local("save.bin"), b"deste-pc");
    assert_eq!(h.remote_content("save.bin").unwrap(), b"do-outro-pc");
}

/// Mudança dos dois lados desde o último sync: conflito, emulador bloqueado até
/// a resolução; resolver mantendo o local envia a versão local e desbloqueia.
#[tokio::test]
async fn conflito_bloqueia_emulador_e_resolucao_desbloqueia() {
    let h = Harness::new().await;
    h.write_local("save.bin", b"v1", T);
    let first = h.sync().await;
    assert_eq!(first.uploaded, 1);

    // Cada lado muda de forma independente após o sync.
    h.write_local("save.bin", b"v2-local", T + S10);
    h.drive.overwrite_as_device(
        EMU,
        SyncCategory::Saves,
        "save.bin",
        b"v2-drive",
        T + 2 * S10,
        "outro-dispositivo",
    );

    let second = h.sync().await;
    assert_eq!(second.conflicts, 1);
    assert!(h.has_conflict().await);

    // Bloqueado: nova mudança local não sincroniza enquanto o conflito viver.
    h.write_local("save.bin", b"v3-local", T + 3 * S10);
    let blocked = h.sync().await;
    assert_eq!(blocked.uploaded + blocked.downloaded + blocked.conflicts, 0);
    assert_eq!(h.remote_content("save.bin").unwrap(), b"v2-drive");

    // Resolução mantendo o local: sobe a versão local vigente e desbloqueia.
    h.engine
        .resolve_conflict(
            EMU,
            SyncCategory::Saves,
            "save.bin",
            ConflictResolution::Local,
        )
        .await
        .unwrap();
    assert!(!h.has_conflict().await);
    assert_eq!(h.remote_content("save.bin").unwrap(), b"v3-local");

    // Desbloqueado e convergido: próximo sync não move nada.
    let after = h.sync().await;
    assert_eq!(after.uploaded + after.downloaded + after.conflicts, 0);
}

/// Mesmo mtime com conteúdo diferente passa despercebido: o diff é por
/// timestamp — detectar isso exige hash, ainda não implementado.
/// Este teste DOCUMENTA a limitação atual; quando o hash entrar, ele deve
/// passar a falhar e ser invertido.
#[tokio::test]
async fn progresso_emite_retrato_final_com_completed_igual_a_total() {
    let h = Harness::new().await;
    h.write_local("a.bin", b"1", T);
    h.write_local("b.bin", b"2", T);
    h.write_local("c.bin", b"3", T);

    let mut events = h.subscribe();
    h.sync().await;

    let mut last = None;
    while let Ok(event) = events.try_recv() {
        if let AppEvent::SyncProgress(p) = event {
            last = Some(p);
        }
    }

    let last = last.expect("deveria ter publicado ao menos um retrato de progresso");
    assert_eq!(last.total, 3);
    assert_eq!(
        last.completed, last.total,
        "o retrato final precisa fechar em completed == total"
    );
}

#[tokio::test]
async fn erro_de_sync_entra_no_historico_e_clear_errors_esvazia() {
    let h = Harness::new().await;
    assert!(h.engine.recent_errors().is_empty());

    // Raiz do emulador desaparece (drive removível desconectado) — falha
    // dura, específica deste emulador, propagada por `sync_target`.
    let root = h.saves_dir.parent().unwrap();
    std::fs::remove_dir_all(root).unwrap();

    h.sync().await;

    let errors = h.engine.recent_errors();
    assert_eq!(errors.len(), 1);
    assert_eq!(errors[0].emulator.as_deref(), Some(EMU));

    h.engine.clear_errors();
    assert!(h.engine.recent_errors().is_empty());
}

#[tokio::test]
async fn sync_state_comeca_e_termina_ocioso() {
    let h = Harness::new().await;
    assert_eq!(h.engine.current_sync_state(), (SyncState::Idle, None));

    h.write_local("save.bin", b"conteudo", T);
    h.sync().await;

    assert_eq!(
        h.engine.current_sync_state(),
        (SyncState::Idle, None),
        "sync termina sempre voltando a Idle, mesmo com transferência real"
    );
}

#[tokio::test]
async fn sync_state_emite_transicao_para_conflict() {
    let h = Harness::new().await;
    h.write_local("save.bin", b"v1", T);
    h.sync().await;

    // Ambos os lados mudam desde a âncora → conflito.
    h.write_local("save.bin", b"v2-local", T + S10);
    h.drive.overwrite_as_device(
        EMU,
        SyncCategory::Saves,
        "save.bin",
        b"v2-drive",
        T + 2 * S10,
        "dev-B",
    );

    let mut events = h.subscribe();
    let summary = h.sync().await;

    let mut seen_conflict = false;
    while let Ok(event) = events.try_recv() {
        if let AppEvent::SyncStateChanged(p) = event {
            seen_conflict |= p.to == "conflict";
        }
    }

    assert_eq!(summary.conflicts, 1);
    assert!(
        seen_conflict,
        "deveria ter publicado SyncStateChanged com to=conflict"
    );
    // O sync sempre volta a Idle ao final da leva, mesmo após um conflito.
    assert_eq!(h.engine.current_sync_state(), (SyncState::Idle, None));
}

#[tokio::test]
async fn mtime_igual_com_conteudo_diferente_passa_despercebido() {
    let h = Harness::new().await;
    h.write_local("save.bin", b"conteudo-A", T);
    h.seed_remote("save.bin", b"conteudo-B", T, None);

    let summary = h.sync().await;

    assert_eq!(summary.uploaded + summary.downloaded + summary.conflicts, 0);
    assert_eq!(
        summary.skipped, 1,
        "mtimes iguais → tratado como sem mudança"
    );
    assert_eq!(
        h.read_local("save.bin"),
        b"conteudo-A",
        "conteúdos seguem divergentes"
    );
    assert_eq!(h.remote_content("save.bin").unwrap(), b"conteudo-B");
}

#[tokio::test]
async fn a_fila_do_sync_esvazia_ao_fim_da_rodada() {
    let h = Harness::new().await;
    h.write_local("a.sav", b"a", T);
    h.write_local("b.sav", b"b", T);

    assert_eq!(h.engine.queue().snapshot(), SyncQueueSnapshot::default());
    h.sync().await;

    assert_eq!(
        h.engine.queue().snapshot(),
        SyncQueueSnapshot::default(),
        "a fila não pode sobreviver à rodada"
    );
    assert!(!h.engine.queue().bring_to_front(EMU, "a.sav"));
}

/// Coleção grande de arquivos novos sobe em UM batch; o caminho
/// per-file fica só para o snapshot do manifest.
#[tokio::test]
async fn batch_upload_agrupa_arquivos_novos() {
    let h = Harness::new().await;
    for i in 0..REMOTE_BATCH_MIN_OPS {
        h.write_local(
            &format!("jogo/save-{i:02}.bin"),
            format!("dado-{i}").as_bytes(),
            T,
        );
    }

    let summary = h.sync().await;

    assert_eq!(summary.uploaded as usize, REMOTE_BATCH_MIN_OPS);
    assert_eq!(summary.failed, 0);
    assert_eq!(
        h.drive
            .batch_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    // Único upload per-file é o sync_manifest.json de auditoria.
    assert_eq!(
        h.drive
            .upload_new_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    assert_eq!(h.manifest_len().await, REMOTE_BATCH_MIN_OPS);
    assert_eq!(h.remote_content("jogo/save-00.bin").unwrap(), b"dado-0");
}

/// Batch falhou (rede/parse): os mesmos arquivos caem para o caminho per-file
/// e o sync ainda conclui todos os uploads.
#[tokio::test]
async fn fallback_per_file_quando_batch_falha() {
    let h = Harness::new().await;
    h.drive.set_fail_next_batch();
    for i in 0..REMOTE_BATCH_MIN_OPS {
        h.write_local(
            &format!("jogo/save-{i:02}.bin"),
            format!("dado-{i}").as_bytes(),
            T,
        );
    }

    let summary = h.sync().await;

    assert_eq!(summary.uploaded as usize, REMOTE_BATCH_MIN_OPS);
    assert_eq!(summary.failed, 0);
    assert_eq!(
        h.drive
            .batch_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        1
    );
    // Todos per-file + o snapshot do manifest.
    assert_eq!(
        h.drive
            .upload_new_calls
            .load(std::sync::atomic::Ordering::SeqCst) as usize,
        REMOTE_BATCH_MIN_OPS + 1
    );
}

/// Resolver conflito mantendo o Drive: faz backup do local vigente antes de
/// sobrescrever, baixa a versão remota e desbloqueia o emulador.
#[tokio::test]
async fn resolucao_mantendo_drive_baixa_com_backup() {
    let h = Harness::new().await;
    h.write_local("save.bin", b"v1", T);
    h.sync().await;

    h.write_local("save.bin", b"v2-local", T + S10);
    h.drive.overwrite_as_device(
        EMU,
        SyncCategory::Saves,
        "save.bin",
        b"v2-drive",
        T + 2 * S10,
        "outro-dispositivo",
    );
    let conflicted = h.sync().await;
    assert_eq!(conflicted.conflicts, 1);

    h.engine
        .resolve_conflict(
            EMU,
            SyncCategory::Saves,
            "save.bin",
            ConflictResolution::Remote,
        )
        .await
        .unwrap();

    assert!(!h.has_conflict().await);
    assert_eq!(
        h.read_local("save.bin"),
        b"v2-drive",
        "Drive escolhido vence"
    );
    assert_eq!(
        h.backup_of("save.bin").unwrap(),
        b"v2-local",
        "local vigente é preservado em backup antes de sobrescrever"
    );

    // Convergido: próximo sync não move nada.
    let after = h.sync().await;
    assert_eq!(after.uploaded + after.downloaded + after.conflicts, 0);
}

/// Falha retryable de download vira pendência na fila offline (`pending_ops`),
/// não erro fatal; o sync seguinte refaz a operação e limpa a pendência.
#[tokio::test]
async fn falha_de_download_vira_pendencia_e_proximo_sync_recupera() {
    let h = Harness::new().await;
    h.seed_remote("save.bin", b"drive-v1", T, None);

    h.drive.set_fail_downloads(true);
    let failed = h.sync().await;
    assert_eq!(failed.queued, 1, "falha retryable vira pendência");
    assert_eq!(failed.downloaded, 0);
    assert_eq!(failed.failed, 0, "não é erro fatal");
    assert_eq!(h.pending_ops().await, 1);

    h.drive.set_fail_downloads(false);

    // Backoff: com a janela de retentativa ainda no futuro, o sync pula o
    // arquivo em vez de retentar imediatamente.
    let deferred = h.sync().await;
    assert_eq!(deferred.downloaded, 0, "backoff adia a retentativa");
    assert_eq!(h.pending_ops().await, 1);

    // Janela vencida (simulada zerando o backoff): o sync seguinte recupera.
    h.db.with(|conn| crate::storage::queue::retry_now(conn, EMU, SyncCategory::Saves, "save.bin"))
        .await
        .unwrap();
    let recovered = h.sync().await;
    assert_eq!(recovered.downloaded, 1);
    assert_eq!(h.read_local("save.bin"), b"drive-v1");
    assert_eq!(h.pending_ops().await, 0, "sucesso limpa a pendência");
}

#[cfg(unix)]
#[tokio::test]
async fn download_lands_in_real_dir_when_saves_base_is_a_symlink() {
    let h = Harness::new().await;
    let real = h._tmp.path().join("flatpak-saves");
    std::fs::create_dir_all(&real).unwrap();
    std::fs::remove_dir(&h.saves_dir).unwrap();
    std::os::unix::fs::symlink(&real, &h.saves_dir).unwrap();
    h.write_local("top.srm", b"local-old", T);
    h.seed_remote("top.srm", b"drive-new", T + S10, None);
    h.seed_remote("new.srm", b"drive-only", T, None);

    let summary = h.sync().await;

    assert_eq!(summary.failed, 0);
    assert_eq!(summary.downloaded, 2);
    assert_eq!(h.pending_ops().await, 0);
    assert_eq!(std::fs::read(real.join("top.srm")).unwrap(), b"drive-new");
    assert_eq!(std::fs::read(real.join("new.srm")).unwrap(), b"drive-only");
    assert!(std::fs::symlink_metadata(&h.saves_dir)
        .unwrap()
        .file_type()
        .is_symlink());
}

/// Download comum (arquivo já sincronizado, Drive mudou) arquiva a versão
/// local vigente em `history/` antes de sobrescrever.
#[tokio::test]
async fn download_arquiva_versao_anterior_no_historico() {
    let h = Harness::new().await;
    h.write_local("save.bin", b"v1-local", T);
    h.sync().await; // sobe v1 e ancora o manifest

    // Outro lado publica v2 no Drive; o local ainda tem v1.
    h.drive.overwrite_as_device(
        EMU,
        SyncCategory::Saves,
        "save.bin",
        b"v2-drive",
        T + S10,
        "dev-B",
    );

    let summary = h.sync().await;

    assert_eq!(summary.downloaded, 1);
    assert_eq!(h.read_local("save.bin"), b"v2-drive");

    // A v1 local foi arquivada em <backups>/<emu>/history/... com carimbo.
    let history = h.backups_dir.join(EMU).join("history");
    assert!(history.is_dir(), "pasta history criada");
    let archived = h.backup_of("save.bin");
    assert!(
        archived.is_none(),
        "nome arquivado carrega o carimbo (não é o nome original)"
    );
    fn find_versioned(dir: &std::path::Path) -> Option<Vec<u8>> {
        for entry in std::fs::read_dir(dir).ok()? {
            let path = entry.ok()?.path();
            if path.is_dir() {
                if let Some(found) = find_versioned(&path) {
                    return Some(found);
                }
            } else if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with("save~"))
            {
                return Some(std::fs::read(path).unwrap());
            }
        }
        None
    }
    assert_eq!(find_versioned(&history).unwrap(), b"v1-local");
}

/// Arquivos que casam com os padrões de exclusão do emulador ficam fora do
/// sync nas duas direções. O Harness configura `*.tmp` no perfil.
#[tokio::test]
async fn padroes_de_exclusao_ignoram_arquivos_nas_duas_direcoes() {
    let h = Harness::new().await;
    h.write_local("save.bin", b"sobe", T);
    h.write_local("lixo.tmp", b"nao-sobe", T);
    h.seed_remote("outro.tmp", b"nao-desce", T, None);

    let summary = h.sync().await;

    assert_eq!(summary.uploaded, 1, "só o save.bin sobe");
    assert_eq!(summary.downloaded, 0, "o .tmp remoto não desce");
    assert!(h.remote_content("lixo.tmp").is_none());
    assert!(!h.saves_dir.join("outro.tmp").exists());
}

/// Renomear um arquivo local vira um rename no Drive: sem novo
/// upload, sem zumbi do nome antigo, manifest reancorado no nome novo.
#[tokio::test]
async fn renomeacao_local_vira_rename_no_drive_sem_retransferir() {
    let h = Harness::new().await;
    h.write_local("antigo.bin", b"conteudo-unico", T);
    h.sync().await; // sobe e ancora
    let uploads_before = h
        .drive
        .upload_new_calls
        .load(std::sync::atomic::Ordering::SeqCst);

    // Usuário renomeia localmente (mesmo conteúdo, nome novo).
    std::fs::rename(h.saves_dir.join("antigo.bin"), h.saves_dir.join("novo.bin")).unwrap();

    let summary = h.sync().await;

    assert_eq!(summary.renamed, 1, "rename detectado por hash");
    assert_eq!(summary.uploaded, 0, "nada retransferido");
    assert_eq!(summary.downloaded, 0, "órfão não é re-baixado");
    assert_eq!(
        h.drive
            .upload_new_calls
            .load(std::sync::atomic::Ordering::SeqCst),
        uploads_before,
        "nenhum upload novo"
    );
    assert!(
        h.remote_content("novo.bin").is_some(),
        "Drive tem o nome novo"
    );
    assert!(
        h.remote_content("antigo.bin").is_none(),
        "sem zumbi do nome antigo"
    );

    // Convergido: sync seguinte não move nada.
    let after = h.sync().await;
    assert_eq!(after.uploaded + after.downloaded + after.renamed, 0);
}

/// Conflito gera a cópia padronizada do lado local em `conflicts/`
/// (`nome.slot2sync-conflict-<carimbo>-<device>.ext`) e grava o caminho no
/// registro do conflito.
#[tokio::test]
async fn conflito_gera_copia_padronizada_do_lado_local() {
    let h = Harness::new().await;
    h.write_local("save.bin", b"v1", T);
    h.sync().await;

    // Ambos os lados mudam desde a âncora → conflito.
    h.write_local("save.bin", b"v2-local", T + S10);
    h.drive.overwrite_as_device(
        EMU,
        SyncCategory::Saves,
        "save.bin",
        b"v2-drive",
        T + 2 * S10,
        "dev-B",
    );

    let summary = h.sync().await;
    assert_eq!(summary.conflicts, 1);

    let conflicts = h.db.with(conflicts::list_all).await.unwrap();
    let backup_path = conflicts[0]
        .backup_path
        .clone()
        .expect("cópia de conflito registrada");
    assert!(backup_path.contains(".slot2sync-conflict-"));
    assert!(backup_path.contains(&h.device_id), "device id no nome");
    assert_eq!(
        std::fs::read(&backup_path).unwrap(),
        b"v2-local",
        "cópia preserva o lado local"
    );
}

/// Renomeação que também muda de subpasta move o arquivo no Drive
/// (addParents/removeParents), sem retransferir.
#[tokio::test]
async fn renomeacao_entre_subpastas_move_no_drive() {
    let h = Harness::new().await;
    h.write_local("GAME01/save.bin", b"conteudo-movido", T);
    h.sync().await;

    std::fs::create_dir_all(h.saves_dir.join("GAME02")).unwrap();
    std::fs::rename(
        h.saves_dir.join("GAME01/save.bin"),
        h.saves_dir.join("GAME02/save.bin"),
    )
    .unwrap();
    std::fs::remove_dir(h.saves_dir.join("GAME01")).unwrap();

    let summary = h.sync().await;

    assert_eq!(summary.renamed, 1);
    assert_eq!(summary.uploaded, 0);
    assert!(h.remote_content("GAME02/save.bin").is_some());
    assert!(h.remote_content("GAME01/save.bin").is_none());
}

/// O rastro de downloads recentes (anti-loop do watcher de filesystem) marca
/// os arquivos gravados pelo próprio sync e expira apenas por TTL.
#[tokio::test]
async fn download_marca_arquivo_no_rastro_anti_loop() {
    let h = Harness::new().await;
    h.seed_remote("save.bin", b"drive-v1", T, None);

    h.sync().await;

    let written = h.saves_dir.join("save.bin");
    assert!(h.engine.is_recent_download(&written));
    assert!(!h.engine.is_recent_download(&h.saves_dir.join("outro.bin")));
}

/// Sync só-upload (`LocalToDrive`, gatilho emulator-stop) não baixa nada;
/// o arquivo remoto pendente fica para o sync bidirecional seguinte.
#[tokio::test]
async fn direcao_local_to_drive_sobe_sem_baixar() {
    let h = Harness::new().await;
    h.write_local("local.bin", b"sobe", T);
    h.seed_remote("remoto.bin", b"nao-desce", T, None);

    let summary = h.sync_dir(SyncDirection::LocalToDrive).await;

    assert_eq!(summary.uploaded, 1);
    assert_eq!(summary.downloaded, 0);
    assert_eq!(summary.skipped, 1, "download reprimido conta como skipped");
    assert!(!h.saves_dir.join("remoto.bin").exists());
}

/// Sync só-download (`DriveToLocal`, gatilho emulator-start) não sobe nada;
/// a mudança local pendente fica para o sync bidirecional seguinte.
#[tokio::test]
async fn direcao_drive_to_local_baixa_sem_subir() {
    let h = Harness::new().await;
    h.write_local("local.bin", b"nao-sobe", T);
    h.seed_remote("remoto.bin", b"desce", T, None);

    let summary = h.sync_dir(SyncDirection::DriveToLocal).await;

    assert_eq!(summary.downloaded, 1);
    assert_eq!(summary.uploaded, 0);
    assert_eq!(summary.skipped, 1, "upload reprimido conta como skipped");
    assert!(
        h.remote_content("local.bin").is_none(),
        "nada foi enviado ao Drive"
    );
    assert_eq!(h.read_local("remoto.bin"), b"desce");
}

/// Sem provedor configurado (`set_remote_provider(None)`), `sync_all` falha
/// de forma limpa com um erro tipado — os gatilhos automáticos (startup/
/// watcher) sabem tratar isso sem crashar, só logam/pulam.
#[tokio::test]
async fn sync_sem_provedor_configurado_falha_limpo() {
    let h = Harness::new().await;
    h.engine.set_remote_provider(None);

    let err = h
        .engine
        .sync_all(SyncDirection::Bidirectional, "teste")
        .await
        .unwrap_err();
    let msg = err.to_string();
    assert!(
        matches!(err, crate::error::AppError::Auth(_)) && msg.contains("nenhum provedor"),
        "erro inesperado: {msg}"
    );
}

/// Trocar o provedor em runtime via `set_remote_provider` é efetivo
/// imediatamente — o sync seguinte já opera contra o novo provedor, sem
/// reiniciar o engine/app.
#[tokio::test]
async fn set_remote_provider_troca_o_provedor_ativo_sem_restart() {
    let h = Harness::new().await;
    h.seed_remote("a.bin", b"do-provedor-antigo", T, None);
    h.sync().await;
    assert_eq!(h.read_local("a.bin"), b"do-provedor-antigo");

    let novo_drive = Arc::new(MockDrive::new());
    novo_drive.seed_category_file(
        EMU,
        SyncCategory::Saves,
        "b.bin",
        b"do-provedor-novo",
        T,
        None,
    );
    h.engine
        .set_remote_provider(Some(novo_drive.clone() as Arc<dyn RemoteProvider>));

    let summary = h.sync().await;
    assert_eq!(summary.downloaded, 1, "baixa b.bin do provedor novo");
    assert_eq!(h.read_local("b.bin"), b"do-provedor-novo");
}

/// Cenário FAT32: o filesystem arredonda o mtime que o download carimbou, e o
/// scan seguinte vê um timestamp que não bate com a âncora do manifest.
///
/// Os dois testes abaixo isolam o efeito com uma entrada de manifest sem hash
/// (como as gravadas antes da migração v7), justamente o caso em que o
/// pré-filtro de hash do diff não entra para segurar o upload inútil.
async fn arredondamento_de_fat32(com_override: bool) -> SyncSummary {
    let h = Harness::new().await;
    h.seed_remote("save.bin", b"conteudo", T, None);
    h.sync().await;

    // O disco "arredondou": mesmo conteúdo, mtime deslocado para fora da
    // tolerância de ±2s do diff.
    let ondisk = T - S10;
    h.write_local("save.bin", b"conteudo", ondisk);
    h.db.with(|conn| {
        conn.execute("UPDATE sync_manifest SET file_hash = NULL", [])
            .map(|_| ())
            .map_err(Into::into)
    })
    .await
    .unwrap();

    if com_override {
        h.db.with(move |conn| {
            crate::storage::mtime_overrides::upsert(
                conn,
                EMU,
                SyncCategory::Saves,
                "save.bin",
                crate::storage::mtime_overrides::MtimeOverride {
                    ondisk_ms: ondisk,
                    virtual_ms: T,
                },
            )
        })
        .await
        .unwrap();
    }

    h.sync().await
}

/// Sem a camada de mtime virtual, o arredondamento do filesystem faz o arquivo
/// subir de novo sem ter mudado — é o desperdício que a tabela existe para
/// evitar.
#[tokio::test]
async fn sem_override_o_arredondamento_causa_upload_inutil() {
    let summary = arredondamento_de_fat32(false).await;
    assert_eq!(summary.uploaded, 1);
}

/// Com o override registrado, o diff enxerga o mtime lógico e conclui
/// corretamente que nada mudou.
#[tokio::test]
async fn override_de_mtime_evita_o_upload_causado_pelo_arredondamento() {
    let summary = arredondamento_de_fat32(true).await;
    assert_eq!(summary.uploaded, 0);
}

/// O override é uma âncora para UM estado do disco: quando o arquivo é
/// realmente editado, o mtime deixa de bater com `ondisk_ms`, o override é
/// descartado e a mudança sobe normalmente.
#[tokio::test]
async fn edicao_real_invalida_o_override_e_sobe() {
    let h = Harness::new().await;
    h.seed_remote("save.bin", b"conteudo", T, None);
    h.sync().await;

    let ondisk = T - S10;
    h.db.with(move |conn| {
        crate::storage::mtime_overrides::upsert(
            conn,
            EMU,
            SyncCategory::Saves,
            "save.bin",
            crate::storage::mtime_overrides::MtimeOverride {
                ondisk_ms: ondisk,
                virtual_ms: T,
            },
        )
    })
    .await
    .unwrap();

    // O emulador gravou de verdade: conteúdo novo e mtime que não é o
    // `ondisk_ms` anotado.
    h.write_local("save.bin", b"conteudo-novo", T + S10);
    let summary = h.sync().await;

    assert_eq!(summary.uploaded, 1);
    assert_eq!(h.remote_content("save.bin").unwrap(), b"conteudo-novo");

    let restantes =
        h.db.with(|conn| {
            crate::storage::mtime_overrides::list_for_category(conn, EMU, SyncCategory::Saves)
        })
        .await
        .unwrap();
    assert!(
        restantes.is_empty(),
        "override obsoleto deveria ter sido descartado"
    );
}

/// `LocalStorage` que imita a granularidade do FAT32: toda escrita com mtime
/// definido é arredondada para baixo, para o múltiplo de 2 segundos mais
/// próximo. Delega o resto ao [`DesktopStorage`].
///
/// Existe porque o `tempdir` dos testes fica num filesystem de granularidade
/// fina, onde o mtime pedido é exatamente o mtime gravado — e é justamente a
/// divergência entre os dois que faz o engine registrar um override.
struct RoundingStorage {
    inner: DesktopStorage,
}

/// Granularidade do FAT32 para mtime.
const FAT32_GRANULARITY_MS: i64 = 2_000;

fn round_down_to_fat32(mtime_ms: i64) -> i64 {
    mtime_ms - mtime_ms.rem_euclid(FAT32_GRANULARITY_MS)
}

#[async_trait::async_trait]
impl crate::sync::LocalStorage for RoundingStorage {
    async fn scan(
        &self,
        root: &std::path::Path,
        bases: &[PathBuf],
    ) -> crate::error::AppResult<Vec<crate::sync::diff::LocalFile>> {
        self.inner.scan(root, bases).await
    }

    fn join(&self, base: &FileLoc, rel_path: &str) -> FileLoc {
        self.inner.join(base, rel_path)
    }

    fn root_loc(&self, root: &std::path::Path) -> FileLoc {
        self.inner.root_loc(root)
    }

    fn loc_to_stored(&self, loc: &FileLoc) -> String {
        self.inner.loc_to_stored(loc)
    }

    fn loc_from_stored(&self, stored: &str) -> FileLoc {
        self.inner.loc_from_stored(stored)
    }

    async fn exists(&self, loc: &FileLoc) -> bool {
        self.inner.exists(loc).await
    }

    async fn mtime_ms(&self, loc: &FileLoc) -> crate::error::AppResult<i64> {
        self.inner.mtime_ms(loc).await
    }

    async fn read(&self, loc: &FileLoc) -> crate::error::AppResult<Vec<u8>> {
        self.inner.read(loc).await
    }

    async fn write_atomic(
        &self,
        dest: &FileLoc,
        bytes: &[u8],
        mtime_ms: Option<i64>,
    ) -> crate::error::AppResult<()> {
        self.inner
            .write_atomic(dest, bytes, mtime_ms.map(round_down_to_fat32))
            .await
    }

    async fn copy_to(&self, src: &FileLoc, dest: &FileLoc) -> crate::error::AppResult<()> {
        self.inner.copy_to(src, dest).await
    }

    async fn is_valid_root(&self, loc: &FileLoc) -> bool {
        self.inner.is_valid_root(loc).await
    }

    async fn subdir_exists(&self, root: &FileLoc, rel: &str) -> bool {
        self.inner.subdir_exists(root, rel).await
    }

    async fn resolve_base(&self, loc: &FileLoc) -> FileLoc {
        self.inner.resolve_base(loc).await
    }
}

/// Num filesystem que arredonda, o download registra o override sozinho: o
/// mtime pedido (vindo do provedor) e o gravado no disco divergem, e é esse
/// par que fica anotado.
#[tokio::test]
async fn download_em_filesystem_que_arredonda_registra_o_override() {
    let h = Harness::with_storage(Arc::new(RoundingStorage {
        inner: DesktopStorage,
    }))
    .await;
    // Mtime que NÃO cai numa fronteira de 2s, para o arredondamento morder.
    let remoto_ms = T + 1_234;
    h.seed_remote("save.bin", b"conteudo", remoto_ms, None);

    h.sync().await;

    let overrides =
        h.db.with(|conn| {
            crate::storage::mtime_overrides::list_for_category(conn, EMU, SyncCategory::Saves)
        })
        .await
        .unwrap();

    let anotado = overrides
        .get("save.bin")
        .expect("o download deveria ter registrado o override");
    assert_eq!(
        anotado.virtual_ms, remoto_ms,
        "o mtime lógico é o do provedor"
    );
    assert_eq!(
        anotado.ondisk_ms,
        round_down_to_fat32(remoto_ms),
        "o mtime anotado é o que o filesystem de fato gravou"
    );
}

/// Fecha o ciclo: gravado o override pelo download, o sync seguinte não sobe
/// nada — sem ele, o mtime arredondado faria o arquivo parecer modificado.
#[tokio::test]
async fn segundo_sync_apos_download_arredondado_nao_sobe_nada() {
    let h = Harness::with_storage(Arc::new(RoundingStorage {
        inner: DesktopStorage,
    }))
    .await;
    h.seed_remote("save.bin", b"conteudo", T + 1_234, None);
    h.sync().await;

    let segundo = h.sync().await;

    assert_eq!(segundo.uploaded, 0, "nada mudou; nada deveria subir");
    assert_eq!(segundo.downloaded, 0);
}

/// Num filesystem de granularidade fina o mtime pedido é o gravado, então não
/// há nada a compensar e nenhuma linha é criada.
#[tokio::test]
async fn download_em_filesystem_preciso_nao_registra_override() {
    let h = Harness::new().await;
    h.seed_remote("save.bin", b"conteudo", T + 1_234, None);

    h.sync().await;

    let overrides =
        h.db.with(|conn| {
            crate::storage::mtime_overrides::list_for_category(conn, EMU, SyncCategory::Saves)
        })
        .await
        .unwrap();
    assert!(
        overrides.is_empty(),
        "sem divergência de mtime, não há override a registrar"
    );
}

/// Mirrors Android SAF, which cannot set `lastModified`: every write lands with
/// the current time, whatever mtime the engine asked for.
struct MtimeIgnoringStorage {
    inner: DesktopStorage,
}

#[async_trait::async_trait]
impl crate::sync::LocalStorage for MtimeIgnoringStorage {
    async fn scan(
        &self,
        root: &std::path::Path,
        bases: &[PathBuf],
    ) -> crate::error::AppResult<Vec<crate::sync::diff::LocalFile>> {
        self.inner.scan(root, bases).await
    }

    fn join(&self, base: &FileLoc, rel_path: &str) -> FileLoc {
        self.inner.join(base, rel_path)
    }

    fn root_loc(&self, root: &std::path::Path) -> FileLoc {
        self.inner.root_loc(root)
    }

    fn loc_to_stored(&self, loc: &FileLoc) -> String {
        self.inner.loc_to_stored(loc)
    }

    fn loc_from_stored(&self, stored: &str) -> FileLoc {
        self.inner.loc_from_stored(stored)
    }

    async fn exists(&self, loc: &FileLoc) -> bool {
        self.inner.exists(loc).await
    }

    async fn mtime_ms(&self, loc: &FileLoc) -> crate::error::AppResult<i64> {
        self.inner.mtime_ms(loc).await
    }

    async fn read(&self, loc: &FileLoc) -> crate::error::AppResult<Vec<u8>> {
        self.inner.read(loc).await
    }

    async fn write_atomic(
        &self,
        dest: &FileLoc,
        bytes: &[u8],
        _mtime_ms: Option<i64>,
    ) -> crate::error::AppResult<()> {
        self.inner.write_atomic(dest, bytes, None).await
    }

    async fn copy_to(&self, src: &FileLoc, dest: &FileLoc) -> crate::error::AppResult<()> {
        self.inner.copy_to(src, dest).await
    }

    async fn is_valid_root(&self, loc: &FileLoc) -> bool {
        self.inner.is_valid_root(loc).await
    }

    async fn subdir_exists(&self, root: &FileLoc, rel: &str) -> bool {
        self.inner.subdir_exists(root, rel).await
    }

    async fn resolve_base(&self, loc: &FileLoc) -> FileLoc {
        self.inner.resolve_base(loc).await
    }
}

async fn mtime_ignoring_harness() -> Harness {
    Harness::with_storage(Arc::new(MtimeIgnoringStorage {
        inner: DesktopStorage,
    }))
    .await
}

#[tokio::test]
async fn download_on_mtime_ignoring_storage_is_not_seen_as_local_change() {
    let h = mtime_ignoring_harness().await;
    h.seed_remote("save.bin", b"content", T, None);
    h.sync().await;

    let second = h.sync().await;

    assert_eq!(second.uploaded, 0);
    assert_eq!(second.downloaded, 0);
    assert!(!h.has_conflict().await);
}

#[tokio::test]
async fn download_on_mtime_ignoring_storage_holds_without_hash_anchor() {
    let h = mtime_ignoring_harness().await;
    h.seed_remote("save.bin", b"content", T, None);
    h.sync().await;
    // Hashless manifest rows skip the diff's hash pre-filter, isolating the
    // mtime override as the only thing preventing a re-upload.
    h.db.with(|conn| {
        conn.execute("UPDATE sync_manifest SET file_hash = NULL", [])
            .map(|_| ())
            .map_err(Into::into)
    })
    .await
    .unwrap();

    let second = h.sync().await;

    assert_eq!(second.uploaded, 0);
    assert_eq!(second.downloaded, 0);
}

#[tokio::test]
async fn remote_update_after_download_on_mtime_ignoring_storage_is_no_conflict() {
    let h = mtime_ignoring_harness().await;
    h.seed_remote("save.bin", b"content", T, None);
    h.sync().await;
    h.drive.overwrite_as_device(
        EMU,
        SyncCategory::Saves,
        "save.bin",
        b"newer-remote",
        T + S10,
        "other-device",
    );

    let second = h.sync().await;

    assert_eq!(second.downloaded, 1);
    assert!(!h.has_conflict().await);
    assert_eq!(h.read_local("save.bin"), b"newer-remote");
}

#[tokio::test]
async fn local_edit_after_download_on_mtime_ignoring_storage_uploads() {
    let h = mtime_ignoring_harness().await;
    h.seed_remote("save.bin", b"content", T, None);
    h.sync().await;
    let edited_at = chrono::Utc::now().timestamp_millis() + S10;
    h.write_local("save.bin", b"edited-on-phone", edited_at);

    let second = h.sync().await;

    assert_eq!(second.uploaded, 1);
    assert!(!h.has_conflict().await);
    assert_eq!(h.remote_content("save.bin").unwrap(), b"edited-on-phone");
}

#[tokio::test]
async fn remote_entries_with_invalid_paths_are_skipped_and_the_rest_syncs() {
    let h = Harness::new().await;
    h.seed_remote("ok.bin", b"valid", T, None);
    for bad in [
        "../escaped.bin",
        "../../escaped2.bin",
        "a/../b.bin",
        r"C:\x.bin",
        "CON.sav",
        "a:b.sav",
    ] {
        h.seed_remote(bad, b"skipped", T, None);
    }

    let summary = h.sync().await;

    assert_eq!(summary.downloaded, 1);
    assert_eq!(summary.failed, 0);
    assert_eq!(h.pending_ops().await, 0);
    assert_eq!(h.read_local("ok.bin"), b"valid");
    let root = h.saves_dir.parent().unwrap();
    for escaped in [
        root.join("escaped.bin"),
        h._tmp.path().join("escaped2.bin"),
        h.saves_dir.join("b.bin"),
        h.saves_dir.join("a").join("b.bin"),
    ] {
        assert!(!escaped.exists(), "{escaped:?}");
    }
    let local: Vec<_> = std::fs::read_dir(&h.saves_dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(local, vec![std::ffi::OsString::from("ok.bin")]);
}

/// Desligamento sinalizado antes do sync: nenhum emulador chega a ser
/// escaneado e nada é transferido. Sair do app não deixa trabalho pela metade.
#[tokio::test]
async fn cancelamento_antes_do_sync_nao_transfere_nada() {
    let h = Harness::new().await;
    h.write_local("sobe.bin", b"conteudo", T);
    h.seed_remote("desce.bin", b"conteudo", T, None);

    h.engine.cancel_token().cancel();
    let summary = h.sync().await;

    assert_eq!(summary.uploaded, 0);
    assert_eq!(summary.downloaded, 0);
    assert!(
        h.remote_content("sobe.bin").is_none(),
        "nada subiu depois do cancelamento"
    );
    assert!(!h.saves_dir.join("desce.bin").exists());
}

/// Cancelamento no meio do plano: o primeiro download dispara o cancelamento
/// e as operações que ainda não começaram são abandonadas em vez de
/// interrompidas no meio de uma transferência.
#[tokio::test]
async fn cancelamento_durante_o_sync_abandona_as_ops_restantes() {
    let h = Harness::new().await;
    for i in 0..30 {
        h.seed_remote(&format!("save-{i:02}.bin"), b"conteudo", T, None);
    }
    let token = h.engine.cancel_token();
    h.drive.set_on_download(move || token.cancel());

    let summary = h.sync().await;

    assert!(
        summary.cancelled > 0,
        "alguma op deveria ter sido abandonada; summary = {summary:?}"
    );
    assert_eq!(
        summary.downloaded + summary.cancelled,
        30,
        "toda op ou foi executada ou foi abandonada, nunca as duas"
    );
}

/// Sem cancelamento, `cancelled` fica zerado — o campo novo não contamina o
/// caminho normal.
#[tokio::test]
async fn sync_normal_nao_marca_operacoes_como_canceladas() {
    let h = Harness::new().await;
    h.write_local("sobe.bin", b"conteudo", T);

    let summary = h.sync().await;

    assert_eq!(summary.cancelled, 0);
    assert_eq!(summary.uploaded, 1);
}

/// O cancelamento chega ao frontend pelo barramento, e antes da conclusão: a
/// UI precisa distinguir "terminou" de "foi interrompido pela saída do app".
#[tokio::test]
async fn cancelamento_publica_sync_cancelled_antes_de_completed() {
    let h = Harness::new().await;
    h.write_local("sobe.bin", b"conteudo", T);

    let mut events = h.subscribe();
    h.engine.cancel_token().cancel();
    h.sync().await;

    let ordem: Vec<&str> = std::iter::from_fn(|| events.try_recv().ok())
        .filter_map(|e| match e {
            AppEvent::SyncCancelled(_) => Some("cancelled"),
            AppEvent::SyncCompleted(_) => Some("completed"),
            _ => None,
        })
        .collect();

    assert_eq!(
        ordem,
        vec!["cancelled", "completed"],
        "o cancelamento precisa chegar antes da conclusão"
    );
}

/// Sync normal não publica cancelamento — só a conclusão.
#[tokio::test]
async fn sync_normal_nao_publica_sync_cancelled() {
    let h = Harness::new().await;
    h.write_local("sobe.bin", b"conteudo", T);

    let mut events = h.subscribe();
    h.sync().await;

    let cancelados = std::iter::from_fn(|| events.try_recv().ok())
        .filter(|e| matches!(e, AppEvent::SyncCancelled(_)))
        .count();
    assert_eq!(cancelados, 0);
}

/// Liga as notificações no nível pedido — os demais cenários rodam com
/// `None`, então as três funções `notify_*` do engine nunca disparariam.
async fn set_notif(h: &Harness, level: NotificationLevel) {
    h.db.with(move |conn| settings::set_notification_level(conn, level))
        .await
        .unwrap();
}

/// Coleta os títulos das notificações publicadas no barramento.
fn notification_titles(rx: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> Vec<String> {
    let mut out = Vec::new();
    while let Ok(event) = rx.try_recv() {
        if let AppEvent::Notify(n) = event {
            out.push(n.title);
        }
    }
    out
}

/// Sync com transferência e nível `All` pede a notificação de conclusão. Ela
/// vira um evento no barramento em vez de uma chamada direta ao plugin do SO,
/// que é o que torna este caminho testável sem runtime do Tauri.
#[tokio::test]
async fn sync_com_transferencia_publica_notificacao_de_conclusao() {
    let h = Harness::new().await;
    set_notif(&h, NotificationLevel::All).await;
    h.write_local("save.bin", b"conteudo", T);

    let mut events = h.subscribe();
    let summary = h.sync().await;

    assert_eq!(summary.uploaded, 1);
    let titles = notification_titles(&mut events);
    assert!(
        titles.iter().any(|t| t.contains("sync finished")),
        "esperava a notificação de conclusão; recebi {titles:?}"
    );
}

/// Arquivo já idêntico nos dois lados no primeiro sync: nada a transferir, mas
/// o manifest precisa ganhar a âncora mesmo assim — sem ela o resumo do
/// emulador conta o arquivo como fora de dia para sempre.
#[tokio::test]
async fn sync_sem_transferencia_ancora_arquivos_ja_identicos() {
    let h = Harness::new().await;
    h.write_local("save.bin", b"igual", T);
    h.seed_remote("save.bin", b"igual", T, None);

    let summary = h.sync().await;

    assert_eq!(summary.uploaded, 0);
    assert_eq!(summary.downloaded, 0);
    assert_eq!(summary.skipped, 1);
    assert_eq!(h.manifest_len().await, 1);

    let entry =
        h.db.with(|conn| manifest::list_for_emulator(conn, EMU))
            .await
            .unwrap()
            .remove(0);
    assert_eq!(entry.rel_path, "save.bin");
    assert_eq!(entry.local_mtime_ms, Some(T));
    assert_eq!(entry.remote_mtime_ms, Some(T));
    assert!(entry.remote_file_id.is_some());
}

/// Sync que não transferiu nada não notifica — senão todo gatilho automático
/// ocioso viraria um "sync concluído" na bandeja.
#[tokio::test]
async fn sync_sem_transferencia_nao_publica_notificacao() {
    let h = Harness::new().await;
    set_notif(&h, NotificationLevel::All).await;

    let mut events = h.subscribe();
    h.sync().await;

    assert!(notification_titles(&mut events).is_empty());
}

/// Conflito notifica já no nível `ErrorsOnly` — é o caso em que o emulador
/// fica bloqueado esperando o usuário, então ele precisa saber.
#[tokio::test]
async fn conflito_publica_notificacao_no_nivel_de_erros() {
    let h = Harness::new().await;
    set_notif(&h, NotificationLevel::ErrorsOnly).await;
    h.write_local("save.bin", b"v1", T);
    h.sync().await;

    // Ambos os lados mudam desde a âncora → conflito.
    h.write_local("save.bin", b"v2-local", T + S10);
    h.drive.overwrite_as_device(
        EMU,
        SyncCategory::Saves,
        "save.bin",
        b"v2-drive",
        T + 2 * S10,
        "dev-B",
    );

    let mut events = h.subscribe();
    let summary = h.sync().await;

    assert_eq!(summary.conflicts, 1);
    let titles = notification_titles(&mut events);
    assert!(
        titles.iter().any(|t| t.contains("conflicts")),
        "esperava a notificação de conflito; recebi {titles:?}"
    );
}

/// Com as notificações desligadas, nem o conflito publica — o gating é de
/// quem produz, não de quem consome.
#[tokio::test]
async fn nivel_none_nao_publica_nem_notificacao_de_conflito() {
    let h = Harness::new().await;
    set_notif(&h, NotificationLevel::None).await;
    h.write_local("save.bin", b"v1", T);
    h.sync().await;

    // Ambos os lados mudam desde a âncora → conflito.
    h.write_local("save.bin", b"v2-local", T + S10);
    h.drive.overwrite_as_device(
        EMU,
        SyncCategory::Saves,
        "save.bin",
        b"v2-drive",
        T + 2 * S10,
        "dev-B",
    );

    let mut events = h.subscribe();
    let summary = h.sync().await;

    assert_eq!(summary.conflicts, 1);
    assert!(notification_titles(&mut events).is_empty());
}

/// Falha dura no sync de um emulador (aqui, a raiz sumiu — pendrive removido,
/// pasta de rede fora do ar) notifica no nível de erros. É o caso que mais
/// precisa da notificação: o gatilho costuma ser automático e a janela, oculta.
#[tokio::test]
async fn falha_de_sync_publica_notificacao_de_erro() {
    let h = Harness::new().await;
    set_notif(&h, NotificationLevel::ErrorsOnly).await;
    // Remove a raiz inteira do emulador: o scan falha com FolderNotMounted.
    std::fs::remove_dir_all(h.saves_dir.parent().unwrap()).unwrap();

    let mut events = h.subscribe();
    let summary = h.sync().await;

    assert_eq!(summary.failed, 1);
    let titles = notification_titles(&mut events);
    assert!(
        titles.iter().any(|t| t.contains("failed")),
        "esperava a notificação de erro; recebi {titles:?}"
    );
}

#[tokio::test]
async fn grouped_local_file_syncs_under_its_canonical_path() {
    let h = Harness::new().await;
    h.write_local("Snes9x/Chrono Trigger.srm", b"sram", T);

    let summary = h.sync_with_layout("{core}/{name}").await;

    assert_eq!(summary.uploaded, 1);
    assert_eq!(
        h.remote_content("Chrono Trigger.srm").as_deref(),
        Some(&b"sram"[..])
    );
    assert!(h.remote_content("Snes9x/Chrono Trigger.srm").is_none());
    let keys: Vec<String> =
        h.db.with(manifest::list_all)
            .await
            .unwrap()
            .into_iter()
            .map(|e| e.rel_path)
            .collect();
    assert_eq!(keys, ["Chrono Trigger.srm"]);

    let second = h.sync_with_layout("{core}/{name}").await;
    assert_eq!((second.uploaded, second.downloaded), (0, 0));
}

#[tokio::test]
async fn local_collision_blocks_the_canonical_path_in_both_directions() {
    let h = Harness::new().await;
    h.write_local("Gambatte/Tetris.srm", b"gb", T);
    h.write_local("FCEUmm/Tetris.srm", b"nes", T + S10);
    h.seed_remote("Tetris.srm", b"remote", T + 2 * S10, Some("other-device"));

    let summary = h.sync_with_layout("{core}/{name}").await;

    assert_eq!((summary.uploaded, summary.downloaded), (0, 0));
    assert_eq!(
        h.remote_content("Tetris.srm").as_deref(),
        Some(&b"remote"[..])
    );
    assert_eq!(h.read_local("Gambatte/Tetris.srm"), b"gb");
    assert_eq!(h.read_local("FCEUmm/Tetris.srm"), b"nes");
    assert!(!h.saves_dir.join("Tetris.srm").exists());
    assert!(h
        .engine
        .recent_errors()
        .iter()
        .any(|e| e.message.contains("Tetris.srm") && e.emulator.as_deref() == Some(EMU)));
}

#[tokio::test]
async fn exclusions_match_the_canonical_path() {
    let h = Harness::new().await;
    h.write_local("Gambatte/Tetris.srm", b"gb", T);
    h.write_local("FCEUmm/Tetris.srm", b"nes", T);
    h.write_local("Snes9x/Chrono Trigger.srm", b"sram", T);
    let mut target = h.layout_target("{core}/{name}").await;
    target.exclude_patterns = vec!["Tetris.srm".into()];

    let summary = h.sync_target(target).await;

    assert_eq!(summary.uploaded, 1);
    assert!(h.remote_content("Tetris.srm").is_none());
    assert!(h.engine.recent_errors().is_empty());
}

#[tokio::test]
async fn new_download_without_a_known_group_is_not_written_anywhere() {
    let h = Harness::new().await;
    h.seed_remote("Chrono Trigger.srm", b"sram", T, Some("other-device"));

    let summary = h.sync_with_layout("{core}/{name}").await;

    assert_eq!(summary.downloaded, 0);
    assert_eq!(summary.failed, 1);
    assert_eq!(std::fs::read_dir(&h.saves_dir).unwrap().count(), 0);
}

/// Turns each name into a pending conflict: synced once, then changed on both sides.
async fn make_conflicts(h: &Harness, names: &[&str]) -> Vec<conflicts::Conflict> {
    for name in names {
        h.write_local(name, b"v1", T);
    }
    h.sync().await;
    for name in names {
        h.write_local(name, format!("{name}-local").as_bytes(), T + S10);
        h.drive.overwrite_as_device(
            EMU,
            SyncCategory::Saves,
            name,
            format!("{name}-remote").as_bytes(),
            T + 2 * S10,
            "outro-dispositivo",
        );
    }
    h.sync().await;
    let all = h.db.with(conflicts::list_all).await.unwrap();
    names
        .iter()
        .map(|name| {
            all.iter()
                .find(|c| c.rel_path == *name)
                .cloned()
                .expect("both sides changed, so the sync records a conflict")
        })
        .collect()
}

fn choice(c: &conflicts::Conflict, keep: ConflictResolution) -> ConflictChoice {
    ConflictChoice {
        emulator: c.emulator.clone(),
        category: c.category,
        rel_path: c.rel_path.clone(),
        keep,
        local_mtime_ms: c.local_mtime_ms,
        remote_mtime_ms: c.remote_mtime_ms,
    }
}

fn outcomes(results: &[ConflictChoiceResult]) -> Vec<(&str, ResolveOutcome)> {
    results
        .iter()
        .map(|r| (r.rel_path.as_str(), r.outcome))
        .collect()
}

#[tokio::test]
async fn batch_resolution_applies_each_choice_and_unblocks() {
    let h = Harness::new().await;
    let [a, b] = <[_; 2]>::try_from(make_conflicts(&h, &["a.bin", "b.bin"]).await).unwrap();

    let results = h
        .engine
        .resolve_conflicts(vec![
            choice(&a, ConflictResolution::Remote),
            choice(&b, ConflictResolution::Local),
        ])
        .await;

    assert_eq!(
        outcomes(&results),
        vec![("a.bin", ResolveOutcome::Ok), ("b.bin", ResolveOutcome::Ok)]
    );
    assert!(!h.has_conflict().await);
    assert_eq!(h.read_local("a.bin"), b"a.bin-remote");
    assert_eq!(h.remote_content("b.bin").unwrap(), b"b.bin-local");

    let after = h.sync().await;
    assert_eq!(after.uploaded + after.downloaded + after.conflicts, 0);
}

#[tokio::test]
async fn batch_resolution_keeps_going_after_a_failed_item() {
    let h = Harness::new().await;
    let [a, b] = <[_; 2]>::try_from(make_conflicts(&h, &["a.bin", "b.bin"]).await).unwrap();
    std::fs::remove_file(h.saves_dir.join("a.bin")).unwrap();

    let results = h
        .engine
        .resolve_conflicts(vec![
            choice(&a, ConflictResolution::Local),
            choice(&b, ConflictResolution::Remote),
        ])
        .await;

    assert_eq!(
        outcomes(&results),
        vec![
            ("a.bin", ResolveOutcome::Failed),
            ("b.bin", ResolveOutcome::Ok)
        ]
    );
    assert!(results[0].error.is_some());
    assert!(results[1].error.is_none());
    let remaining = h.db.with(conflicts::list_all).await.unwrap();
    assert_eq!(remaining.len(), 1, "the failed conflict stays pending");
    assert_eq!(remaining[0].rel_path, "a.bin");
    assert_eq!(h.remote_content("a.bin").unwrap(), b"a.bin-remote");
}

#[tokio::test]
async fn batch_resolution_skips_conflicts_that_changed_since_listing() {
    let h = Harness::new().await;
    let [a] = <[_; 1]>::try_from(make_conflicts(&h, &["a.bin"]).await).unwrap();
    let mut stale = choice(&a, ConflictResolution::Local);
    stale.remote_mtime_ms -= 1;
    let mut gone = stale.clone();
    gone.rel_path = "missing.bin".into();
    gone.remote_mtime_ms = a.remote_mtime_ms;

    let results = h.engine.resolve_conflicts(vec![stale, gone]).await;

    assert_eq!(
        outcomes(&results),
        vec![
            ("a.bin", ResolveOutcome::Changed),
            ("missing.bin", ResolveOutcome::Changed)
        ]
    );
    assert!(
        h.has_conflict().await,
        "a changed conflict is left untouched"
    );
    assert_eq!(h.remote_content("a.bin").unwrap(), b"a.bin-remote");
    assert_eq!(h.read_local("a.bin"), b"a.bin-local");
}

#[tokio::test]
async fn batch_resolution_of_an_empty_list_does_nothing() {
    let h = Harness::new().await;
    let mut events = h.subscribe();

    let results = h.engine.resolve_conflicts(Vec::new()).await;

    assert!(results.is_empty());
    assert!(events.try_recv().is_err(), "no progress for an empty batch");
}

#[tokio::test]
async fn batch_resolution_reports_progress_per_item() {
    let h = Harness::new().await;
    let [a, b] = <[_; 2]>::try_from(make_conflicts(&h, &["a.bin", "b.bin"]).await).unwrap();
    let mut events = h.subscribe();

    h.engine
        .resolve_conflicts(vec![
            choice(&a, ConflictResolution::Remote),
            choice(&b, ConflictResolution::Remote),
        ])
        .await;

    let mut seen = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let AppEvent::ConflictResolveProgress(p) = event {
            seen.push((p.completed, p.total));
        }
    }
    assert_eq!(seen, vec![(0, 2), (1, 2), (2, 2)]);
}

#[tokio::test]
async fn keeping_local_backs_up_the_remote_version_before_uploading() {
    let h = Harness::new().await;
    let [a] = <[_; 1]>::try_from(make_conflicts(&h, &["save.bin"]).await).unwrap();

    let results = h
        .engine
        .resolve_conflicts(vec![choice(&a, ConflictResolution::Local)])
        .await;

    assert_eq!(outcomes(&results), vec![("save.bin", ResolveOutcome::Ok)]);
    assert_eq!(h.remote_content("save.bin").unwrap(), b"save.bin-local");
    assert_eq!(
        h.backup_of("save.bin").unwrap(),
        b"save.bin-remote",
        "the replaced remote version is kept as a backup"
    );
}

#[tokio::test]
async fn keeping_local_uploads_nothing_when_the_remote_backup_fails() {
    let h = Harness::new().await;
    let [a] = <[_; 1]>::try_from(make_conflicts(&h, &["save.bin"]).await).unwrap();
    h.drive.set_fail_downloads(true);

    let results = h
        .engine
        .resolve_conflicts(vec![choice(&a, ConflictResolution::Local)])
        .await;

    assert_eq!(
        outcomes(&results),
        vec![("save.bin", ResolveOutcome::Failed)]
    );
    assert_eq!(h.remote_content("save.bin").unwrap(), b"save.bin-remote");
    assert!(h.has_conflict().await);
}

fn drain_reauth_events(rx: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> (usize, usize) {
    let (mut notifications, mut statuses) = (0, 0);
    while let Ok(event) = rx.try_recv() {
        match event {
            AppEvent::Notify(_) => notifications += 1,
            AppEvent::AuthStatus(status) if status.needs_reauth => statuses += 1,
            _ => {}
        }
    }
    (notifications, statuses)
}

async fn harness_with_rejected_credentials() -> Harness {
    let h = Harness::new().await;
    h.db.with(|conn| settings::set_notification_level(conn, NotificationLevel::All))
        .await
        .unwrap();
    let mut second = h.db.with(emulators::list).await.unwrap().remove(0);
    second.name = "PCSX2".into();
    h.db.with(move |conn| emulators::upsert(conn, &second))
        .await
        .unwrap();
    h.drive.reject_credentials();
    h
}

#[tokio::test]
async fn rejected_credentials_stop_the_run_and_notify_once() {
    let h = harness_with_rejected_credentials().await;
    let mut rx = h.subscribe();

    let summary = h.sync().await;

    assert_eq!(summary.failed, 1);
    assert_eq!(h.drive.list_tree_calls.load(Ordering::SeqCst), 1);
    assert_eq!(drain_reauth_events(&mut rx), (1, 1));

    h.sync().await;
    assert_eq!(
        drain_reauth_events(&mut rx),
        (0, 1),
        "no second notification"
    );
}

#[tokio::test]
async fn reconnecting_allows_a_new_sign_in_notification() {
    let h = harness_with_rejected_credentials().await;
    h.sync().await;

    h.engine
        .set_remote_provider(Some(h.drive.clone() as Arc<dyn RemoteProvider>));
    let mut rx = h.subscribe();
    h.sync().await;

    assert_eq!(drain_reauth_events(&mut rx), (1, 1));
}

/// Drains the native notification requests published so far.
fn notifications(events: &mut tokio::sync::broadcast::Receiver<AppEvent>) -> Vec<String> {
    let mut sent = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let AppEvent::Notify(n) = event {
            sent.push(format!("{}\n{}", n.title, n.body));
        }
    }
    sent
}

impl Harness {
    async fn notify_errors_only(&self) {
        self.db
            .with(|conn| settings::set_notification_level(conn, NotificationLevel::ErrorsOnly))
            .await
            .unwrap();
    }

    /// An emulator whose folder is gone: it fails on every run.
    async fn add_broken_emulator(&self, name: &str) {
        let profile = EmulatorProfile {
            name: name.to_string(),
            root_path: self.saves_dir.join("unplugged").join(name),
            saves_paths: vec![PathBuf::from("saves")],
            config_paths: vec![],
            state_paths: vec![],
            exclude_patterns: vec![],
        };
        self.db
            .with(move |conn| emulators::upsert(conn, &profile))
            .await
            .unwrap();
    }
}

#[tokio::test]
async fn failures_of_several_emulators_share_one_notification() {
    let h = Harness::new().await;
    h.notify_errors_only().await;
    h.add_broken_emulator("DuckStation").await;
    h.add_broken_emulator("PCSX2").await;
    let mut events = h.subscribe();

    h.sync().await;

    let sent = notifications(&mut events);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains("DuckStation"), "{sent:?}");
    assert!(sent[0].contains("PCSX2"), "{sent:?}");
}

#[tokio::test]
async fn failure_notification_does_not_show_the_raw_error() {
    let h = Harness::new().await;
    h.notify_errors_only().await;
    h.add_broken_emulator("PCSX2").await;
    let mut events = h.subscribe();

    h.sync().await;

    let sent = notifications(&mut events);
    assert_eq!(sent.len(), 1, "{sent:?}");
    let raw = h.engine.recent_errors()[0].message.clone();
    assert!(!sent[0].contains(&raw), "{sent:?}");
}

#[tokio::test]
async fn repeated_failure_notifies_again_only_on_manual_sync_or_after_recovery() {
    let h = Harness::new().await;
    h.notify_errors_only().await;
    let root = h.saves_dir.parent().unwrap().to_path_buf();
    std::fs::remove_dir_all(&root).unwrap();
    let mut events = h.subscribe();
    let run = |trigger: &'static str| h.engine.sync_all(SyncDirection::Bidirectional, trigger);

    run(TRIGGER_SCHEDULED).await.unwrap();
    assert_eq!(notifications(&mut events).len(), 1);
    run(TRIGGER_SCHEDULED).await.unwrap();
    assert_eq!(notifications(&mut events).len(), 0);
    run(TRIGGER_MANUAL).await.unwrap();
    assert_eq!(notifications(&mut events).len(), 1);

    std::fs::create_dir_all(&h.saves_dir).unwrap();
    run(TRIGGER_SCHEDULED).await.unwrap();
    assert_eq!(notifications(&mut events).len(), 0);
    std::fs::remove_dir_all(&root).unwrap();
    run(TRIGGER_SCHEDULED).await.unwrap();
    assert_eq!(notifications(&mut events).len(), 1);
}

#[tokio::test]
async fn several_conflicts_share_one_notification() {
    let h = Harness::new().await;
    h.notify_errors_only().await;
    h.write_local("a.bin", b"v1", T);
    h.write_local("b.bin", b"v1", T);
    h.sync().await;
    for name in ["a.bin", "b.bin"] {
        h.write_local(name, b"v2-local", T + S10);
        h.drive.overwrite_as_device(
            EMU,
            SyncCategory::Saves,
            name,
            b"v2-remote",
            T + 2 * S10,
            "other-device",
        );
    }
    let mut events = h.subscribe();

    let summary = h.sync().await;

    assert_eq!(summary.conflicts, 2);
    let sent = notifications(&mut events);
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(sent[0].contains('2'), "{sent:?}");
}
