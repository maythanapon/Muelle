import { MeadowRenderer } from "./meadow/renderer";

/** When the mockup has landed (see `hero.ts`): the meadow grows around it. */
const MOCKUP_LANDS_MS = 1500;

/** Grows the hero's meadow once the page has nothing more urgent to do. */
export function initWildflowerMeadow(selector = "[data-wildflower-meadow]") {
  const grow = () => {
    for (const canvas of document.querySelectorAll<HTMLCanvasElement>(selector)) {
      if (canvas.dataset.meadowInit) continue;
      canvas.dataset.meadowInit = "true";
      new MeadowRenderer(
        canvas,
        canvas.parentElement?.querySelector<HTMLElement>(".window") ?? null,
      );
    }
  };
  const settle = () => {
    const wait = Math.max(0, MOCKUP_LANDS_MS - performance.now());
    window.setTimeout(
      () =>
        "requestIdleCallback" in window ? requestIdleCallback(grow, { timeout: 1000 }) : grow(),
      wait,
    );
  };
  if (document.readyState === "complete") settle();
  else window.addEventListener("load", settle, { once: true });
}
