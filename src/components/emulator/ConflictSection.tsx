import { useTranslation } from "react-i18next";

import { Banner } from "../ui/Banner";
import { Button } from "../ui/Button";

import "./Emulator.css";

interface ConflictSectionProps {
  emulator: string;
  count: number;
  onResolve: () => void;
}

/** Summary only: choices are made on the conflicts page. */
export function ConflictSection({ emulator, count, onResolve }: ConflictSectionProps) {
  const { t } = useTranslation();
  return (
    <section className="conflict-section">
      <Banner
        tone="danger"
        title={t("conflict.bannerTitle", { count })}
        actions={
          <Button variant="bordered" onClick={onResolve}>
            {t("conflict.resolve")}
          </Button>
        }
      >
        {t("conflict.bannerBody", { emulator })}
      </Banner>
    </section>
  );
}
