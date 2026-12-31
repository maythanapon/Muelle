import { useEffect, useState } from "react";
import { type CalendarEntry, type CalendarEdit, loadCalendarFeeds, saveCalendarFeeds } from "./config";
import type { Texts } from "./i18n";

/** One calendar being edited; `link` is typed only to replace the saved one. */
interface Draft extends CalendarEntry {
  link: string;
}

const COLORS = ["#4285F4", "#F4A261", "#2A9D8F", "#E76F51", "#9B5DE5", "#E9C46A"];

/** Minutes before an event offered in Settings, with a hand-edited one kept. */
export const reminderChoices = (chosen: number): number[] =>
  [...new Set([0, 5, 10, 15, 30, chosen])].sort((a, b) => a - b);

const toDrafts = (entries: CalendarEntry[]): Draft[] => entries.map((entry) => ({ ...entry, link: "" }));

/**
 * The calendars the menu bar's Calendar card shows. A saved link never
 * comes back to the page: its field stays empty, and typing replaces it.
 */
export function CalendarSettings({ t }: { t: Texts }) {
  const [drafts, setDrafts] = useState<Draft[] | null>(null);
  const [status, setStatus] = useState<"" | "saving" | "saved" | "name" | "link" | "error">("");

  useEffect(() => {
    let alive = true;
    loadCalendarFeeds()
      .then((entries) => alive && setDrafts(toDrafts(entries)))
      .catch(() => alive && setStatus("error"));
    return () => { alive = false; };
  }, []);

  if (!drafts) return status === "error" ? <p className="row-hint">{t.calendarError}</p> : null;

  const change = (index: number, patch: Partial<Draft>) => {
    setStatus("");
    setDrafts(drafts.map((draft, at) => (at === index ? { ...draft, ...patch } : draft)));
  };
  const add = () => {
    setStatus("");
    setDrafts([...drafts, {
      id: "", name: "", color: COLORS[drafts.length % COLORS.length], enabled: true, hasLink: false, link: "",
    }]);
  };
  const remove = (index: number) => {
    setStatus("");
    setDrafts(drafts.filter((_, at) => at !== index));
  };
  const save = () => {
    setStatus("saving");
    const edits: CalendarEdit[] = drafts.map(({ id, name, color, enabled, link }) => ({
      id, name, color, enabled, link: link.trim() ? link.trim() : null,
    }));
    saveCalendarFeeds(edits)
      .then((entries) => { setDrafts(toDrafts(entries)); setStatus("saved"); })
      .catch((code) => setStatus(code === "name" || code === "link" ? code : "error"));
  };
  const message = {
    "": "", saving: "", saved: t.calendarSaved, name: t.calendarNameMissing, link: t.calendarLinkInvalid, error: t.calendarError,
  }[status];

  return (
    // Locked while saving: the answer replaces the drafts, and would drop newer edits.
    <fieldset className="calendar-feeds" disabled={status === "saving"}>
      {drafts.length === 0 ? <p className="row-hint">{t.calendarNone}</p> : null}
      {drafts.map((draft, index) => (
        <div className="calendar-feed" key={draft.id || `new-${index}`}>
          <input
            type="color"
            className="calendar-color"
            aria-label={t.calendarColor}
            value={draft.color}
            onChange={(event) => change(index, { color: event.target.value })}
          />
          <input
            type="text"
            className="text-input"
            aria-label={t.calendarName}
            placeholder={t.calendarName}
            aria-invalid={status === "name" && !draft.name.trim()}
            value={draft.name}
            onChange={(event) => change(index, { name: event.target.value })}
          />
          <input
            type="password"
            className="text-input"
            autoComplete="off"
            spellCheck={false}
            aria-label={t.calendarLink}
            placeholder={draft.hasLink ? t.calendarLinkSaved : t.calendarLinkPlaceholder}
            aria-invalid={status === "link" && (draft.link.trim() !== "" || !draft.hasLink)}
            value={draft.link}
            onChange={(event) => change(index, { link: event.target.value })}
          />
          <label className="calendar-enabled">
            <input
              type="checkbox"
              checked={draft.enabled}
              onChange={(event) => change(index, { enabled: event.target.checked })}
            />
            {t.calendarShown}
          </label>
          <button type="button" className="push" onClick={() => remove(index)}>{t.calendarRemove}</button>
        </div>
      ))}
      <div className="calendar-actions">
        <button type="button" className="push" onClick={add}>{t.calendarAdd}</button>
        <button type="button" className="push" onClick={save}>{t.calendarSave}</button>
        {message ? <span className="row-hint" role="status">{message}</span> : null}
      </div>
    </fieldset>
  );
}
