import { tell, type Mascot } from "./mascot-api";

const STORE = "muelle-likes";

function liked(): Set<string> {
  try {
    const all: unknown = JSON.parse(localStorage.getItem(STORE) ?? "[]");
    return new Set(Array.isArray(all) ? all.filter((id) => typeof id === "string") : []);
  } catch {
    return new Set();
  }
}

/** The list is kept for a minute before it reaches the page (`api/mascots.ts`),
 *  so a reload may bring a count from before the press: until that copy
 *  expires, the one the gallery answered then is the good one. */
const RECENT = "muelle-likes-recent";
const RECENT_FOR = 90_000;

function recent(): Record<string, { likes: number; at: number }> {
  try {
    const all: unknown = JSON.parse(localStorage.getItem(RECENT) ?? "{}");
    if (typeof all !== "object" || all === null) return {};
    return Object.fromEntries(
      Object.entries(all).filter(
        ([, one]) => Number.isInteger(one?.likes) && Math.abs(Date.now() - one.at) < RECENT_FOR,
      ),
    );
  } catch {
    return {};
  }
}

/** A random number of this browser's own, so that two devices on the same
 *  connection count as two. Without storage, the connection counts as one. */
function device(): string | undefined {
  const STORED = "muelle-device";
  try {
    const known = localStorage.getItem(STORED);
    if (known) return known;
    const made = crypto.randomUUID();
    localStorage.setItem(STORED, made);
    return made;
  } catch {
    return undefined;
  }
}

const people = new Intl.NumberFormat("en", { notation: "compact" });

export interface Likes {
  /** Makes `button` the heart of `mascot`. */
  bind(button: HTMLButtonElement, mascot: Mascot): void;
}

/** The hearts of the page, and who presses "Use in Muelle". */
export function initLikes(root: HTMLElement): Likes {
  const mine = liked();
  const shown = new WeakMap<HTMLButtonElement, Mascot>();
  const show = (button: HTMLButtonElement, { id, design, likes = 0 }: Mascot) => {
    const on = mine.has(id);
    button.setAttribute("aria-pressed", String(on));
    button.setAttribute(
      "aria-label",
      `Like ${design.name}, ${likes} ${likes === 1 ? "like" : "likes"}`,
    );
    const count = button.querySelector("[data-count]");
    if (count) count.textContent = people.format(likes);
  };
  const showAll = (mascot: Mascot) => {
    root.querySelectorAll<HTMLButtonElement>("[data-like]").forEach((button) => {
      const other = shown.get(button);
      if (other?.id !== mascot.id) return;
      other.likes = mascot.likes;
      show(button, other);
    });
  };

  const waiting = new Set<string>();
  root.addEventListener("click", async (event) => {
    const button = (event.target as Element).closest<HTMLButtonElement>("[data-like]");
    const mascot = button && shown.get(button);
    if (!button || !mascot || waiting.has(mascot.id)) return;
    const { id, likes = 0 } = mascot;
    const on = !mine.has(id);
    const set = (now: boolean, count: number) => {
      if (now) mine.add(id);
      else mine.delete(id);
      showAll({ ...mascot, likes: Math.max(0, count) });
    };
    // Shown at once, and put back if it was not kept.
    waiting.add(id);
    set(on, likes + (on ? 1 : -1));
    if (on) {
      button.dataset.pop = "";
      button.addEventListener("animationend", () => delete button.dataset.pop, { once: true });
    }
    try {
      const answer = await tell({ action: "like", id, device: device(), on });
      const now = Number(answer.likes) || 0;
      set(on, now);
      try {
        localStorage.setItem(STORE, JSON.stringify([...mine]));
        const counts = { ...recent(), [id]: { likes: now, at: Date.now() } };
        localStorage.setItem(RECENT, JSON.stringify(counts));
      } catch {
        // The gallery has it; only this browser will not remember.
      }
    } catch {
      set(!on, likes);
    }
    waiting.delete(id);
  });

  root.addEventListener("click", (event) => {
    const use = (event.target as Element).closest<HTMLAnchorElement>('a[href^="muelle://mascot/"]');
    // Counting is not worth an error in the way.
    const id = use?.href.split("/").pop();
    if (id) tell({ action: "use", id, device: device() }).catch(() => undefined);
  });

  return {
    bind(button, mascot) {
      // Before the database counts them there is nothing to press.
      button.hidden = mascot.likes === undefined;
      if (!button.hidden) mascot.likes = recent()[mascot.id]?.likes ?? mascot.likes;
      shown.set(button, mascot);
      show(button, mascot);
    },
  };
}
