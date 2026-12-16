import { useEffect, useRef, useState } from "react";
import { useTranslation } from "react-i18next";

import { listen, type UnlistenFn } from "@tauri-apps/api/event";

import { ConflictItem, type ConflictChoiceValue } from "../components/conflicts/ConflictItem";
import { Banner } from "../components/ui/Banner";
import { Button } from "../components/ui/Button";
import { Dialog } from "../components/ui/Dialog";
import { EmptyState } from "../components/ui/EmptyState";
import { InlineStatus, Select } from "../components/ui/Form";
import { PageHeader } from "../components/ui/PageHeader";
import { ProgressBar } from "../components/ui/ProgressBar";
import { Spinner } from "../components/ui/Spinner";
import { useBackStep } from "../hooks/useBackStep";
import { useNow } from "../hooks/useNow";
import { usePlatform } from "../hooks/usePlatform";
import { useErrorMessage } from "../lib/errors";
import { resolveConflicts, revealBackupPath } from "../lib/ipc";
import type { LeaveGuard } from "../lib/navigation";
import {
  EVT,
  type Conflict,
  type ConflictChoice,
  type ConflictResolution,
  type ConflictResolveProgress,
} from "../types/ipc";

import "../components/emulator/Emulator.css";
import "./ConflictsPage.css";

interface ConflictsPageProps {
  conflicts: Conflict[];
  loading: boolean;
  initialEmulator: string | null;
  compact: boolean;
  onResolved: () => Promise<void>;
  registerLeaveGuard: (guard: LeaveGuard | null) => void;
}

interface ApplyResult {
  total: number;
  ok: number;
  failed: number;
  changed: number;
}

function conflictKey(c: Pick<Conflict, "emulator" | "category" | "relPath">): string {
  return `${c.emulator}\u0000${c.category}\u0000${c.relPath}`;
}

export function ConflictsPage({
  conflicts,
  loading,
  initialEmulator,
  compact,
  onResolved,
  registerLeaveGuard,
}: ConflictsPageProps) {
  const { t } = useTranslation();
  const errorMessage = useErrorMessage();
  const { isMobile } = usePlatform();
  const now = useNow();
  const touchLayout = isMobile || compact;

  const [filter, setFilter] = useState<string | null>(initialEmulator);
  const [choices, setChoices] = useState<Record<string, ConflictResolution>>({});
  const [selected, setSelected] = useState<Set<string>>(new Set());
  const [selecting, setSelecting] = useState(false);
  const [announcement, setAnnouncement] = useState("");
  const [confirmOpen, setConfirmOpen] = useState(false);
  const [progress, setProgress] = useState<ConflictResolveProgress | null>(null);
  const [result, setResult] = useState<ApplyResult | null>(null);
  const [failedKeys, setFailedKeys] = useState<Set<string>>(new Set());
  const [error, setError] = useState<string | null>(null);
  const [pendingLeave, setPendingLeave] = useState<(() => void) | null>(null);
  useBackStep(touchLayout && selecting, () => setSelecting(false));
  const resultRef = useRef<HTMLDivElement>(null);
  const selectAllRef = useRef<HTMLInputElement>(null);

  const applying = progress !== null;
  const emulatorNames = [...new Set(conflicts.map((c) => c.emulator))].sort();
  const activeFilter = filter !== null && emulatorNames.includes(filter) ? filter : null;
  const visible = activeFilter ? conflicts.filter((c) => c.emulator === activeFilter) : conflicts;
  const visibleKeys = visible.map(conflictKey);
  const chosen = visible.filter((c) => choices[conflictKey(c)] !== undefined);
  const unappliedCount = conflicts.filter((c) => choices[conflictKey(c)] !== undefined).length;
  const remoteCount = chosen.filter((c) => choices[conflictKey(c)] === "remote").length;
  const localCount = chosen.length - remoteCount;
  const showChecks = !touchLayout || selecting;
  const selectedVisible = showChecks ? visibleKeys.filter((key) => selected.has(key)) : [];
  const bulkTargets = selectedVisible.length > 0 ? selectedVisible : visibleKeys;

  const groups = new Map<string, Conflict[]>();
  for (const conflict of visible) {
    groups.set(conflict.emulator, [...(groups.get(conflict.emulator) ?? []), conflict]);
  }

  useEffect(() => {
    if (!selectAllRef.current) return;
    selectAllRef.current.indeterminate =
      selectedVisible.length > 0 && selectedVisible.length < visibleKeys.length;
  }, [selectedVisible.length, visibleKeys.length]);

  useEffect(() => {
    if (unappliedCount === 0 || applying) {
      registerLeaveGuard(null);
      return;
    }
    registerLeaveGuard((proceed) => {
      setPendingLeave(() => proceed);
      return true;
    });
    return () => registerLeaveGuard(null);
  }, [unappliedCount, applying, registerLeaveGuard]);

  const setChoice = (key: string, value: ConflictChoiceValue) => {
    setChoices((current) => {
      const next = { ...current };
      if (value === "later") delete next[key];
      else next[key] = value;
      return next;
    });
  };

  const fill = (value: ConflictResolution | null) => {
    setChoices((current) => {
      const next = { ...current };
      for (const key of bulkTargets) {
        if (value === null) delete next[key];
        else next[key] = value;
      }
      return next;
    });
    const count = bulkTargets.length;
    setAnnouncement(
      value === null
        ? t("conflictsPage.cleared")
        : value === "remote"
          ? t("conflictsPage.filledRemote", { count })
          : t("conflictsPage.filledLocal", { count }),
    );
  };

  const toggleSelected = (key: string, on: boolean) => {
    setSelected((current) => {
      const next = new Set(current);
      if (on) next.add(key);
      else next.delete(key);
      return next;
    });
  };

  const toggleAll = (on: boolean) => {
    setSelected((current) => {
      const next = new Set(current);
      for (const key of visibleKeys) {
        if (on) next.add(key);
        else next.delete(key);
      }
      return next;
    });
  };

  const apply = async () => {
    setConfirmOpen(false);
    setError(null);
    setResult(null);
    const batch: ConflictChoice[] = chosen.map((c) => ({
      emulator: c.emulator,
      category: c.category,
      relPath: c.relPath,
      keep: choices[conflictKey(c)],
      localMtimeMs: c.localMtimeMs,
      remoteMtimeMs: c.remoteMtimeMs,
    }));
    setProgress({ completed: 0, total: batch.length });

    let unlisten: UnlistenFn | undefined;
    try {
      unlisten = await listen<ConflictResolveProgress>(EVT.CONFLICT_RESOLVE_PROGRESS, (event) =>
        setProgress(event.payload),
      );
      const results = await resolveConflicts(batch);
      const settled = new Set(
        results.filter((r) => r.outcome !== "failed").map((r) => conflictKey(r)),
      );
      setChoices((current) => {
        const next = { ...current };
        for (const key of settled) delete next[key];
        return next;
      });
      setSelected((current) => new Set([...current].filter((key) => !settled.has(key))));
      setFailedKeys(
        new Set(results.filter((r) => r.outcome === "failed").map((r) => conflictKey(r))),
      );
      setResult({
        total: results.length,
        ok: results.filter((r) => r.outcome === "ok").length,
        failed: results.filter((r) => r.outcome === "failed").length,
        changed: results.filter((r) => r.outcome === "changed").length,
      });
      await onResolved();
    } catch (err) {
      setError(errorMessage(err));
    } finally {
      unlisten?.();
      setProgress(null);
      resultRef.current?.focus();
    }
  };

  const showCopy = isMobile
    ? null
    : (path: string) => {
        revealBackupPath(path).catch((err: unknown) => setError(errorMessage(err)));
      };

  const subtitle =
    conflicts.length > 0
      ? t("conflictsPage.subtitle", { count: conflicts.length })
      : t("conflictsPage.subtitleNone");

  return (
    <div className="conflicts-page">
      <PageHeader
        title={t("conflictsPage.title")}
        subtitle={subtitle}
        accessory={
          emulatorNames.length > 1 ? (
            <label className="conflicts-filter">
              <span>{t("conflictsPage.filterLabel")}</span>
              <Select
                value={activeFilter ?? ""}
                disabled={applying}
                onChange={(event) => setFilter(event.currentTarget.value || null)}
              >
                <option value="">{t("conflictsPage.allEmulators")}</option>
                {emulatorNames.map((name) => (
                  <option key={name} value={name}>
                    {name}
                  </option>
                ))}
              </Select>
            </label>
          ) : null
        }
      />

      <div ref={resultRef} tabIndex={-1} className="conflicts-result" aria-live="polite">
        {result ? <ResultBanner result={result} /> : null}
        {error ? <InlineStatus tone="danger">{error}</InlineStatus> : null}
      </div>

      {loading ? (
        <div className="conflicts-loading" role="status">
          <Spinner />
          <span>{t("conflictsPage.loading")}</span>
        </div>
      ) : visible.length === 0 ? (
        <EmptyState icon="checkCircle" title={t("conflictsPage.emptyTitle")} />
      ) : (
        <>
          <div className="conflicts-toolbar">
            {showChecks ? (
              <label className="conflicts-select-all">
                <input
                  ref={selectAllRef}
                  type="checkbox"
                  checked={
                    selectedVisible.length > 0 && selectedVisible.length === visibleKeys.length
                  }
                  disabled={applying}
                  onChange={(event) => toggleAll(event.currentTarget.checked)}
                />
                <span>{t("conflictsPage.selectAll")}</span>
              </label>
            ) : null}
            <div className="conflicts-bulk">
              {showChecks ? (
                <>
                  <Button disabled={applying} icon="cloud" onClick={() => fill("remote")}>
                    {selectedVisible.length > 0
                      ? t("conflictsPage.bulkRemoteSelected", { count: selectedVisible.length })
                      : t("conflictsPage.bulkRemote")}
                  </Button>
                  <Button disabled={applying} icon="laptop" onClick={() => fill("local")}>
                    {selectedVisible.length > 0
                      ? t("conflictsPage.bulkLocalSelected", { count: selectedVisible.length })
                      : t("conflictsPage.bulkLocal")}
                  </Button>
                  <Button variant="plain" disabled={applying} onClick={() => fill(null)}>
                    {t("conflictsPage.clearChoices")}
                  </Button>
                </>
              ) : null}
              {touchLayout ? (
                <Button
                  variant="plain"
                  disabled={applying}
                  aria-pressed={selecting}
                  onClick={() => setSelecting(!selecting)}
                >
                  {selecting ? t("conflictsPage.doneSelecting") : t("conflictsPage.select")}
                </Button>
              ) : null}
            </div>
          </div>
          <p className="visually-hidden" aria-live="polite">
            {announcement}
          </p>

          {[...groups].map(([emulator, items]) => (
            <section key={emulator} className="conflicts-group" aria-label={emulator}>
              <h2 className="conflicts-group-title">
                {emulator}
                <span className="conflicts-group-count">
                  {t("conflictsPage.groupCount", { count: items.length })}
                </span>
              </h2>
              {items.map((conflict) => {
                const key = conflictKey(conflict);
                return (
                  <ConflictItem
                    key={key}
                    conflict={conflict}
                    choice={choices[key] ?? "later"}
                    onChoice={(value) => setChoice(key, value)}
                    selectable={showChecks}
                    selected={selected.has(key)}
                    onSelect={(on) => toggleSelected(key, on)}
                    failed={failedKeys.has(key)}
                    disabled={applying}
                    now={now}
                    onShowCopy={showCopy}
                  />
                );
              })}
            </section>
          ))}

          <div className="conflicts-apply-bar" data-compact={compact || undefined}>
            {progress ? (
              <div className="conflicts-apply-progress">
                <span className="tabular">
                  {t("conflictsPage.applying", {
                    completed: progress.completed,
                    total: progress.total,
                  })}
                </span>
                <ProgressBar
                  value={progress.total > 0 ? progress.completed / progress.total : null}
                  label={t("conflictsPage.applying", {
                    completed: progress.completed,
                    total: progress.total,
                  })}
                />
              </div>
            ) : null}
            <Button
              variant="prominent"
              fullWidth={touchLayout}
              disabled={chosen.length === 0}
              loading={applying}
              onClick={() => setConfirmOpen(true)}
            >
              {chosen.length > 0
                ? t("conflictsPage.apply", { count: chosen.length })
                : t("conflictsPage.applyNone")}
            </Button>
          </div>
        </>
      )}

      <Dialog
        open={confirmOpen}
        onClose={() => setConfirmOpen(false)}
        role="alertdialog"
        size="small"
        hideCloseButton
        title={t("conflictsPage.confirmTitle", { count: chosen.length })}
        description={t("conflictsPage.confirmBackup")}
        footer={
          <>
            <Button
              variant="bordered"
              onClick={() => setConfirmOpen(false)}
              data-autofocus={localCount > 0 || undefined}
            >
              {t("common.cancel")}
            </Button>
            <Button
              variant="prominent"
              onClick={() => void apply()}
              data-autofocus={localCount > 0 ? undefined : true}
            >
              {t("conflictsPage.confirm")}
            </Button>
          </>
        }
      >
        <ul className="conflicts-confirm-counts">
          {remoteCount > 0 ? (
            <li>{t("conflictsPage.confirmRemote", { count: remoteCount })}</li>
          ) : null}
          {localCount > 0 ? (
            <li>{t("conflictsPage.confirmLocal", { count: localCount })}</li>
          ) : null}
        </ul>
      </Dialog>

      <Dialog
        open={pendingLeave !== null}
        onClose={() => setPendingLeave(null)}
        role="alertdialog"
        size="small"
        hideCloseButton
        title={t("conflictsPage.leaveTitle")}
        description={t("conflictsPage.leaveMessage", { count: unappliedCount })}
        footer={
          <>
            <Button variant="bordered" onClick={() => setPendingLeave(null)} data-autofocus>
              {t("common.cancel")}
            </Button>
            <Button
              variant="destructiveProminent"
              onClick={() => {
                const proceed = pendingLeave;
                setPendingLeave(null);
                registerLeaveGuard(null);
                proceed?.();
              }}
            >
              {t("conflictsPage.leaveConfirm")}
            </Button>
          </>
        }
      />
    </div>
  );
}

function ResultBanner({ result }: { result: ApplyResult }) {
  const { t } = useTranslation();
  const clean = result.failed === 0 && result.changed === 0;
  return (
    <Banner
      tone={clean ? "success" : "warning"}
      title={
        clean
          ? t("conflictsPage.resultAll", { count: result.ok })
          : t("conflictsPage.resultPartial", { done: result.ok, total: result.total })
      }
    >
      {result.failed > 0 ? (
        <p>{t("conflictsPage.resultFailed", { count: result.failed })}</p>
      ) : null}
      {result.changed > 0 ? (
        <p>{t("conflictsPage.resultChanged", { count: result.changed })}</p>
      ) : null}
    </Banner>
  );
}
