import { clearMocks, mockIPC } from "@tauri-apps/api/mocks";
import { createRoot, type Root } from "react-dom/client";
import { afterEach, describe, expect, it } from "vitest";

import { LoginScreen } from "../src/components/LoginScreen";
import i18n from "../src/i18n";
import type { ProviderKind } from "../src/types/ipc";

let root: Root | null = null;
let commands: string[] = [];

const settle = () => new Promise((resolve) => setTimeout(resolve, 300));

async function open(available: ProviderKind[]) {
  await i18n.changeLanguage("en");
  window.__SLOT2SYNC_MOBILE__ = false;
  commands = [];
  mockIPC((command) => {
    commands.push(command);
    return command === "get_available_providers" ? available : null;
  });
  root = createRoot(document.body.appendChild(document.createElement("div")));
  root.render(<LoginScreen initialDeviceName="pc" onConnected={() => {}} />);
  await settle();
}

const offered = () =>
  [...document.querySelectorAll<HTMLInputElement>("input[name='provider']")].map((i) => i.value);

afterEach(async () => {
  root?.unmount();
  root = null;
  await settle();
  clearMocks();
  document.body.replaceChildren();
});

describe("storage providers on sign-in", () => {
  it("lists only what the build can connect to", async () => {
    await open(["google_drive"]);
    expect(offered()).toEqual(["google_drive", "local_folder"]);
  });

  it("lists another provider once the build has its client", async () => {
    await open(["google_drive", "dropbox"]);
    expect(offered()).toEqual(["google_drive", "dropbox", "local_folder"]);
  });
});

describe("privacy policy", () => {
  it("opens from the sign-in screen", async () => {
    await open(["google_drive"]);
    const link = document.querySelector<HTMLButtonElement>(".login-policy");
    expect(link?.textContent).toBe("Privacy policy");

    link?.click();
    await settle();

    expect(commands).toContain("open_privacy_policy");
  });
});
