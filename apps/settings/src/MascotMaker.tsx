import { useEffect, useRef, useState } from "react";
import {
  cancelMascot,
  createMascot,
  mascotCorrection,
  mascotInstructions,
  mascotMakers,
  openMascotGallery,
  publishedMascot,
  publishMascot,
  readMascot,
  unpublishMascot,
  type MadeMascot,
  type MascotPlace,
  type MascotDesign,
  type MascotMaker as Maker,
  type MascotProblem,
} from "./config";
import { Segmented } from "./controls";
import type { Texts } from "./i18n";
import { MascotPreview } from "./MascotPreview";
import { SettingIcon } from "./visuals";

/** Where something was asked: its answer is shown there. */
type Spot = "make" | "gallery" | "paste";
type Copied = "instructions" | "mascot" | "correction";
const NAMES: Record<Maker, string> = { claude: "Claude Code", codex: "Codex" };

/** The user describes a mascot and an AI of theirs draws it: at once with the
 *  ones on this PC, by copying and pasting with any other. Nothing changes on
 *  the Dock until they choose to use it. */
export function MascotMaker({
  t,
  saved,
  link,
  enabled,
  onUse,
}: {
  t: Texts;
  saved: MascotDesign | null;
  /** A mascot of the gallery to show, chosen on the site. */
  link: string | null;
  enabled: boolean;
  onUse: (made: MadeMascot) => void;
}) {
  const [makers, setMakers] = useState<Maker[] | null>(null);
  const [maker, setMaker] = useState<Maker>("claude");
  const [description, setDescription] = useState("");
  const [version, setVersion] = useState(1);
  const [working, setWorking] = useState(false);
  const [problem, setProblem] = useState<{
    spot: Spot;
    what: MascotProblem;
  } | null>(null);
  const [getting, setGetting] = useState<"" | "link" | "paste">("");
  const [draft, setDraft] = useState<MadeMascot | null>(null);
  const [pasted, setPasted] = useState("");
  const [copied, setCopied] = useState<{ what: Copied; done: boolean } | null>(
    null,
  );
  const [used, setUsed] = useState("");
  const [removing, setRemoving] = useState(false);
  const [place, setPlace] = useState<MascotPlace | null>(null);
  const [sending, setSending] = useState(false);
  const mounted = useRef(true);

  useEffect(() => {
    mounted.current = true;
    mascotMakers().then(
      (found) => {
        if (!mounted.current) return;
        setMakers(found);
        if (found.length) setMaker(found[0]);
      },
      () => {
        if (mounted.current) setMakers([]);
      },
    );
    // Leaving the section stops what would be thrown away.
    return () => {
      mounted.current = false;
      void cancelMascot().catch(() => {});
    };
  }, []);

  const wanted = description.trim();
  const fail = (spot: Spot, error: unknown, unknown: MascotProblem) =>
    setProblem({
      spot,
      what: typeof error === "string" ? (error as MascotProblem) : unknown,
    });
  const show = async (spot: Spot, made: Promise<MadeMascot>) => {
    setProblem(null);
    setUsed("");
    try {
      const mascot = await made;
      if (!mounted.current) return false;
      setDraft(mascot);
      return true;
    } catch (error) {
      if (mounted.current) fail(spot, error, "failed");
      return false;
    }
  };
  const get = async (from: "link" | "paste", text: string) => {
    setGetting(from);
    const shown = await show(
      from === "link" ? "make" : "paste",
      readMascot(text),
    );
    if (mounted.current) setGetting("");
    return shown;
  };
  useEffect(() => {
    if (link) void get("link", link);
  }, [link]);
  // An answer on a button lasts a moment.
  useEffect(() => {
    if (!copied) return;
    const timer = setTimeout(() => setCopied(null), 2500);
    return () => clearTimeout(timer);
  }, [copied]);
  useEffect(() => {
    if (!removing) return;
    const timer = setTimeout(() => setRemoving(false), 4000);
    return () => clearTimeout(timer);
  }, [removing]);
  useEffect(() => {
    setPlace(null);
    setRemoving(false);
    if (!saved) return;
    let current = true;
    publishedMascot(saved).then(
      (found) => {
        if (current) setPlace(found);
      },
      () => {},
    );
    return () => {
      current = false;
    };
  }, [saved]);
  // An answer can come when another mascot is already in use: it is not about that one.
  const inUse = useRef("");
  inUse.current = JSON.stringify(saved);
  const send = async (change: Promise<MascotPlace | void>) => {
    const about = inUse.current;
    setProblem(null);
    setRemoving(false);
    setSending(true);
    try {
      const next = await change;
      if (mounted.current && inUse.current === about) setPlace(next ?? null);
    } catch (error) {
      if (mounted.current && inUse.current === about)
        fail("gallery", error, "gallery");
    }
    if (mounted.current) setSending(false);
  };
  const create = async (next: number) => {
    if (!wanted || working) return;
    setVersion(next);
    setWorking(true);
    await show("make", createMascot(maker, wanted, next));
    if (mounted.current) setWorking(false);
  };
  const paste = async () => {
    if (await get("paste", pasted)) setPasted("");
  };
  const copy = async (what: Copied) => {
    if (what === "instructions" && !wanted) return;
    let done = false;
    try {
      const text =
        what === "mascot"
          ? JSON.stringify(saved)
          : what === "correction"
            ? await mascotCorrection(pasted)
            : await mascotInstructions(wanted);
      if (text) {
        await navigator.clipboard.writeText(text);
        done = true;
      }
    } catch {
      /* Said on the button. */
    }
    if (mounted.current) setCopied({ what, done });
  };
  const copyButton = (what: Copied, label: string, disabled = false) => {
    const said = copied?.what === what ? copied : null;
    return (
      <button
        type="button"
        className="push"
        disabled={disabled}
        data-answer={said ? (said.done ? "done" : "wrong") : undefined}
        onClick={() => void copy(what)}
      >
        <span aria-live="polite">
          {said ? (said.done ? t.mascotMakeCopied : t.mascotCopyFailed) : label}
        </span>
      </button>
    );
  };
  const problems: Record<Exclude<MascotProblem, "cancelled">, string> = {
    signin: t.mascotMakeSignIn,
    limit: t.mascotMakeLimit,
    failed: t.mascotMakeFailed,
    drawing: t.mascotMakeDrawing,
    reference: t.mascotMakeReference,
    gallery: t.mascotGalleryFailed,
    missing: t.mascotGalleryMissing,
    refused: t.mascotGalleryRefused,
    busy: t.mascotGalleryBusy,
    key: t.mascotGalleryKey,
  };

  const problemAt = (spot: Spot) =>
    problem?.spot === spot && problem.what !== "cancelled" ? (
      <p role="alert">
        {problems[problem.what].replace("{app}", NAMES[maker])}
      </p>
    ) : null;

  const placed = place?.status
    ? {
        pending: t.mascotReviewing,
        approved: t.mascotPublished,
        rejected: t.mascotRejected,
      }[place.status]
    : "";

  return (
    <div className="mascot-maker">
      <form
        className="mascot-maker"
        onSubmit={(event) => {
          event.preventDefault();
          void create(1);
        }}
      >
        <input
          className="text-input"
          type="text"
          dir="auto"
          maxLength={300}
          aria-label={t.mascotMake}
          placeholder={t.mascotMakePlaceholder}
          value={description}
          disabled={working}
          onChange={(event) => {
            setDescription(event.target.value);
            setCopied(null);
            if (problem?.spot === "make") setProblem(null);
            if (used) setUsed("");
          }}
        />
        {makers?.length ? (
          <div className="mascot-maker-row">
            {makers.length > 1 && !working ? (
              <Segmented
                label={t.mascotMakeWith}
                value={maker}
                options={makers.map((value) => ({
                  value,
                  label: NAMES[value],
                }))}
                onChange={setMaker}
              />
            ) : null}
            {working ? (
              <button
                type="button"
                className="push"
                onClick={() => void cancelMascot()}
              >
                {t.importSettingsCancel}
              </button>
            ) : (
              <button
                type="submit"
                className="push push-primary"
                disabled={!wanted}
              >
                {t.mascotMakeCreate}
              </button>
            )}
          </div>
        ) : null}
      </form>
      <p
        role="status"
        className={working || getting === "link" ? "shimmer-text" : undefined}
        data-busy={working || getting === "link" || undefined}
      >
        {working
          ? t.mascotMakeWorking
          : getting === "link"
            ? t.mascotWait
            : used
              ? t.mascotInUse.replace("{name}", used)
              : makers === null
                ? ""
                : makers.length
                  ? t.mascotMakeHint.replace("{app}", NAMES[maker])
                  : t.mascotMakeNone}
      </p>
      {problemAt("make")}
      {draft && !working ? (
        <div className="mascot-maker-draft">
          <MascotPreview character="custom" art={draft.art} enabled={enabled} />
          <div>
            <strong dir="auto">{draft.design.name}</strong>
            <div className="mascot-maker-row">
              <button
                type="button"
                className="push push-primary"
                onClick={() => {
                  onUse(draft);
                  setUsed(draft.design.name);
                  setDraft(null);
                }}
              >
                {t.mascotMakeUse}
              </button>
              {makers?.length && wanted ? (
                <button
                  type="button"
                  className="push"
                  onClick={() => void create(version + 1)}
                >
                  {t.mascotMakeAnother}
                </button>
              ) : null}
            </div>
          </div>
        </div>
      ) : null}
      <div className="mascot-maker-row mascot-maker-gallery">
        {saved && !place ? (
          <button
            type="button"
            className="push"
            disabled={sending || working}
            data-busy={sending || undefined}
            onClick={() => void send(publishMascot(saved))}
          >
            <span className={sending ? "shimmer-text" : undefined}>
              {sending
                ? t.mascotWait
                : t.mascotPublish.replace("{name}", saved.name)}
            </span>
          </button>
        ) : null}
        {placed ? (
          <span role="status" data-status={place?.status}>
            {placed.replace("{name}", saved?.name ?? "")}
          </span>
        ) : null}
        {place?.status === "approved" ? (
          <button
            type="button"
            className="push push-web"
            onClick={() => void openMascotGallery(place.id)}
          >
            {t.mascotPublishedView}
            <SettingIcon name="external" size={12} />
          </button>
        ) : null}
        {place?.mine && place.status !== "rejected" ? (
          <button
            type="button"
            className={removing ? "push push-danger" : "push"}
            disabled={sending}
            data-busy={sending || undefined}
            onClick={() => {
              if (removing) void send(unpublishMascot(place.id));
              else setRemoving(true);
            }}
          >
            <span
              aria-live="polite"
              className={sending ? "shimmer-text" : undefined}
            >
              {sending
                ? t.mascotWait
                : removing
                  ? t.mascotRemoveSure
                  : t.mascotPublishedRemove}
            </span>
          </button>
        ) : null}
      </div>
      {problemAt("gallery")}
      {saved && !place ? <p>{t.mascotPublishHint}</p> : null}
      {place?.status === "rejected" && place.feedback ? (
        <p dir="auto">{place.feedback}</p>
      ) : null}
      <details open={makers?.length === 0 || undefined}>
        <summary>{t.mascotMakeOther}</summary>
        <div>
          <p>{t.mascotMakeOtherHint}</p>
          <div className="mascot-maker-row">
            {copyButton("instructions", t.mascotMakeCopy, !wanted || working)}
            {saved ? copyButton("mascot", t.mascotMakeShare, working) : null}
          </div>
          <textarea
            className="text-input"
            rows={3}
            dir="ltr"
            spellCheck={false}
            aria-label={t.mascotMakePaste}
            placeholder={t.mascotMakePaste}
            value={pasted}
            onChange={(event) => {
              setPasted(event.target.value);
              if (problem?.spot === "paste") setProblem(null);
            }}
          />
          {problemAt("paste")}
          <div className="mascot-maker-row">
            <button
              type="button"
              className="push"
              disabled={!pasted.trim() || working || getting !== ""}
              data-busy={getting === "paste" || undefined}
              onClick={() => void paste()}
            >
              <span className={getting === "paste" ? "shimmer-text" : undefined}>
                {getting === "paste" ? t.mascotWait : t.mascotMakeShow}
              </span>
            </button>
            {problem?.spot === "paste" && problem.what === "drawing"
              ? copyButton("correction", t.mascotMakeFix)
              : null}
          </div>
        </div>
      </details>
    </div>
  );
}
