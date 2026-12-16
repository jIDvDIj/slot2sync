import { clearMocks } from "@tauri-apps/api/mocks";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";
import { page } from "vitest/browser";

import App from "../../src/App";
import i18n from "../../src/i18n";
import "../../src/styles/base.css";
import "../../src/styles/tokens.css";
import { mockBackend } from "./backend";
import { horizontalOverflows } from "./overflow";
import { pseudo } from "./pseudo";

i18n.addResourceBundle("zz", "translation", pseudo);

const LAYOUTS = [
  { name: "phone 320", width: 320, mobile: true, fontSize: "106.25%" },
  { name: "phone 320 large text", width: 320, mobile: true, fontSize: "138%" },
  { name: "phone 360", width: 360, mobile: true, fontSize: "106.25%" },
  { name: "desktop minimum", width: 720, mobile: false, fontSize: "81.25%" },
] as const;

let root: Root | null = null;

const settle = () => new Promise((resolve) => setTimeout(resolve, 150));

async function click(selector: string, index = 0) {
  const element = document.querySelectorAll<HTMLElement>(selector)[index];
  if (!element) throw new Error(`nothing matches ${selector} [${index}]`);
  element.click();
  await settle();
}

async function open(connected: boolean, mobile: boolean) {
  window.__SLOT2SYNC_MOBILE__ = mobile;
  mockBackend({ connected });
  const container = document.body.appendChild(document.createElement("div"));
  container.id = "root";
  root = createRoot(container);
  root.render(<App />);
  await settle();
  await settle();
}

/** Unmounts and waits for the listeners to unregister while the mocked backend is still there. */
async function close() {
  root?.unmount();
  root = null;
  await settle();
  document.body.innerHTML = "";
  clearMocks();
}

async function closeDialog() {
  await click("dialog[open] .dialog-close, dialog[open] .dialog-footer button");
  await new Promise((resolve) => setTimeout(resolve, 400));
}

/** Records every screen that overflows instead of stopping at the first one. */
function check(screen: string, report: string[]) {
  report.push(...horizontalOverflows().map((problem) => `[${screen}] ${problem}`));
}

async function walk(compact: boolean): Promise<string[]> {
  const report: string[] = [];
  const main = compact ? ".tab-bar-item" : ".sidebar-item";

  check("overview", report);
  await click(".update-notice");
  check("update dialog", report);
  await closeDialog();
  await click(".emulator-tile");
  check("emulator", report);
  for (const button of document.querySelectorAll<HTMLElement>(".content button.button")) {
    if (button.dataset.variant !== "destructive") continue;
    button.click();
    await settle();
    check("remove emulator dialog", report);
    await closeDialog();
  }
  await click(main, 0);
  await click(".overview .banner-actions button");
  check("conflicts", report);
  await click(main, compact ? 1 : 1);
  check("activity", report);
  await click(main, compact ? 2 : document.querySelectorAll(main).length - 1);
  for (const [index, name] of ["general", "sync", "notifications", "storage"].entries()) {
    if (compact) {
      if (index > 0) await click(".toolbar-back");
      check("settings list", report);
      await click(".settings-list button", index);
    } else {
      await click(".settings-sections .segmented-option", index);
    }
    check(`settings ${name}`, report);
  }
  for (const index of [...document.querySelectorAll(".settings-panel button")].keys()) {
    const button = document.querySelectorAll<HTMLButtonElement>(".settings-panel button")[index];
    button.click();
    await settle();
    if (document.querySelector("dialog[open]")) {
      check(`settings dialog ${index}`, report);
      await closeDialog();
    }
  }
  await click(main, 0);
  await click(".emulator-tile-add");
  check("add emulator", report);
  return report;
}

afterEach(async () => {
  await close();
  localStorage.clear();
});

describe.each(["en", "pt", "zz"])("no horizontal overflow in %s", (language) => {
  it.each(LAYOUTS)("$name", async ({ width, mobile, fontSize }) => {
    await page.viewport(width, 800);
    document.documentElement.style.fontSize = fontSize;
    await i18n.changeLanguage(language);

    await open(false, mobile);
    const login: string[] = [];
    check("login", login);
    await close();

    await open(true, mobile);
    const report = [...login, ...(await walk(width < 700))];

    expect([...new Set(report)]).toEqual([]);
  });
});
