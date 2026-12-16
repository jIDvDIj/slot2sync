import { clearMocks } from "@tauri-apps/api/mocks";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";
import { page } from "vitest/browser";

import App from "../src/App";
import "../src/i18n";
import { mockBackend } from "./layout/backend";

const system = vi.hoisted(() => ({ back: null as null | (() => void) }));

vi.mock("@tauri-apps/api/app", () => ({
  onBackButtonPress: (handler: () => void) => {
    system.back = handler;
    return Promise.resolve({
      unregister: () => {
        if (system.back === handler) system.back = null;
        return Promise.resolve();
      },
    });
  },
}));

let root: Root | null = null;

const settle = () => new Promise((resolve) => setTimeout(resolve, 500));

async function open({ mobile }: { mobile: boolean }) {
  await page.viewport(mobile ? 360 : 1000, 800);
  window.__SLOT2SYNC_MOBILE__ = mobile;
  mockBackend({ connected: true });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  root.render(<App />);
  await settle();
}

async function click(selector: string, index = 0) {
  const element = document.querySelectorAll<HTMLElement>(selector)[index];
  if (!element) throw new Error(`nothing matches ${selector} [${index}]`);
  element.click();
  await settle();
}

async function resolveConflicts() {
  const button = [...document.querySelectorAll<HTMLButtonElement>(".content button")].find(
    (candidate) => candidate.textContent?.startsWith("Resolve"),
  );
  if (!button) throw new Error("no button opens the conflicts");
  button.click();
  await settle();
}

async function systemBack() {
  if (!system.back) throw new Error("the system back button is not intercepted");
  system.back();
  await settle();
}

const heading = () => document.querySelector("h1")?.textContent;
const dialogOpen = () => document.querySelector("dialog[open]") !== null;

afterEach(async () => {
  root?.unmount();
  root = null;
  await settle();
  system.back = null;
  document.body.innerHTML = "";
  localStorage.clear();
  clearMocks();
});

describe("back button", () => {
  it("returns from an emulator at desktop width", async () => {
    await open({ mobile: false });
    await click(".emulator-tile");
    await click(".toolbar-back");
    expect(heading()).toBe("Overview");
    expect(document.querySelector(".toolbar-back")).toBeNull();
  });

  it("returns from conflicts to the screen that opened it", async () => {
    await open({ mobile: false });
    await click(".sidebar-item", 1);
    await resolveConflicts();
    expect(heading()).toBe("Conflicts");
    await click(".toolbar-back");
    expect(heading()).toBe("Activity");
  });

  it("answers to Alt+Left on desktop", async () => {
    await open({ mobile: false });
    await click(".emulator-tile");
    window.dispatchEvent(new KeyboardEvent("keydown", { key: "ArrowLeft", altKey: true }));
    await settle();
    expect(heading()).toBe("Overview");
  });
});

describe("Android system back", () => {
  it("is left to the system on the overview", async () => {
    await open({ mobile: true });
    expect(system.back).toBeNull();
  });

  it("goes from a main destination to the overview", async () => {
    await open({ mobile: true });
    await click(".tab-bar-item", 2);
    await systemBack();
    expect(heading()).toBe("Overview");
    expect(system.back).toBeNull();
  });

  it("closes the open dialog before leaving the screen", async () => {
    await open({ mobile: true });
    await click(".emulator-tile-add");
    expect(dialogOpen()).toBe(true);
    await systemBack();
    expect(dialogOpen()).toBe(false);
    expect(system.back).toBeNull();
  });

  it("leaves selection mode in conflicts before popping the screen", async () => {
    await open({ mobile: true });
    await resolveConflicts();
    await click("button[aria-pressed]");
    await systemBack();
    expect(document.querySelector("button[aria-pressed='true']")).toBeNull();
    expect(heading()).toBe("Conflicts");
    await systemBack();
    expect(heading()).toBe("Overview");
  });
});

describe("leaner screens", () => {
  it("opens a settings section as a subpage on a phone", async () => {
    await open({ mobile: true });
    await click(".tab-bar-item", 2);
    expect(document.querySelector(".settings-panel")).toBeNull();
    await click(".settings-list button", 1);
    expect(heading()).toBe("Sync");
    await systemBack();
    expect(heading()).toBe("Settings");
    await systemBack();
    expect(heading()).toBe("Overview");
  });

  it("keeps the emulator details closed until asked", async () => {
    await open({ mobile: false });
    await click(".emulator-tile");
    expect(document.querySelector<HTMLDetailsElement>("details.disclosure")?.open).toBe(false);
  });

  it("offers bulk conflict actions only in selection mode on a phone", async () => {
    await open({ mobile: true });
    await resolveConflicts();
    expect(document.querySelectorAll(".conflicts-bulk button")).toHaveLength(1);
    await click("button[aria-pressed]");
    expect(document.querySelectorAll(".conflicts-bulk button").length).toBeGreaterThan(1);
  });
});

describe("automatic sync settings", () => {
  const switches = () => document.querySelectorAll(".settings-panel [role='switch']").length;

  it("offers only the startup trigger on a phone", async () => {
    await open({ mobile: true });
    await click(".tab-bar-item", 2);
    await click(".settings-list button", 1);
    expect(switches()).toBe(1);
  });

  it("offers the emulator triggers on desktop", async () => {
    await open({ mobile: false });
    await click(".sidebar-item", document.querySelectorAll(".sidebar-item").length - 1);
    await click(".settings-sections .segmented-option", 1);
    expect(switches()).toBe(3);
  });
});
