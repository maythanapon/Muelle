import type { Design } from "@/lib/mascot.js";
import { ask, readMascot, type Mascot } from "./mascot-api";
import { copyFrom, rest } from "./mascot-feedback";
import { sprite } from "./mascot-sprite";

/** Long enough to look at the picture before its message, as in the app. */
const TURN_AFTER = 4200;
const MAX_MESSAGE = 80;
const MAX_FROM = 24;
/** A cell of the saved picture, in pixels. */
const CELL = 8;

/** What came in a link is only ever shown as text, and short. */
const tidy = (text: string | null, most: number) =>
  [...(text ?? "").replace(/[\p{C}\s]+/gu, " ").trim()].slice(0, most).join("");

const look = (design: Design) => {
  const pose = sprite(design, "happy");
  return `--w: ${pose.width}; --h: ${pose.height}; background-image: url(${pose.toDataURL()})`;
};

export interface PostcardStudio {
  write(mascot: Mascot): void;
}

/** The dialog where a postcard is written. A sent one is an address: its
 *  mascot and place go in the query, which draws the link's preview, and what
 *  it says after the #, which never reaches a server. */
export function initPostcardStudio(root: HTMLElement): PostcardStudio {
  const dialog = root.querySelector<HTMLDialogElement>("[data-postcard]") as HTMLDialogElement;
  const find = <T extends HTMLElement>(name: string) =>
    dialog.querySelector<T>(`[data-${name}]`) as T;
  const post = find<HTMLButtonElement>("mail-post");
  const hint = find("mail-hint");
  const form = find<HTMLFormElement>("card-form");
  const say = form.elements.namedItem("say") as HTMLTextAreaElement;
  const from = form.elements.namedItem("from") as HTMLInputElement;
  const copy = find("card-copy");
  const note = find("card-note");
  let mascot: Mascot | null = null;
  let turning = 0;

  const place = () =>
    form.querySelector<HTMLInputElement>('[name="to"]:checked') as HTMLInputElement;

  const turn = (back: boolean) => {
    clearTimeout(turning);
    post.toggleAttribute("data-back", back);
  };
  const describe = () => {
    const open = post.dataset.open !== undefined;
    hint.textContent = "Open me";
    post.setAttribute(
      "aria-label",
      open
        ? `Postcard from ${find("mail-title").textContent}: ${find("mail-message").textContent} Turn it over`
        : "Open the envelope",
    );
  };

  /** Puts the form's words and place on the card. */
  const draw = () => {
    if (!mascot) return;
    const { title = "", message = "", picture = "" } = place().dataset;
    say.placeholder = message;
    find("mail-title").textContent = title;
    find("mail-message").textContent = tidy(say.value, MAX_MESSAGE) || message;
    const sender = tidy(from.value, MAX_FROM);
    find("mail-note").textContent = sender ? `From ${sender}` : `From ${mascot.design.name}`;
    for (const name of ["mail-scene", "card-sky"])
      find(name).style.backgroundImage = `url(${picture})`;
    rest(copy);
    note.textContent = "";
    describe();
  };

  const show = (next: Mascot, received: boolean) => {
    mascot = next;
    const style = look(next.design);
    dialog
      .querySelectorAll<HTMLElement>("[data-mail-mascot]")
      .forEach((node) => (node.style.cssText = style));
    dialog.toggleAttribute("data-received", received);
    find("card-reply").hidden = !received;
    find("card-title").textContent = received
      ? `${next.design.name} brought you a postcard`
      : `Send ${next.design.name} on a trip`;
    find("card-lead").textContent = received
      ? "Someone wrote it for you. Open the envelope."
      : "Pick a place and write a line. It arrives in an envelope, and whoever has the link opens it.";
    find<HTMLAnchorElement>("card-use").href = `muelle://mascot/${next.id}`;
    turn(false);
    post.toggleAttribute("data-open", !received);
    draw();
    if (!dialog.open) dialog.showModal();
  };

  const address = () => {
    const card = new URLSearchParams({ pet: mascot?.id ?? "", card: place().value });
    const words = new URLSearchParams();
    const message = tidy(say.value, MAX_MESSAGE);
    const sender = tidy(from.value, MAX_FROM);
    if (message) words.set("say", message);
    if (sender) words.set("from", sender);
    return `${location.origin}${location.pathname}?${card}${words.size ? `#${words}` : ""}`;
  };

  const picture = (source: string) =>
    new Promise<HTMLImageElement>((done, fail) => {
      const image = new Image();
      image.onload = () => done(image);
      image.onerror = fail;
      image.src = source;
    });
  /** The side with the view, as large as it is worth sharing. */
  const save = async () => {
    if (!mascot) return;
    const { design } = mascot;
    const { value } = place();
    const [paper, scene] = await Promise.all([
      picture(dialog.dataset.front ?? ""),
      picture(place().dataset.picture ?? ""),
    ]);
    const canvas = document.createElement("canvas");
    canvas.width = 120 * CELL;
    canvas.height = 92 * CELL;
    const context = canvas.getContext("2d");
    if (!context) throw new Error("No canvas to draw the postcard on.");
    context.imageSmoothingEnabled = false;
    context.scale(CELL, CELL);
    context.drawImage(paper, 0, 0, 120, 92);
    context.drawImage(scene, 4, 4, 112, 84);
    const pose = sprite(design, "happy");
    context.drawImage(pose, 60 - pose.width / 2, 86 - pose.height);
    const link = document.createElement("a");
    link.download = `muelle-postcard-${value}.png`;
    link.href = canvas.toDataURL("image/png");
    link.click();
  };

  post.addEventListener("click", () => {
    if (post.dataset.open === undefined) {
      post.dataset.open = "";
      turning = window.setTimeout(() => turn(true), TURN_AFTER);
      describe();
    } else turn(post.dataset.back === undefined);
  });
  form.addEventListener("input", ({ target }) => {
    draw();
    // The side that changed is the one to look at.
    turn((target as HTMLInputElement).name !== "to");
  });
  form.addEventListener("submit", async (event) => {
    event.preventDefault();
    const link = address();
    note.textContent = (await copyFrom(copy, link))
      ? "Send it to someone. It opens as an envelope."
      : link;
  });
  find("card-save").addEventListener("click", () => {
    save().catch(() => (note.textContent = "The picture could not be saved. Try again."));
  });
  find("card-back").addEventListener("click", () => {
    if (!mascot) return;
    form.reset();
    show(mascot, false);
  });
  dialog.addEventListener("close", () => {
    turn(false);
    if (new URLSearchParams(location.search).has("card"))
      history.replaceState(null, "", location.pathname);
  });

  const arrive = async () => {
    const card = new URLSearchParams(location.search);
    const words = new URLSearchParams(location.hash.slice(1));
    const id = card.get("pet");
    if (!id || !card.has("card")) return;
    const found = await ask({ id }).then(
      (value) => readMascot<Mascot>(value),
      () => null,
    );
    if (!found) return;
    form.reset();
    const to = [...form.querySelectorAll<HTMLInputElement>('[name="to"]')].find(
      (one) => one.value === card.get("card"),
    );
    if (to) to.checked = true;
    say.value = tidy(words.get("say"), MAX_MESSAGE);
    from.value = tidy(words.get("from"), MAX_FROM);
    show(found, true);
  };
  void arrive();

  return {
    write(next) {
      form.reset();
      show(next, false);
    },
  };
}
