import { COLUMNS, FACES, mainColor, type Design, type Face } from "@/lib/mascot.js";
import {
  ask,
  keepSent,
  readMascot,
  sentFromHere,
  tell,
  type Mascot,
  type Reviewed,
  type Sent,
  type Status,
} from "./mascot-api";
import { copyFrom, isSure, rest, tellOn } from "./mascot-feedback";
import { initLikes } from "./mascot-likes";
import { initPlayground } from "./mascot-playground";
import { initPostcardStudio } from "./mascot-postcard";
import { createTheatre, showPose, type Actor } from "./mascot-stage";
import { initSubmit } from "./mascot-submit";

const STATUS: Record<Status, string> = {
  pending: "In review",
  approved: "Approved",
  rejected: "Not approved",
  reported: "Reported",
};
const date = new Intl.DateTimeFormat("en", { year: "numeric", month: "short", day: "2-digit" });
const size = (design: Design) => `${COLUMNS} × ${design.body.length}`;
const link = (id: string) => `https://muelle.crafter.run/mascots?pet=${id}`;

export function initMascots() {
  const root = document.querySelector<HTMLElement>("[data-mascots]");
  if (!root) return;
  const find = <T extends Element>(name: string, from: ParentNode = root) =>
    from.querySelector<T>(`[data-${name}]`) as T;
  const list = find<HTMLElement>("list");
  const form = find<HTMLFormElement>("search");
  const status = find<HTMLElement>("status");
  const more = find<HTMLButtonElement>("more");
  const total = find<HTMLElement>("total");
  const detail = find<HTMLDialogElement>("detail");
  const theatre = createTheatre();
  const likes = initLikes(root);
  const studio = initPostcardStudio(root);
  const playground = initPlayground(root, studio.write);
  const copyOf = (name: string) =>
    find<HTMLTemplateElement>(name).content.firstElementChild?.cloneNode(true) as HTMLElement;

  const swatches = (place: HTMLElement, design: Design, named = false) => {
    place.replaceChildren(
      ...Object.values(design.palette).map((color) => {
        const item = document.createElement("li");
        item.style.setProperty("--swatch", color);
        if (named) item.textContent = color;
        return item;
      }),
    );
  };

  // ------------------------------------------------------------ One mascot

  let shownId = "";
  let shownMascot: Mascot | null = null;
  const faces = find<HTMLElement>("faces", detail);
  const open = (mascot: Mascot, review?: Reviewed) => {
    const { id, design, author, created } = mascot;
    shownId = id;
    shownMascot = mascot;
    const part = <T extends Element>(name: string) => find<T>(name, detail);
    part("detail-name").textContent = design.name;
    part("detail-author").textContent = author ? `by ${author}` : "Anonymous";
    part("detail-size").textContent = `${size(design)} px`;
    part("detail-colors").textContent = String(Object.keys(design.palette).length);
    part("detail-date").textContent = date.format(new Date(created));
    likes.bind(part<HTMLButtonElement>("like"), mascot);
    part<HTMLElement>("detail-used").hidden = mascot.uses === undefined;
    part("detail-uses").textContent = `${mascot.uses} ${mascot.uses === 1 ? "person" : "people"}`;
    part("detail-id").textContent = id.slice(0, 8);
    swatches(part("detail-palette"), design, true);
    const actor = theatre.enter(part<HTMLCanvasElement>("detail-stage"), design);
    actor.greet();
    const choose = (chosen: Element, face: Face | null) => {
      faces
        .querySelectorAll("button")
        .forEach((one) => one.setAttribute("aria-pressed", String(one === chosen)));
      actor.keep(face);
    };
    faces.replaceChildren(
      ...[null, ...FACES].map((face) => {
        const button = document.createElement("button");
        button.type = "button";
        const canvas = document.createElement("canvas");
        canvas.setAttribute("aria-hidden", "true");
        showPose(canvas, design, face ?? "neutral");
        button.append(canvas, face ?? "live");
        button.setAttribute("aria-pressed", String(face === null));
        button.addEventListener("click", () => choose(button, face));
        return button;
      }),
    );

    const panel = part<HTMLElement>("review");
    panel.hidden = !review;
    part<HTMLElement>("detail-actions").hidden = Boolean(review);
    if (review) {
      const chip = part<HTMLElement>("review-status");
      chip.textContent = STATUS[review.status];
      chip.dataset.state = review.status;
      part("review-reports").textContent = String(review.reports);
      part("review-feedback").textContent = review.feedback || "None yet";
    }
    part<HTMLAnchorElement>("detail-use").href = `muelle://mascot/${id}`;
    note("");
    rest(part<HTMLElement>("detail-copy"));
    const report = part<HTMLButtonElement>("report");
    rest(report);
    report.disabled = false;
    if (!detail.open) detail.showModal();
  };
  const note = (text: string) => (find("detail-note", detail).textContent = text);
  find<HTMLElement>("detail-copy", detail).addEventListener("click", async ({ currentTarget }) => {
    const copied = await copyFrom(currentTarget as HTMLElement, link(shownId));
    note(copied ? "" : link(shownId));
  });
  find<HTMLButtonElement>("report", detail).addEventListener("click", async ({ currentTarget }) => {
    const button = currentTarget as HTMLButtonElement;
    const id = shownId;
    if (!isSure(button, "Press again to report it")) return;
    button.disabled = true;
    tellOn(button, "busy", "Reporting…");
    const sent = await tell({ action: "report", id }).then(
      () => true,
      () => false,
    );
    // Another one may be open by now.
    if (shownId !== id) return;
    button.disabled = sent;
    if (sent) tellOn(button, "done", "Reported. Thank you, we will look at it.");
    else tellOn(button, "wrong", "Not sent. Try again", 4000);
  });

  find<HTMLElement>("detail-post", detail).addEventListener("click", () => {
    const mascot = shownMascot;
    detail.close();
    if (mascot) studio.write(mascot);
  });

  // A page cannot know whether an app opens its link: it loses the focus if so.
  const help = find<HTMLDialogElement>("use-help");
  root.addEventListener("click", (event) => {
    const use = (event.target as Element).closest<HTMLAnchorElement>('a[href^="muelle:"]');
    if (!use) return;
    tellOn(use, "busy", "Opening Muelle…");
    let left = false;
    const leave = () => (left = true);
    addEventListener("blur", leave, { once: true });
    window.setTimeout(() => {
      removeEventListener("blur", leave);
      rest(use);
      if (left || document.hidden || help.open) return;
      const code = find<HTMLInputElement>("use-link", help);
      code.value = link(use.href.split("/").pop() ?? "");
      rest(find<HTMLElement>("use-copy", help));
      help.showModal();
    }, 1800);
  });
  find<HTMLElement>("use-copy", help).addEventListener("click", async ({ currentTarget }) => {
    const code = find<HTMLInputElement>("use-link", help);
    if (!(await copyFrom(currentTarget as HTMLElement, code.value))) code.select();
  });
  detail.addEventListener("close", () => {
    shownId = "";
    theatre.leave(find("detail-stage", detail));
    if (location.search || location.hash) history.replaceState(null, "", location.pathname);
  });
  root.querySelectorAll("dialog").forEach((dialog) => {
    dialog.addEventListener("click", (event) => {
      const target = event.target as Element;
      if (target === dialog || target.closest("[data-close]")) dialog.close();
    });
  });

  // ----------------------------------------------------------- The gallery

  const card = (mascot: Mascot) => {
    const { id, design, author } = mascot;
    const item = copyOf("card");
    item.style.setProperty("--own", mainColor(design));
    const name = find<HTMLButtonElement>("name", item);
    name.textContent = design.name;
    find("author", item).textContent = author ? `by ${author}` : "Anonymous";
    find("size", item).textContent = size(design);
    swatches(find("palette", item), design);
    likes.bind(find<HTMLButtonElement>("like", item), mascot);
    const use = find<HTMLAnchorElement>("use", item);
    use.href = `muelle://mascot/${id}`;
    use.setAttribute("aria-label", `Use ${design.name} in Muelle`);
    const actor: Actor = theatre.enter(find<HTMLCanvasElement>("stage", item), design);
    item.addEventListener("pointerenter", () => actor.greet());
    name.addEventListener("focus", () => actor.greet());
    name.addEventListener("click", () => {
      history.replaceState(null, "", `?pet=${id}`);
      open(mascot);
    });
    return item;
  };

  const say = (text: string) => {
    status.textContent = text;
    status.hidden = !text;
  };
  const shown = new Set<string>();
  let last: string | null = null;
  // The cards on screen are not yet those of the search and the order chosen.
  let stale = true;
  let request = new AbortController();
  const load = async (fresh: boolean) => {
    stale ||= fresh;
    request.abort();
    request = new AbortController();
    const { signal } = request;
    const wanted = String(new FormData(form).get("q") ?? "").trim();
    const sort = String(new FormData(form).get("sort") ?? "");
    more.disabled = true;
    if (!fresh) more.textContent = "Loading…";
    list.setAttribute("aria-busy", "true");
    try {
      const prioritizePopular = fresh && !wanted && !sort;
      const [page, popular] = await Promise.all([
        ask(
          {
            ...(wanted && { q: wanted }),
            ...(sort
              ? { sort, skip: String(fresh ? 0 : shown.size) }
              : !fresh && last && { before: last }),
          },
          signal,
        ),
        prioritizePopular
          ? ask({ sort: "liked", skip: "0" }, signal).catch(() => null)
          : Promise.resolve(null),
      ]);
      if (fresh) {
        list.querySelectorAll("canvas").forEach((canvas) => theatre.leave(canvas));
        list.replaceChildren();
        shown.clear();
        stale = false;
      }
      const arrived: Mascot[] = [];
      if (prioritizePopular && popular?.mascots) {
        for (const value of popular.mascots) {
          const mascot = readMascot<Mascot>(value);
          if (!mascot || (mascot.likes ?? 0) <= 3 || shown.has(mascot.id)) continue;
          shown.add(mascot.id);
          arrived.push(mascot);
          list.append(card(mascot));
        }
      }
      for (const value of page.mascots) {
        last = value.created;
        const mascot = readMascot<Mascot>(value);
        if (!mascot || shown.has(mascot.id)) continue;
        shown.add(mascot.id);
        arrived.push(mascot);
        const item = card(mascot);
        const marks = sort === "liked" ? mascot.likes : sort === "used" ? mascot.uses : 0;
        if (marks && !wanted && shown.size <= 3) item.dataset.rank = String(shown.size);
        list.append(item);
      }
      if (!wanted && !sort) playground.fill(arrived);
      more.hidden = !page.more;
      more.textContent = "Show more";
      if (!wanted) {
        total.textContent = String(page.total);
        total.setAttribute("aria-label", `${page.total} mascots`);
        total.hidden = false;
      }
      say(
        list.childElementCount
          ? ""
          : wanted
            ? `Nothing matches “${wanted}”.`
            : "No mascots yet. Yours can be the first.",
      );
    } catch {
      if (signal.aborted) return;
      list.querySelectorAll(".is-ghost").forEach((ghost) => ghost.remove());
      more.hidden = false;
      more.textContent = "Try again";
      say("The gallery did not answer.");
    }
    more.disabled = false;
    list.removeAttribute("aria-busy");
  };

  // ------------------------------------------------- Sent from this browser

  const mine = find<HTMLElement>("mine");
  const showMine = async () => {
    const all = sentFromHere();
    mine.hidden = all.length === 0;
    const place = find<HTMLElement>("mine-list");
    const forget = (id: string) => {
      keepSent(sentFromHere().filter((one) => one.id !== id));
      void showMine();
    };
    const rows = await Promise.all(
      all.map(async (one: Sent) => {
        const row = copyOf("mine-row");
        showPose(find("mine-pose", row), one.design, "neutral");
        find("mine-name", row).textContent = one.design.name;
        const chip = find<HTMLElement>("mine-status", row);
        const text = find<HTMLElement>("mine-text", row);
        const act = find<HTMLButtonElement>("mine-act", row);
        const again = find<HTMLButtonElement>("mine-again", row);
        try {
          const { status: state, feedback } = await tell({
            action: "status",
            id: one.id,
            key: one.key,
          });
          chip.textContent = STATUS[state as Status];
          chip.dataset.state = state;
          text.textContent =
            state === "pending"
              ? "We look at every one before it appears."
              : state === "approved"
                ? "In the gallery."
                : feedback || "It does not fit the gallery.";
          again.hidden = state !== "rejected";
          act.textContent = state === "rejected" ? "Dismiss" : "Withdraw";
          act.setAttribute("aria-label", `${act.textContent} ${one.design.name}`);
          again.addEventListener("click", () => submit?.(one.design));
          act.addEventListener("click", async () => {
            if (state !== "rejected" && !isSure(act, "Press again to withdraw")) return;
            act.disabled = true;
            tellOn(act, "busy", "One moment…");
            try {
              if (state !== "rejected") await tell({ action: "remove", id: one.id, key: one.key });
              forget(one.id);
              if (state === "approved") void load(true);
            } catch {
              act.disabled = false;
              rest(act);
              text.textContent = "It was not withdrawn. Try again.";
            }
          });
        } catch (error) {
          const gone = error instanceof Error && error.message === "missing";
          chip.textContent = gone ? "Removed" : "Unknown";
          text.textContent = gone
            ? "It is no longer in the gallery."
            : "The gallery did not answer.";
          act.hidden = !gone;
          act.textContent = "Dismiss";
          act.addEventListener("click", () => forget(one.id));
        }
        return row;
      }),
    );
    place.replaceChildren(...rows);
  };

  const submit = initSubmit(theatre, () => void showMine());
  root
    .querySelectorAll("[data-open-submit]")
    .forEach((button) => button.addEventListener("click", () => submit?.()));
  const motion = find<HTMLButtonElement>("motion");
  motion.addEventListener("click", () => {
    const paused = motion.getAttribute("aria-pressed") !== "true";
    motion.setAttribute("aria-pressed", String(paused));
    theatre.pause(paused);
    playground.pause(paused);
  });

  let typing = 0;
  form.addEventListener("submit", (event) => {
    event.preventDefault();
    clearTimeout(typing);
    void load(true);
  });
  form.addEventListener("input", () => {
    clearTimeout(typing);
    typing = window.setTimeout(() => void load(true), 300);
  });
  find("sort").addEventListener("change", () => void load(true));
  more.addEventListener("click", () => void load(stale));

  const linked = async () => {
    // After the #, so that opening it never writes the key in a log.
    const review = new URLSearchParams(location.hash.slice(1)).get("review");
    const query = new URLSearchParams(location.search);
    // With a postcard, the studio opens it.
    const pet = query.has("card") ? null : query.get("pet");
    if (!review && !pet) return;
    try {
      const found = readMascot<Reviewed>(
        await (review ? tell({ action: "review", key: review }) : ask({ id: pet ?? "" })),
      );
      if (found) open(found, review ? found : undefined);
    } catch {
      say(review ? "That review link is not valid." : "That mascot is no longer in the gallery.");
    }
  };
  addEventListener("hashchange", () => void linked());
  void load(true).then(linked);
  void showMine();
}
