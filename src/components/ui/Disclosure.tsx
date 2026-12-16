import type { ReactNode } from "react";

interface DisclosureProps {
  label: ReactNode;
  /** Shown next to the label while the content is closed or open. */
  summary?: ReactNode;
  children: ReactNode;
}

/** Secondary content that stays closed until asked for; styled in base.css. */
export function Disclosure({ label, summary, children }: DisclosureProps) {
  return (
    <details className="disclosure">
      <summary>
        {label}
        {summary ? <span className="disclosure-detail">{summary}</span> : null}
      </summary>
      <div className="disclosure-content">{children}</div>
    </details>
  );
}
