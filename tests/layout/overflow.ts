const TOLERANCE = 1;

function describe(element: Element): string {
  const classes = typeof element.className === "string" ? element.className.trim() : "";
  const text = element.textContent?.trim().slice(0, 30) ?? "";
  return `${element.tagName.toLowerCase()}.${classes.split(/\s+/).join(".")} "${text}"`;
}

/** What reaches furthest past the container, boxes and text alike, to name the culprit. */
function widest(container: HTMLElement): string {
  const limit = container.getBoundingClientRect().left + container.clientWidth;
  const range = document.createRange();
  const walker = document.createTreeWalker(
    container,
    NodeFilter.SHOW_ELEMENT | NodeFilter.SHOW_TEXT,
  );
  let culprit = "a margin or a pseudo-element";
  let excess = TOLERANCE;
  for (let node = walker.nextNode(); node; node = walker.nextNode()) {
    const element = node instanceof Element ? node : node.parentElement!;
    if (element.closest(".visually-hidden")) continue;
    range.selectNode(node);
    const beyond = range.getBoundingClientRect().right - limit;
    if (beyond > excess) [culprit, excess] = [describe(element), beyond];
  }
  const spill = container.scrollWidth - container.clientWidth;
  return `${culprit}, ${spill}px wider`;
}

function isClipped(element: Element): boolean {
  for (let node = element.parentElement; node; node = node.parentElement) {
    if (getComputedStyle(node).overflowX !== "visible") return true;
  }
  return false;
}

/** Elements that widen the page, scroll sideways or cut text that is not meant to be truncated. */
export function horizontalOverflows(): string[] {
  const found: string[] = [];
  const width = document.documentElement.clientWidth;

  for (const element of document.querySelectorAll<HTMLElement>("body *")) {
    if (element.closest(".visually-hidden, [inert], svg, input, textarea, select")) continue;
    const rect = element.getBoundingClientRect();
    if (rect.width === 0 || rect.height === 0) continue;

    const style = getComputedStyle(element);
    const spills = element.scrollWidth - element.clientWidth > TOLERANCE;

    if (rect.right > width + TOLERANCE && !isClipped(element)) {
      found.push(`past the edge by ${Math.round(rect.right - width)}px: ${describe(element)}`);
    } else if (spills && (style.overflowX === "auto" || style.overflowX === "scroll")) {
      if (!element.matches("[data-scroll-x]")) {
        found.push(`scrolls sideways: ${describe(element)} because of ${widest(element)}`);
      }
    } else if (spills && style.overflowX === "hidden") {
      const intentional =
        style.textOverflow === "ellipsis" &&
        element.matches(".truncate, .emulator-path, .row-path");
      if (!intentional) found.push(`cut off: ${describe(element)}`);
    }
  }
  return found;
}
