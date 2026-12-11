import { useTranslation } from "react-i18next";

import { formatBytes } from "../../lib/format";
import { formatAge, formatDateTime } from "../../lib/time";
import type { Conflict, ConflictResolution } from "../../types/ipc";
import { CATEGORY_LABEL } from "../emulator/categoryLabels";
import { Button } from "../ui/Button";
import { SegmentedControl } from "../ui/Form";
import { Icon } from "../ui/Icon";
import { StatusLabel } from "../ui/StatusLabel";

export type ConflictChoiceValue = ConflictResolution | "later";

interface ConflictItemProps {
  conflict: Conflict;
  choice: ConflictChoiceValue;
  onChoice: (choice: ConflictChoiceValue) => void;
  /** Hidden on touch layouts until the person enters selection mode. */
  selectable: boolean;
  selected: boolean;
  onSelect: (selected: boolean) => void;
  failed: boolean;
  disabled: boolean;
  now: number;
  onShowCopy: ((path: string) => void) | null;
}

export function ConflictItem({
  conflict,
  choice,
  onChoice,
  selectable,
  selected,
  onSelect,
  failed,
  disabled,
  now,
  onShowCopy,
}: ConflictItemProps) {
  const { t } = useTranslation();
  const file = conflict.relPath;
  const localNewer = conflict.localMtimeMs > conflict.remoteMtimeMs;
  const remoteNewer = conflict.remoteMtimeMs > conflict.localMtimeMs;

  return (
    <article className="conflict-item" data-failed={failed || undefined}>
      <div className="conflict-item-head">
        {selectable ? (
          <input
            type="checkbox"
            className="conflict-item-check"
            checked={selected}
            disabled={disabled}
            aria-label={t("conflictsPage.selectFile", { file })}
            onChange={(event) => onSelect(event.currentTarget.checked)}
          />
        ) : null}
        <span className="conflict-item-name emulator-mono" title={file}>
          {file}
        </span>
        <StatusLabel>{t(CATEGORY_LABEL[conflict.category])}</StatusLabel>
        {failed ? (
          <StatusLabel tone="danger" icon="error">
            {t("conflictsPage.failedLabel")}
          </StatusLabel>
        ) : null}
      </div>

      <div className="conflict-item-sides">
        <VersionSide
          icon="laptop"
          title={t("conflict.thisDevice")}
          device={conflict.localDevice}
          mtimeMs={conflict.localMtimeMs}
          size={conflict.localSize}
          newer={localNewer}
          now={now}
        />
        <VersionSide
          icon="cloud"
          title={t("conflict.remote")}
          device={conflict.remoteDevice}
          mtimeMs={conflict.remoteMtimeMs}
          size={conflict.remoteSize}
          newer={remoteNewer}
          now={now}
        />
      </div>

      <div className="conflict-item-choice" data-disabled={disabled || undefined} inert={disabled}>
        <SegmentedControl<ConflictChoiceValue>
          value={choice}
          aria-label={t("conflictsPage.choiceLabel", { file })}
          options={[
            { value: "local", label: t("conflictsPage.choiceLocal"), icon: "laptop" },
            { value: "remote", label: t("conflictsPage.choiceRemote"), icon: "cloud" },
            { value: "later", label: t("conflictsPage.choiceLater") },
          ]}
          onChange={onChoice}
        />
      </div>

      <details className="conflict-item-details">
        <summary>{t("conflictsPage.details")}</summary>
        <dl className="conflict-item-facts">
          <dt>{t("conflictsPage.detailPath")}</dt>
          <dd className="emulator-mono">{file}</dd>
          <dt>{t("conflictsPage.detailDetected")}</dt>
          <dd>
            {t("conflictsPage.dateWithAge", {
              date: formatDateTime(conflict.detectedAtMs),
              age: formatAge(conflict.detectedAtMs, now),
            })}
          </dd>
        </dl>
        {onShowCopy && conflict.backupPath ? (
          <Button
            variant="plain"
            icon="folder"
            onClick={() => onShowCopy(conflict.backupPath as string)}
          >
            {t("conflict.showCopy")}
          </Button>
        ) : null}
      </details>
    </article>
  );
}

interface VersionSideProps {
  icon: "laptop" | "cloud";
  title: string;
  device: string | null;
  mtimeMs: number;
  size: number;
  newer: boolean;
  now: number;
}

function VersionSide({ icon, title, device, mtimeMs, size, newer, now }: VersionSideProps) {
  const { t } = useTranslation();
  return (
    <div className="conflict-side" data-newer={newer || undefined}>
      <div className="conflict-side-title">
        <Icon name={icon} size={16} />
        <span>{title}</span>
        {newer ? (
          <StatusLabel tone="accent" icon="clock">
            {t("conflict.newer")}
          </StatusLabel>
        ) : null}
        {size === 0 ? (
          <StatusLabel tone="warning" icon="warning">
            {t("conflictsPage.emptyFile")}
          </StatusLabel>
        ) : null}
      </div>
      <span className="conflict-side-meta">{device ?? t("conflict.unknownDevice")}</span>
      <span className="conflict-side-meta">
        {t("conflictsPage.versionMeta", {
          date: formatDateTime(mtimeMs),
          age: formatAge(mtimeMs, now),
          size: formatBytes(size),
        })}
      </span>
    </div>
  );
}
