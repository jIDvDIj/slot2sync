import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vitest";

import i18n from "../src/i18n";
import { ConflictsPage } from "../src/pages/ConflictsPage";
import type { Conflict, ConflictChoice } from "../src/types/ipc";

let root: Root | null = null;
let batches: ConflictChoice[][] = [];

const settle = () => new Promise((resolve) => setTimeout(resolve, 300));

const conflict = (relPath: string): Conflict => ({
  emulator: "PPSSPP",
  category: "saves",
  relPath,
  localMtimeMs: 2000,
  localSize: 1,
  localDevice: "pc",
  remoteMtimeMs: 1000,
  remoteSize: 1,
  remoteDevice: "phone",
  remoteFileId: relPath,
  localAbsPath: `/saves/${relPath}`,
  detectedAtMs: 3000,
  backupPath: null,
});

async function open(outcomes: Record<string, "ok" | "failed">) {
  await i18n.changeLanguage("en");
  window.__SLOT2SYNC_MOBILE__ = false;
  batches = [];
  mockIPC(
    (command, args) => {
      if (command !== "resolve_conflicts") return null;
      const { choices } = args as { choices: ConflictChoice[] };
      batches.push(choices);
      return choices.map(({ emulator, category, relPath }) => ({
        emulator,
        category,
        relPath,
        outcome: outcomes[relPath],
      }));
    },
    { shouldMockEvents: true },
  );
  root = createRoot(document.body.appendChild(document.createElement("div")));
  root.render(
    <ConflictsPage
      conflicts={Object.keys(outcomes).map(conflict)}
      loading={false}
      initialEmulator={null}
      compact={false}
      onResolved={() => Promise.resolve()}
      registerLeaveGuard={() => {}}
    />,
  );
  await settle();
}

const button = (label: RegExp, within: ParentNode = document) =>
  [...within.querySelectorAll("button")].find((b) => label.test(b.textContent ?? ""));

async function press(label: RegExp, within?: ParentNode) {
  const target = button(label, within);
  if (!target) throw new Error(`no button matches ${label}`);
  target.click();
  await settle();
}

const applyButton = () => document.querySelector<HTMLElement>(".conflicts-apply-bar button");

async function chooseAllLocalAndApply() {
  await press(/^use this device/i, document.querySelector(".conflicts-bulk")!);
  applyButton()!.click();
  await settle();
}

afterEach(async () => {
  root?.unmount();
  root = null;
  await settle();
  clearMocks();
  document.body.replaceChildren();
  vi.restoreAllMocks();
});

describe("resolving conflicts", () => {
  it("sends nothing until the confirmation is accepted", async () => {
    await open({ "a.srm": "ok" });

    await chooseAllLocalAndApply();

    expect(batches).toEqual([]);
  });

  it("sends each choice with the versions the user saw", async () => {
    await open({ "a.srm": "ok", "b.srm": "ok" });
    await chooseAllLocalAndApply();

    await press(/^apply$/i, document.querySelector("dialog[open]")!);

    expect(batches).toEqual([
      ["a.srm", "b.srm"].map((relPath) => ({
        emulator: "PPSSPP",
        category: "saves",
        relPath,
        keep: "local",
        localMtimeMs: 2000,
        remoteMtimeMs: 1000,
      })),
    ]);
  });

  it("keeps the choice only for the items that failed", async () => {
    await open({ "a.srm": "ok", "b.srm": "failed" });
    await chooseAllLocalAndApply();

    await press(/^apply$/i, document.querySelector("dialog[open]")!);
    applyButton()!.click();
    await settle();
    await press(/^apply$/i, document.querySelector("dialog[open]")!);

    expect(batches[1]?.map((c) => c.relPath)).toEqual(["b.srm"]);
  });
});
