import { mockIPC, mockWindows } from "@tauri-apps/api/mocks";

const LONG = "Super_Long_Name_Without_Any_Space_At_All_2026";
const NOW = Date.now();

const profile = {
  name: `PPSSPP ${LONG}`,
  rootPath: `C:\\Users\\player\\Documents\\${LONG}\\memstick`,
  savesPaths: ["PSP/SAVEDATA"],
  configPaths: [],
  statePaths: ["PSP/PPSSPP_STATE"],
  excludePatterns: ["*.tmp"],
};

const summary = {
  emulator: profile.name,
  localFiles: 54,
  localBytes: 5_800_000,
  remoteFiles: 0,
  remoteBytes: 0,
  needSync: 54,
  state: "idle",
  lastSyncAtMs: null,
  pendingOps: 1,
};

const conflict = {
  emulator: profile.name,
  category: "saves",
  relPath: `${LONG}/${LONG}.bin`,
  localMtimeMs: NOW - 60_000,
  localSize: 1024,
  localDevice: LONG,
  remoteMtimeMs: NOW - 120_000,
  remoteSize: 2048,
  remoteDevice: LONG,
  remoteFileId: "1",
  localAbsPath: profile.rootPath,
  detectedAtMs: NOW,
  backupPath: null,
};

export interface BackendOptions {
  connected: boolean;
}

export function mockBackend({ connected }: BackendOptions): void {
  const replies: Record<string, unknown> = {
    health_check: {
      version: "1",
      ready: true,
      isMobile: false,
      dbSizeBytes: 1,
      pendingOpsCount: 1,
    },
    get_available_providers: ["google_drive", "dropbox", "one_drive"],
    get_auth_status: { connected, email: `${LONG}@example.com`, needsReauth: connected },
    get_settings: {
      deviceName: LONG,
      triggers: { startup: true, emulatorStart: true, emulatorStop: true },
      notificationLevel: "all",
      autostart: false,
      backupRetentionDays: 30,
      scanIntervalMinutes: 60,
      maxBackupVersions: 5,
      uploadKbps: 0,
      downloadKbps: 0,
      storageProvider: "google_drive",
      folderProviderPath: null,
    },
    list_emulators: [profile],
    list_synced_games: [
      {
        serial: "ULUS10000",
        name: LONG,
        emulator: profile.name,
        categories: ["saves"],
        lastSyncedAtMs: NOW,
        sizeBytes: 1,
      },
    ],
    get_emulator_summary: summary,
    list_emulator_summaries: [summary],
    get_emulator_stats: null,
    list_emulator_stats: [],
    get_emulator_categories: { saves: true, savestates: true, config: false },
    list_conflicts: [conflict],
    list_pending_ops: [
      {
        emulator: profile.name,
        category: "saves",
        relPath: conflict.relPath,
        direction: "upload",
        enqueuedAtMs: NOW,
        attempts: 5,
        lastError: LONG,
        nextRetryAtMs: null,
        priority: false,
      },
    ],
    get_sync_queue: { inProgress: [], queued: [] },
    get_recent_errors: [{ atMs: NOW, emulator: profile.name, message: LONG }],
    get_last_sync: {
      atMs: NOW,
      trigger: "manual",
      summary: {
        uploaded: 1,
        downloaded: 1,
        skipped: 1,
        failed: 1,
        queued: 1,
        backedUp: 1,
        conflicts: 1,
        renamed: 1,
        cancelled: 0,
        durationMs: 1000,
      },
    },
    get_sync_state: { state: "idle", emulator: null, errorMessage: null },
    get_logs: [{ timestamp: "12:00:00", level: "INFO", target: LONG, message: LONG }],
    list_backups: [
      {
        emulator: profile.name,
        run: "run",
        category: "saves",
        relPath: conflict.relPath,
        originalRelPath: conflict.relPath,
        stamp: "2026-01-01_00-00-00",
        sizeBytes: 1,
        modifiedAtMs: NOW,
        absPath: profile.rootPath,
      },
    ],
    list_file_versions: [],
    list_dismissed_notices: [],
    discover_emulators: [{ name: profile.name + "2", profile, source: "both", hasSaves: true }],
    check_for_updates: { version: "9.9.9", notes: LONG, date: null },
  };
  mockWindows("main");
  mockIPC((command) => replies[command] ?? null, { shouldMockEvents: true });
}
