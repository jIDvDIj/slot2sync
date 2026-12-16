export type SettingsSection = "general" | "sync" | "notifications" | "storage";

export type Route =
  | { name: "overview" }
  | { name: "emulator"; emulator: string }
  | { name: "conflicts"; emulator: string | null }
  | { name: "activity" }
  | { name: "settings"; section?: SettingsSection };

const OVERVIEW: Route = { name: "overview" };

/**
 * The screens from the overview down to the one on show. Going to a main destination or to an
 * emulator starts over from the overview; conflicts open on top of whatever asked for them.
 */
export function openRoute(stack: Route[], next: Route): Route[] {
  switch (next.name) {
    case "overview":
      return [next];
    case "conflicts": {
      const below = stack[stack.length - 1].name === "conflicts" ? stack.slice(0, -1) : stack;
      return [...below, next];
    }
    case "settings":
      return next.section ? [OVERVIEW, { name: "settings" }, next] : [OVERVIEW, next];
    default:
      return [OVERVIEW, next];
  }
}

export function routeKey(route: Route): string {
  if (route.name === "emulator") return `emulator:${route.emulator}`;
  if (route.name === "settings" && route.section) return `settings:${route.section}`;
  return route.name;
}

/** Returns true to hold a navigation; the guard calls `proceed` if the person confirms. */
export type LeaveGuard = (proceed: () => void) => boolean;
