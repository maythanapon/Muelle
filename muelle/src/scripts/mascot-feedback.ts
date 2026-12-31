/** What a button says about itself: every press gets an answer where it was made. */

export type Mood = "busy" | "done" | "wrong" | "sure";
const resting = new WeakMap<HTMLElement, string>();
const timers = new WeakMap<HTMLElement, number>();

const labelOf = (button: HTMLElement) =>
  button.querySelector<HTMLElement>("[data-label]") ?? button;

/** Back to what it said at first. */
export function rest(button: HTMLElement) {
  clearTimeout(timers.get(button));
  delete button.dataset.mood;
  const label = resting.get(button);
  if (label !== undefined) labelOf(button).textContent = label;
}

/** Says `text`, for a while if `lasting` is given. */
export function tellOn(button: HTMLElement, mood: Mood, text: string, lasting?: number) {
  const label = labelOf(button);
  if (!resting.has(button)) resting.set(button, label.textContent?.trim() ?? "");
  clearTimeout(timers.get(button));
  button.dataset.mood = mood;
  label.textContent = text;
  if (lasting)
    timers.set(
      button,
      window.setTimeout(() => rest(button), lasting),
    );
}

/** Copies, and says on the button whether it could. */
export async function copyFrom(button: HTMLElement, text: string): Promise<boolean> {
  try {
    await navigator.clipboard.writeText(text);
    tellOn(button, "done", "Copied", 2500);
    return true;
  } catch {
    tellOn(button, "wrong", "Not copied", 2500);
    return false;
  }
}

/** Asks for a second press before what cannot be taken back. */
export function isSure(button: HTMLElement, question: string): boolean {
  if (button.dataset.mood === "sure") return true;
  tellOn(button, "sure", question, 4000);
  return false;
}
