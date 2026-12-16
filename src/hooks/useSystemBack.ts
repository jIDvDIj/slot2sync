import { useEffect, useRef, useSyncExternalStore } from "react";

import { onBackButtonPress } from "@tauri-apps/api/app";

import { subscribeBackSteps, topBackStep } from "../lib/backSteps";
import { usePlatform } from "./usePlatform";

/**
 * Android's back button and gesture. Listens only while there is somewhere to go back to, so
 * that on the first screen the system leaves the app as usual.
 */
export function useSystemBack(pop?: () => void): void {
  const { isMobile } = usePlatform();
  const hasStep = useSyncExternalStore(subscribeBackSteps, () => topBackStep() !== undefined);
  const enabled = isMobile && (hasStep || pop !== undefined);

  const popRef = useRef(pop);
  useEffect(() => {
    popRef.current = pop;
  });

  useEffect(() => {
    if (!enabled) return;
    const listener = onBackButtonPress(() => {
      const step = topBackStep();
      if (step) step();
      else popRef.current?.();
    });
    return () => {
      void listener.then((handle) => handle.unregister());
    };
  }, [enabled]);
}
