import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import { AddEmulatorDialog } from "../src/components/AddEmulatorDialog";
import i18n from "../src/i18n";
import type { DiscoveredEmulator } from "../src/types/ipc";

let root: Root | null = null;
let added: unknown[] = [];

const settle = () => new Promise((resolve) => setTimeout(resolve, 300));

const found = (name: string, path: string | null, hasSaves: boolean): DiscoveredEmulator => ({
  name,
  profile: path
    ? {
        name,
        rootPath: path,
        savesPaths: ["saves"],
        configPaths: [],
        statePaths: ["states"],
        excludePatterns: [],
      }
    : null,
  source: "registry",
  hasSaves,
});

async function open(discovered: DiscoveredEmulator[], pickedFolder = "") {
  await i18n.changeLanguage("en");
  window.__SLOT2SYNC_MOBILE__ = false;
  added = [];
  mockIPC(
    (command, args) => {
      if (command === "discover_emulators") return discovered;
      if (command === "plugin:dialog|open") return pickedFolder;
      if (command === "add_emulator") added.push(args);
      return null;
    },
    { shouldMockEvents: true },
  );
  root = createRoot(document.body.appendChild(document.createElement("div")));
  root.render(<AddEmulatorDialog open existingNames={[]} onClose={() => {}} onAdded={() => {}} />);
  await settle();
}

const rowOf = (text: string) =>
  [...document.querySelectorAll<HTMLElement>(".form-row")].find((row) =>
    row.textContent?.includes(text),
  )!;

afterEach(async () => {
  root?.unmount();
  root = null;
  await settle();
  clearMocks();
  document.body.replaceChildren();
});

describe("adding a discovered emulator", () => {
  it("shows each installation and adds the chosen one", async () => {
    await open([
      found("RetroArch", "C:\\RetroArch-Win64", true),
      found("RetroArch", "D:\\Steam\\RetroArch", true),
    ]);

    rowOf("D:\\Steam\\RetroArch").querySelector("button")!.click();
    await settle();

    expect(rowOf("C:\\RetroArch-Win64")).toBeDefined();
    expect(added).toEqual([{ path: "D:\\Steam\\RetroArch", name: "RetroArch" }]);
  });

  it("can add an installed emulator that has no saves yet", async () => {
    await open([found("DuckStation", "C:\\Data\\DuckStation", false)]);

    rowOf("DuckStation").querySelector("button")!.click();
    await settle();

    expect(added).toEqual([{ path: "C:\\Data\\DuckStation", name: "DuckStation" }]);
  });

  it("asks for the folder when it is unknown", async () => {
    await open([found("RetroArch", null, false)], "E:\\Emu\\RetroArch");

    rowOf("RetroArch").querySelector("button")!.click();
    await settle();

    expect(added).toEqual([{ path: "E:\\Emu\\RetroArch", name: "RetroArch" }]);
  });
});
