import { useCallback, useRef, useState, type ReactNode } from "react";
import { useTranslation } from "react-i18next";

import logo from "./assets/logo.png";
import { AddEmulatorDialog } from "./components/AddEmulatorDialog";
import { LoginScreen } from "./components/LoginScreen";
import { Spinner } from "./components/ui/Spinner";
import { useAppearance } from "./hooks/useAppearance";
import { useAppPanic } from "./hooks/useAppPanic";
import { useAuth } from "./hooks/useAuth";
import { useSystemBack } from "./hooks/useSystemBack";
import { useConflicts } from "./hooks/useConflicts";
import { useEmulators } from "./hooks/useEmulators";
import { useMediaQuery } from "./hooks/useMediaQuery";
import { usePendingOps } from "./hooks/usePendingOps";
import { useSettings } from "./hooks/useSettings";
import { useShortcut } from "./hooks/useShortcut";
import { useSyncedGames } from "./hooks/useSyncedGames";
import { useSyncEvents } from "./hooks/useSyncEvents";
import { useUpdate } from "./hooks/useUpdate";
import { openRoute, routeKey, type LeaveGuard, type Route } from "./lib/navigation";
import { ActivityPage } from "./pages/ActivityPage";
import { ConflictsPage } from "./pages/ConflictsPage";
import { EmulatorPage } from "./pages/EmulatorPage";
import { OverviewPage } from "./pages/OverviewPage";
import { SettingsPage } from "./pages/SettingsPage";
import { GlobalBanners } from "./shell/GlobalBanners";
import { ReauthBanner } from "./shell/ReauthBanner";
import { MainBanners } from "./shell/MainBanners";
import { SHORTCUTS } from "./shell/shortcuts";
import { Sidebar } from "./shell/Sidebar";
import { SyncActivity } from "./shell/SyncActivity";
import { TabBar } from "./shell/TabBar";
import { Toolbar } from "./shell/Toolbar";
import { usePersistentFlag } from "./shell/usePersistentFlag";
import { UpdateNotice } from "./shell/UpdateNotice";
import { useSyncAction } from "./shell/useSyncAction";
import type { UpdateInfo } from "./types/ipc";

import "./shell/Shell.css";

function App() {
  const { t } = useTranslation();
  const auth = useAuth();
  const { settings, reload: reloadSettings } = useSettings();
  const appearance = useAppearance();
  const { panic, dismiss: dismissPanic } = useAppPanic();
  const { update } = useUpdate();

  const banners = <GlobalBanners panic={panic} onDismissPanic={dismissPanic} />;

  if (auth.loading) {
    return (
      <main className="launch-screen">
        <img src={logo} alt="" width={64} height={64} className="launch-logo" />
        <div className="launch-status">
          <Spinner />
          <p className="text-secondary">{t("app.checkingConnection")}</p>
        </div>
      </main>
    );
  }

  if (!auth.connected) {
    return (
      <>
        <SignedOutBack />
        <div className="floating-banners">
          {banners}
          {update ? (
            <div className="floating-update">
              <UpdateNotice update={update} />
            </div>
          ) : null}
        </div>
        <LoginScreen
          initialDeviceName={settings?.deviceName ?? null}
          onConnected={(status) => {
            auth.setStatus(status);
            void reloadSettings();
          }}
        />
      </>
    );
  }

  return (
    <MainScreen
      auth={auth}
      settings={settings}
      reloadSettings={reloadSettings}
      appearance={appearance}
      banners={banners}
      update={update}
    />
  );
}

/** On the sign-in screen only an open dialog can be closed with "back". */
function SignedOutBack() {
  useSystemBack();
  return null;
}

interface MainScreenProps {
  auth: ReturnType<typeof useAuth>;
  settings: ReturnType<typeof useSettings>["settings"];
  reloadSettings: () => Promise<void>;
  appearance: ReturnType<typeof useAppearance>;
  banners: ReactNode;
  update: UpdateInfo | null;
}

/** Mounted only once connected, so sync and emulator hooks never run on the sign-in screen. */
function MainScreen({
  auth,
  settings,
  reloadSettings,
  appearance,
  banners,
  update,
}: MainScreenProps) {
  const { t } = useTranslation();
  const sync = useSyncEvents();
  const { emulators, loading, error, refresh, remove } = useEmulators();
  const { conflicts, loading: conflictsLoading, reload: reloadConflicts } = useConflicts();
  const { ops: pendingOps, reload: reloadPending } = usePendingOps();
  const games = useSyncedGames();
  const syncAction = useSyncAction();
  const compact = useMediaQuery("(max-width: 699px)");
  const [sidebarHidden, setSidebarHidden] = usePersistentFlag("slot2sync.sidebarHidden");
  const [stack, setStack] = useState<Route[]>([{ name: "overview" }]);
  const route = stack[stack.length - 1];
  const [addOpen, setAddOpen] = useState(false);
  const [scrolled, setScrolled] = useState(false);
  const scrollRef = useRef<HTMLDivElement>(null);
  const leaveGuard = useRef<LeaveGuard | null>(null);

  const changeStack = useCallback((change: (current: Route[]) => Route[]) => {
    const go = () => {
      setStack(change);
      setScrolled(false);
      scrollRef.current?.scrollTo({ top: 0 });
    };
    if (leaveGuard.current?.(go)) return;
    go();
  }, []);

  const navigate = useCallback(
    (next: Route) => changeStack((current) => openRoute(current, next)),
    [changeStack],
  );
  const goBack = useCallback(
    () => changeStack((current) => (current.length > 1 ? current.slice(0, -1) : current)),
    [changeStack],
  );

  const registerLeaveGuard = useCallback((guard: LeaveGuard | null) => {
    leaveGuard.current = guard;
  }, []);

  const activeRoute: Route =
    route.name === "emulator" && !loading && !emulators.some((e) => e.name === route.emulator)
      ? { name: "overview" }
      : route;
  const selectedProfile =
    activeRoute.name === "emulator"
      ? (emulators.find((e) => e.name === activeRoute.emulator) ?? null)
      : null;

  const syncing = syncAction.busy || sync.phase === "syncing";
  const issueCount = conflicts.length + pendingOps.filter((op) => op.nextRetryAtMs === null).length;

  const canGoBack = stack.length > 1;
  const onChildScreen =
    canGoBack &&
    (activeRoute.name === "emulator" ||
      activeRoute.name === "conflicts" ||
      (activeRoute.name === "settings" && activeRoute.section !== undefined));

  useSystemBack(canGoBack ? goBack : undefined);
  useShortcut(SHORTCUTS.back, goBack, canGoBack);
  useShortcut(SHORTCUTS.sync, () => void syncAction.run());
  useShortcut(SHORTCUTS.settings, () => navigate({ name: "settings" }));
  useShortcut(SHORTCUTS.addEmulator, () => setAddOpen(true));
  useShortcut(SHORTCUTS.overview, () => navigate({ name: "overview" }));
  useShortcut(SHORTCUTS.activity, () => navigate({ name: "activity" }));

  const openEmulator = (name: string) => navigate({ name: "emulator", emulator: name });
  const openAddEmulator = () => setAddOpen(true);
  const openConflicts = (emulator: string | null = null) =>
    navigate({ name: "conflicts", emulator });

  let title: string;
  let page: ReactNode;
  switch (activeRoute.name) {
    case "overview":
      title = t("nav.overview");
      page = (
        <OverviewPage
          emulators={emulators}
          loading={loading}
          error={error}
          sync={sync}
          conflicts={conflicts}
          pendingOps={pendingOps}
          games={games}
          onOpenEmulator={openEmulator}
          onAddEmulator={openAddEmulator}
          onOpenActivity={() => navigate({ name: "activity" })}
          onOpenConflicts={() => openConflicts()}
        />
      );
      break;
    case "emulator":
      title = activeRoute.emulator;
      page = selectedProfile ? (
        <EmulatorPage
          key={selectedProfile.name}
          profile={selectedProfile}
          running={sync.running.has(selectedProfile.name)}
          syncing={syncing}
          progress={sync.progress}
          trigger={sync.trigger}
          conflicts={conflicts.filter((c) => c.emulator === selectedProfile.name)}
          pendingOps={pendingOps.filter((op) => op.emulator === selectedProfile.name)}
          games={games.filter((g) => g.emulator === selectedProfile.name)}
          onRemove={async (name) => {
            await remove(name);
            navigate({ name: "overview" });
          }}
          onOpenConflicts={() => openConflicts(selectedProfile.name)}
          onPendingChanged={reloadPending}
          onSyncNow={syncAction.run}
        />
      ) : (
        <PageLoading />
      );
      break;
    case "activity":
      title = t("nav.activity");
      page = (
        <ActivityPage
          sync={sync}
          emulators={emulators}
          conflicts={conflicts}
          pendingOps={pendingOps}
          onPendingChanged={reloadPending}
          onOpenConflicts={openConflicts}
          onSyncNow={syncAction.run}
        />
      );
      break;
    case "conflicts":
      title = t("nav.conflicts");
      page = (
        <ConflictsPage
          conflicts={conflicts}
          loading={conflictsLoading}
          initialEmulator={activeRoute.emulator}
          compact={compact}
          onResolved={reloadConflicts}
          registerLeaveGuard={registerLeaveGuard}
        />
      );
      break;
    case "settings":
      title =
        compact && activeRoute.section
          ? t(`settings.sections.${activeRoute.section}`)
          : t("nav.settings");
      page = settings ? (
        <SettingsPage
          compact={compact}
          section={activeRoute.section}
          onOpenSection={(section) => navigate({ name: "settings", section })}
          settings={settings}
          onSaved={() => void reloadSettings()}
          onDisconnectProvider={() => void auth.disconnect()}
          appearance={appearance.appearance}
          onAppearanceChange={appearance.setAppearance}
        />
      ) : (
        <PageLoading />
      );
      break;
  }

  return (
    <div
      className="app-shell"
      data-compact={compact || undefined}
      data-sidebar={!compact && sidebarHidden ? "hidden" : undefined}
    >
      {!compact ? (
        <Sidebar
          hidden={sidebarHidden}
          route={activeRoute}
          onNavigate={navigate}
          emulators={emulators}
          conflicts={conflicts}
          pendingOps={pendingOps}
          sync={sync}
          issueCount={issueCount}
          deviceName={settings?.deviceName ?? null}
          provider={settings?.storageProvider ?? null}
          email={auth.status?.email ?? null}
          onAddEmulator={openAddEmulator}
        />
      ) : null}

      <div className="main-column">
        <div
          className="main-scroll"
          ref={scrollRef}
          onScroll={(event) => setScrolled(event.currentTarget.scrollTop > 24)}
        >
          <Toolbar
            title={title}
            scrolled={scrolled}
            compact={compact}
            sidebarHidden={sidebarHidden}
            onToggleSidebar={() => setSidebarHidden(!sidebarHidden)}
            onBack={onChildScreen ? goBack : undefined}
            syncing={syncing}
            progress={sync.progress}
            onSync={() => void syncAction.run()}
            update={update}
          />

          <main className="content">
            <div className="banner-stack">
              {banners}
              {auth.status?.needsReauth &&
              settings?.storageProvider &&
              settings.storageProvider !== "local_folder" ? (
                <ReauthBanner provider={settings.storageProvider} onConnected={auth.setStatus} />
              ) : null}
              <MainBanners
                sync={sync}
                actionError={syncAction.error}
                onDismissActionError={syncAction.dismissError}
                onRetrySync={() => void syncAction.run()}
              />
            </div>
            {/* The emulator page renders its own progress for that emulator. */}
            <SyncActivity
              syncing={
                syncing &&
                !(
                  activeRoute.name === "emulator" &&
                  sync.progress?.emulator === activeRoute.emulator
                )
              }
              progress={sync.progress}
              trigger={sync.trigger}
            />
            <div className="page-transition" key={routeKey(activeRoute)}>
              {page}
            </div>
          </main>
        </div>

        {compact ? (
          <TabBar route={activeRoute} onNavigate={navigate} issueCount={issueCount} />
        ) : null}
      </div>

      <AddEmulatorDialog
        open={addOpen}
        existingNames={emulators.map((e) => e.name)}
        onClose={() => setAddOpen(false)}
        onAdded={() => void refresh()}
      />
    </div>
  );
}

function PageLoading() {
  return (
    <div className="page-loading">
      <Spinner size="large" />
    </div>
  );
}

export default App;
