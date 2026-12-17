/**
 * Espelho TypeScript dos tipos Rust que cruzam a boundary Tauri.
 * Fonte de verdade: structs em `src-tauri/src/` (serde, rename_all = camelCase).
 * Qualquer mudança lá DEVE ser refletida aqui.
 */

/** `commands::HealthStatus` */
export interface HealthStatus {
  version: string;
  ready: boolean;
  /** `true` quando compilado para Android ou iOS; `false` no desktop. */
  isMobile: boolean;
  /** Tamanho do banco SQLite local em bytes (via `dbstat`). */
  dbSizeBytes: number;
  /** Pendências acumuladas na fila offline. */
  pendingOpsCount: number;
}

/** `auth::AuthStatus` */
export interface AuthStatus {
  connected: boolean;
  email: string | null;
  /** The provider rejected the saved sign-in; syncing stays stopped until a new one. */
  needsReauth: boolean;
}

/** `remote::ProviderKind` — qual provedor de storage está ativo */
export type ProviderKind = "google_drive" | "dropbox" | "one_drive" | "local_folder";

/** `storage::settings::TriggerSettings` — gatilhos de sync automático */
export interface TriggerSettings {
  startup: boolean;
  emulatorStart: boolean;
  emulatorStop: boolean;
}

/** `storage::settings::NotificationLevel` — nível de notificações nativas */
export type NotificationLevel = "all" | "errors_only" | "none";

/** `storage::settings::Settings` — configurações globais do usuário */
export interface Settings {
  deviceName: string | null;
  triggers: TriggerSettings;
  notificationLevel: NotificationLevel;
  /** Início automático com o sistema. Lido do SO, não do banco. */
  autostart: boolean;
  /** Dias de retenção dos backups locais (0 = manter para sempre). */
  backupRetentionDays: number;
  /** Intervalo do scan periódico em minutos (0 = desativado). */
  scanIntervalMinutes: number;
  /** Máximo de versões arquivadas por arquivo no histórico pré-download. */
  maxBackupVersions: number;
  /** Limite de upload em KB/s (0 = ilimitado). */
  uploadKbps: number;
  /** Limite de download em KB/s (0 = ilimitado). */
  downloadKbps: number;
  /** Provedor de storage remoto ativo. `null` = nenhum escolhido ainda
   * (primeiro uso) — a UI mostra o seletor de provedor. */
  storageProvider: ProviderKind | null;
  /** Caminho absoluto da pasta local/de rede, quando `storageProvider` é
   * `"local_folder"`. Irrelevante para os demais provedores. */
  folderProviderPath: string | null;
}

/** `storage::stats::EmulatorStats` — contadores acumulados por emulador */
export interface EmulatorStats {
  emulator: string;
  totalUploads: number;
  totalDownloads: number;
  totalBytesUp: number;
  totalBytesDown: number;
  totalConflicts: number;
  /** Fim do último sync que tocou o emulador; `null` = nunca sincronizou. */
  lastSyncAtMs: number | null;
  /** Último arquivo transferido (rel_path). */
  lastFile: string | null;
  /** Início do último scan local. */
  lastScanAtMs: number | null;
}

/** `updates::UpdateInfo` — versão nova encontrada por `check_for_updates` */
export interface UpdateInfo {
  version: string;
  notes: string | null;
  date: string | null;
}

/** `sync::queue::QueuedOp` — uma operação da fila do sync em andamento */
export interface QueuedOp {
  emulator: string;
  category: "saves" | "savestates" | "config";
  relPath: string;
  action: "upload" | "download" | "download-with-backup" | "conflict" | "noop";
  sizeBytes: number;
}

/** `sync::queue::SyncQueueSnapshot` — retorno de `get_sync_queue` */
export interface SyncQueueSnapshot {
  inProgress: QueuedOp[];
  queued: QueuedOp[];
}

/** `logs::LogEntry` — uma linha de log para a janela de diagnóstico */
export interface LogEntry {
  timestamp: string;
  /** `TRACE` | `DEBUG` | `INFO` | `WARN` | `ERROR`. */
  level: string;
  target: string;
  message: string;
}

/** `commands::EmulatorSummary` — retrato do emulador para o card */
export interface EmulatorSummary {
  emulator: string;
  /** Arquivos encontrados agora no disco, nas categorias ativas. */
  localFiles: number;
  localBytes: number;
  /** O que o manifest sabe existir no provedor remoto (sem chamada de rede). */
  remoteFiles: number;
  remoteBytes: number;
  /** Estimativa por mtime de quantos arquivos estão fora de dia. */
  needSync: number;
  state: SyncStateKind;
  lastSyncAtMs: number | null;
  pendingOps: number;
}

/** `versioning::FileVersion` — versão arquivada de um arquivo no histórico */
export interface FileVersion {
  /** Carimbo `YYYYMMDD-HHMMSS` extraído do nome arquivado. */
  stamp: string;
  sizeBytes: number;
  modifiedAtMs: number;
  absPath: string;
}

/** `emulator::EmulatorProfile` — paths serializam como string */
export interface EmulatorProfile {
  name: string;
  rootPath: string;
  savesPaths: string[];
  configPaths: string[];
  statePaths: string[];
  /** Padrões glob de arquivos ignorados no sync (ex.: `*.tmp`, `cache/**`). */
  excludePatterns: string[];
}

/** `emulator::DiscoverySource` — origem do reconhecimento na descoberta */
export type DiscoverySource = "dataDir" | "registry" | "both";

/** `emulator::DiscoveredEmulator` — sugestão da descoberta automática */
export interface DiscoveredEmulator {
  name: string;
  /** `null` when installed but the folder is unknown: the user picks it. */
  profile: EmulatorProfile | null;
  source: DiscoverySource;
  hasSaves: boolean;
}

/** `storage::emulators::SyncCategories` — categorias habilitadas por emulador */
export interface SyncCategories {
  saves: boolean;
  savestates: boolean;
  config: boolean;
}

/** `games::SyncedGame` — jogo sincronizado, agregado do manifest */
export interface SyncedGame {
  /** Serial técnico extraído do caminho (`ULUS12345`) ou nome de arquivo. */
  serial: string;
  /** `null` quando o serial não está na base de nomes — a UI mostra o serial. */
  name: string | null;
  emulator: string;
  categories: ("saves" | "savestates" | "config")[];
  lastSyncedAtMs: number;
  sizeBytes: number;
}

/** `sync::SyncDirection` */
export type SyncDirection = "DriveToLocal" | "LocalToDrive" | "Bidirectional";

/** `sync::SyncProgress` — payload do evento `sync:progress` */
export interface SyncProgress {
  emulator: string;
  currentFile: string;
  completed: number;
  total: number;
  /** Bytes transferidos / totais do plano da categoria em andamento. */
  bytesDone: number;
  bytesTotal: number;
  direction: SyncDirection;
}

/** `storage::queue::PendingOp` — arquivo na fila offline (retentado no próximo sync) */
export interface PendingOp {
  emulator: string;
  category: "saves" | "savestates" | "config";
  relPath: string;
  direction: "upload" | "download";
  enqueuedAtMs: number;
  attempts: number;
  lastError: string | null;
  /** A partir de quando pode ser retentado; `null` = morta (esgotou as
   * tentativas — só volta pela ação "tentar novamente"). */
  nextRetryAtMs: number | null;
  /** `true` = usuário pediu para priorizar este arquivo ("↑ mover para
   * frente da fila") — listado primeiro por `list_pending_ops`. */
  priority: boolean;
}

/** `backups::BackupEntry` — cópia de backup local listada no histórico */
export interface BackupEntry {
  emulator: string;
  /** Execução que gerou o backup (`2025-07-01_10-30-00` ou `conflito-…`). */
  run: string;
  category: string;
  relPath: string;
  /** `relPath` sem o carimbo de versão; chave de agrupamento das versões. */
  originalRelPath: string;
  /** Carimbo `YYYYMMDD-HHMMSS`, quando o nome é versionado. */
  stamp: string | null;
  sizeBytes: number;
  modifiedAtMs: number;
  absPath: string;
}

/** `sync::SyncSummary` — retorno de `sync_now` e payload de `sync:completed` */
export interface SyncSummary {
  uploaded: number;
  downloaded: number;
  skipped: number;
  failed: number;
  queued: number;
  /** Arquivos copiados para backup antes de sobrescritos no primeiro sync. */
  backedUp: number;
  /** Conflitos detectados neste sync (ambos os lados mudaram). */
  conflicts: number;
  /** Renomeações detectadas por hash e aplicadas no Drive sem retransferir. */
  renamed: number;
  /** Operações abandonadas pelo desligamento do app. `> 0` = sync incompleto. */
  cancelled: number;
  durationMs: number;
}

/** `storage::conflicts::Conflict` — conflito pendente; payload de `sync:conflict` */
export interface Conflict {
  emulator: string;
  category: "saves" | "savestates" | "config";
  relPath: string;
  localMtimeMs: number;
  localSize: number;
  localDevice: string | null;
  remoteMtimeMs: number;
  remoteSize: number;
  remoteDevice: string | null;
  remoteFileId: string;
  localAbsPath: string;
  detectedAtMs: number;
  /** Cópia padronizada do lado local (`…slot2sync-conflict-<carimbo>-<device>…`),
   * para inspeção manual. `null` quando a cópia não pôde ser criada. */
  backupPath: string | null;
}

/** `sync::ConflictResolution` — qual versão manter ao resolver um conflito */
export type ConflictResolution = "local" | "remote";

/** `sync::ConflictChoice` — one row of `resolve_conflicts`, with the mtimes the UI listed */
export interface ConflictChoice {
  emulator: string;
  category: Conflict["category"];
  relPath: string;
  keep: ConflictResolution;
  localMtimeMs: number;
  remoteMtimeMs: number;
}

/** `sync::ResolveOutcome` — `changed`: the conflict is gone or moved since it was listed */
export type ResolveOutcome = "ok" | "changed" | "failed";

/** `sync::ConflictChoiceResult` */
export interface ConflictChoiceResult {
  emulator: string;
  category: Conflict["category"];
  relPath: string;
  outcome: ResolveOutcome;
  error: AppErrorPayload | null;
}

/** `sync::ConflictResolveProgress` — payload of `conflict:resolve-progress` */
export interface ConflictResolveProgress {
  completed: number;
  total: number;
}

/** `sync::engine::SyncStarted` — payload do evento `sync:started` */
export interface SyncStarted {
  trigger: string;
  direction: SyncDirection;
}

/** `sync::engine::LastSync` — retorno de `get_last_sync` */
export interface LastSync {
  atMs: number;
  trigger: string;
  summary: SyncSummary;
}

/** `sync::engine::SyncError` — payload do evento `sync:error` */
export interface SyncErrorEvent {
  emulator: string | null;
  message: string;
}

/** `sync::ErrorEntry` — item de `get_recent_errors` */
export interface ErrorEntry {
  atMs: number;
  emulator: string | null;
  message: string;
}

/** `watcher::EmulatorStatusEvent` — payload do evento `emulator:status` */
export interface EmulatorStatusEvent {
  emulator: string;
  running: boolean;
}

/** `sync::SyncState` serializado como string — ver `commands::SyncStateSnapshot` */
export type SyncStateKind = "idle" | "scanning" | "syncing" | "conflict" | "error";

/** `sync::engine::SyncStateChanged` — payload do evento `sync:state-changed` */
export interface SyncStateChangedEvent {
  from: SyncStateKind;
  to: SyncStateKind;
  emulator: string | null;
  /** Só preenchido quando `to === "error"`. */
  errorMessage: string | null;
}

/** `commands::SyncStateSnapshot` — retorno de `get_sync_state` */
export interface SyncStateSnapshot {
  state: SyncStateKind;
  emulator: string | null;
  errorMessage: string | null;
}

/** `error::AppError` serializado — todo comando rejeita com este shape */
export interface AppErrorPayload {
  code:
    | "io"
    | "database"
    | "network"
    | "keyring"
    | "serialization"
    | "auth"
    | "emulator_not_detected"
    | "emulator_exists"
    | "file_busy"
    | "remote_not_found"
    | "insufficient_disk_space"
    | "integrity"
    | "folder_not_mounted"
    | "case_conflict"
    | "zip"
    | "other";
  message: string;
  /** Detalhe técnico sem o prefixo (caminho, nome, msg da lib). O frontend
   * localiza o prefixo pelo `code` e anexa este detalhe. */
  detail: string;
}

/** Payload do evento `app:panic` — panic capturado pelo hook global */
export interface AppPanicPayload {
  /** Mensagem do panic (payload do `panic!`), já convertida para texto. */
  message: string;
  /** `arquivo:linha:coluna` de origem, quando o runtime informa. */
  location: string | null;
  /** Nome da thread onde o panic ocorreu. */
  thread: string;
}

/** Espelho de `src-tauri/src/events.rs` */
export const EVT = {
  SYNC_STARTED: "sync:started",
  SYNC_PROGRESS: "sync:progress",
  SYNC_COMPLETED: "sync:completed",
  SYNC_ERROR: "sync:error",
  SYNC_CONFLICT: "sync:conflict",
  CONFLICT_RESOLVE_PROGRESS: "conflict:resolve-progress",
  SYNC_STATE_CHANGED: "sync:state-changed",
  SYNC_CANCELLED: "sync:cancelled",
  AUTH_STATUS: "auth:status",
  EMULATOR_STATUS: "emulator:status",
  APP_PANIC: "app:panic",
  LOG_ENTRY: "log:entry",
  UPDATE_AVAILABLE: "update:available",
} as const;

export type EventName = (typeof EVT)[keyof typeof EVT];
