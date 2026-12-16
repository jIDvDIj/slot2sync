import { useEffect, useRef } from "react";

import { addBackStep } from "../lib/backSteps";

/** While active, the next "back" runs `step` instead of leaving the screen. */
export function useBackStep(active: boolean, step: () => void): void {
  const stepRef = useRef(step);
  useEffect(() => {
    stepRef.current = step;
  });

  useEffect(() => {
    if (!active) return;
    return addBackStep(() => stepRef.current());
  }, [active]);
}
