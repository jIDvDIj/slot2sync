import { useState } from "react";
import { useTranslation } from "react-i18next";

import { GeneralSettings } from "../components/settings/GeneralSettings";
import { NotificationSettings } from "../components/settings/NotificationSettings";
import { StorageSettings } from "../components/settings/StorageSettings";
import { SyncSettings } from "../components/settings/SyncSettings";
import { FormSection, SegmentedControl } from "../components/ui/Form";
import { Icon } from "../components/ui/Icon";
import { PageHeader } from "../components/ui/PageHeader";
import type { Appearance } from "../hooks/useAppearance";
import { usePlatform } from "../hooks/usePlatform";
import type { SettingsSection } from "../lib/navigation";
import type { Settings } from "../types/ipc";

import "../components/settings/Settings.css";

export interface SettingsPageProps {
  /** Narrow screens list the sections and open each one as a subpage. */
  compact: boolean;
  section?: SettingsSection;
  onOpenSection: (section: SettingsSection) => void;
  settings: Settings;
  /** Reloads settings in the shell after any change. */
  onSaved: () => void;
  /** Signs out of the active provider; the shell returns to the sign-in screen. */
  onDisconnectProvider: () => void;
  appearance: Appearance;
  onAppearanceChange: (appearance: Appearance) => void;
}

const SECTIONS: SettingsSection[] = ["general", "sync", "notifications", "storage"];

export function SettingsPage({
  compact,
  section: openSection,
  onOpenSection,
  settings,
  onSaved,
  onDisconnectProvider,
  appearance,
  onAppearanceChange,
}: SettingsPageProps) {
  const { t } = useTranslation();
  const { isMobile } = usePlatform();
  const [tab, setTab] = useState<SettingsSection>(openSection ?? "general");
  const section = compact ? openSection : tab;

  if (!section) {
    return (
      <div className="settings-page">
        <PageHeader title={t("nav.settings")} />
        <FormSection>
          <div className="settings-list">
            {SECTIONS.map((value) => (
              <button
                key={value}
                type="button"
                className="form-row choice-row"
                onClick={() => onOpenSection(value)}
              >
                <span className="form-row-main">
                  <span className="form-row-label">{t(`settings.sections.${value}`)}</span>
                  <Icon name="chevronRight" size={14} />
                </span>
              </button>
            ))}
          </div>
        </FormSection>
      </div>
    );
  }

  return (
    <div className="settings-page">
      <div>
        <PageHeader title={compact ? t(`settings.sections.${section}`) : t("nav.settings")} />
        {compact ? null : (
          <div className="settings-sections">
            <SegmentedControl
              aria-label={t("settings.sectionsLabel")}
              value={section}
              onChange={setTab}
              options={SECTIONS.map((value) => ({
                value,
                label: t(`settings.sections.${value}`),
              }))}
            />
          </div>
        )}
      </div>

      <div className="settings-panel" key={section}>
        {section === "general" ? (
          <GeneralSettings
            settings={settings}
            onSaved={onSaved}
            appearance={appearance}
            onAppearanceChange={onAppearanceChange}
            isMobile={isMobile}
          />
        ) : section === "sync" ? (
          <SyncSettings settings={settings} onSaved={onSaved} isMobile={isMobile} />
        ) : section === "notifications" ? (
          <NotificationSettings settings={settings} onSaved={onSaved} />
        ) : (
          <StorageSettings
            settings={settings}
            onSaved={onSaved}
            onDisconnectProvider={onDisconnectProvider}
            isMobile={isMobile}
          />
        )}
      </div>
    </div>
  );
}
