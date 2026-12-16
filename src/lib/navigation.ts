export type Route =
  | { name: "overview" }
  | { name: "emulator"; emulator: string }
  | { name: "conflicts"; emulator: string | null }
  | { name: "activity" }
  | { name: "settings" };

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
    default:
      return [OVERVIEW, next];
  }
}

export function routeKey(route: Route): string {
  return route.name === "emulator" ? `emulator:${route.emulator}` : route.name;
}

/** Returns true to hold a navigation; the guard calls `proceed` if the person confirms. */
export type LeaveGuard = (proceed: () => void) => boolean;
