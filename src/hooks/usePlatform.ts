declare global {
  interface Window {
    /** Set by `platform_info.rs` before the page loads. */
    __SLOT2SYNC_MOBILE__?: boolean;
  }
}

/** Platform the app runs on, known from the first render. */
export function usePlatform() {
  return { isMobile: window.__SLOT2SYNC_MOBILE__ === true };
}
