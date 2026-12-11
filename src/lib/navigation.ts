export type Route =
  | { name: "overview" }
  | { name: "emulator"; emulator: string }
  | { name: "conflicts"; emulator: string | null }
  | { name: "activity" }
  | { name: "settings" };

export function routeKey(route: Route): string {
  return route.name === "emulator" ? `emulator:${route.emulator}` : route.name;
}

/** Returns true to hold a navigation; the guard calls `proceed` if the person confirms. */
export type LeaveGuard = (proceed: () => void) => boolean;
