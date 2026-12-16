import { clearMocks } from "@tauri-apps/api/mocks";
import { createRoot } from "react-dom/client";
import { expect, it } from "vitest";
import { page } from "vitest/browser";

import App from "../../src/App";
import i18n from "../../src/i18n";
import "../../src/styles/base.css";
import "../../src/styles/tokens.css";
import { mockBackend } from "./backend";

const settle = () => new Promise((resolve) => setTimeout(resolve, 300));

function lines(element: Element): number {
  const range = document.createRange();
  range.selectNodeContents(element);
  return new Set([...range.getClientRects()].map((rect) => Math.round(rect.top))).size;
}

it("keeps short titles whole on the narrowest phone with large text", async () => {
  await page.viewport(320, 800);
  document.documentElement.style.fontSize = "138%";
  await i18n.changeLanguage("pt");
  window.__SLOT2SYNC_MOBILE__ = true;
  mockBackend({ connected: true });
  const root = createRoot(document.body.appendChild(document.createElement("div")));
  root.render(<App />);
  await settle();

  document.querySelectorAll<HTMLElement>(".tab-bar-item")[2].click();
  await settle();
  expect(lines(document.querySelector(".page-title")!)).toBe(1);

  root.unmount();
  await settle();
  clearMocks();
});
