/** Things "back" closes before it leaves the screen: dialogs, selection modes. */
type BackStep = () => void;

const steps: BackStep[] = [];
const listeners = new Set<() => void>();

const notify = () => listeners.forEach((listener) => listener());

export function addBackStep(step: BackStep): () => void {
  steps.push(step);
  notify();
  return () => {
    const index = steps.lastIndexOf(step);
    if (index >= 0) steps.splice(index, 1);
    notify();
  };
}

export function topBackStep(): BackStep | undefined {
  return steps[steps.length - 1];
}

export function subscribeBackSteps(listener: () => void): () => void {
  listeners.add(listener);
  return () => listeners.delete(listener);
}
