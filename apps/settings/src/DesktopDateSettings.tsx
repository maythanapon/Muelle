import {
  type CSSProperties,
  type KeyboardEvent,
  type PointerEvent,
  useEffect,
  useRef,
  useState,
} from "react";
import {
  type Config,
  type DateFonts,
  type DesktopDate,
  type DesktopDatePlace,
  type DesktopDatePreview,
  DESKTOP_DATE,
  DESKTOP_DATE_PLACE,
  dateFonts,
  desktopDatePreview,
  pickDateFont,
} from "./config";
import {
  Card,
  Row,
  Segmented,
  Slider,
  SubRow,
  Toggle,
  VisualChoices,
} from "./controls";
import type { Texts } from "./i18n";

const STEPS = 10000;
/** One press of an arrow key. */
const NUDGE = 100;
const clamp = (value: number) =>
  Math.min(STEPS, Math.max(0, Math.round(value)));

interface Props {
  config: Config;
  texts: Texts;
  onChange: (patch: Partial<Config>) => void;
  wallpaper: string | null;
}

/** The date written on the desktop. The Dock draws it; the words, the color
 * and the fonts of this preview come from the same native code. */
export function DesktopDateSettings({
  config,
  texts: t,
  onChange,
  wallpaper,
}: Props) {
  const date = { ...DESKTOP_DATE, ...config.desktopDate };
  const place = { ...DESKTOP_DATE_PLACE, ...config.desktopDatePlace };
  const set = (patch: Partial<DesktopDate>) =>
    onChange({ desktopDate: { ...date, ...patch } });
  const move = (patch: Partial<DesktopDatePlace>) =>
    onChange({ desktopDatePlace: { ...place, ...patch } });
  const [fonts, setFonts] = useState<DateFonts | null>(null);
  const [problem, setProblem] = useState(false);

  useEffect(() => {
    let alive = true;
    dateFonts(date.fontFile)
      .then((read) => {
        if (alive) setFonts(read);
      })
      .catch(() => {});
    return () => {
      alive = false;
    };
  }, [date.fontFile]);

  const chooseFont = () => {
    pickDateFont(date.fontFile, t.dateFontFiles)
      .then((file) => {
        setProblem(false);
        if (file) set({ font: "file", fontFile: file });
      })
      .catch(() => setProblem(true));
  };
  const unreadable =
    problem || (date.fontFile !== null && fonts !== null && fonts.own === null);

  return (
    <>
      {fonts ? <style>{fontFaces(fonts)}</style> : null}
      <DatePreview
        date={date}
        place={place}
        texts={t}
        wallpaper={wallpaper}
        fonts={fonts}
        onMove={move}
      />
      <Card>
        <Row label={t.dateShow} hint={t.dateShowHint}>
          <Toggle
            label={t.dateShow}
            checked={date.enabled}
            onChange={(enabled) => set({ enabled })}
          />
        </Row>
      </Card>
      {date.enabled ? (
        <>
          <Card title={t.dateText}>
            <VisualChoices<DesktopDate["font"]>
              label={t.dateFont}
              value={date.font}
              options={[
                {
                  value: "futuristic",
                  label: t.dateFontFuturistic,
                  preview: (
                    <span className="date-font" data-font="futuristic">
                      DAY
                    </span>
                  ),
                },
                {
                  value: "modern",
                  label: t.dateFontModern,
                  preview: (
                    <span className="date-font" data-font="modern">
                      DAY
                    </span>
                  ),
                },
                {
                  value: "file",
                  label: t.dateFontOwn,
                  preview: (
                    <span
                      className="date-font"
                      data-font={fonts?.own ? "file" : "none"}
                    >
                      {fonts?.own ? "DAY" : "+"}
                    </span>
                  ),
                },
              ]}
              onChange={(font) => {
                if (font === "file" && !date.fontFile) chooseFont();
                else set({ font });
              }}
            />
            <SubRow
              label={t.dateFontFile}
              hint={
                unreadable
                  ? `${t.dateFontBad} ${t.dateFontRules}`
                  : t.dateFontRules
              }
              open={date.font === "file" || problem}
            >
              <button type="button" className="push" onClick={chooseFont}>
                {t.menuBarIconChoose}
              </button>
            </SubRow>
            <Row label={t.dateSize}>
              <Slider
                label={t.dateSize}
                value={date.size}
                min={50}
                max={250}
                unit="%"
                onChange={(size) => set({ size })}
              />
            </Row>
            <Row label={t.dateSpacing}>
              <Slider
                label={t.dateSpacing}
                value={date.spacing}
                min={0}
                max={60}
                unit="%"
                onChange={(spacing) => set({ spacing })}
              />
            </Row>
            <Row label={t.dateUppercase}>
              <Toggle
                label={t.dateUppercase}
                checked={date.uppercase}
                onChange={(uppercase) => set({ uppercase })}
              />
            </Row>
            <Row label={t.dateShowDate}>
              <Toggle
                label={t.dateShowDate}
                checked={date.showDate}
                onChange={(showDate) => set({ showDate })}
              />
            </Row>
            <SubRow label={t.dateFormat} open={date.showDate}>
              <Segmented<DesktopDate["format"]>
                label={t.dateFormat}
                value={date.format}
                options={[
                  { value: "styled", label: "\u200e14 November, 2026.\u200e" },
                  { value: "regional", label: t.dateFormatRegional },
                ]}
                onChange={(format) => set({ format })}
              />
            </SubRow>
            <Row label={t.dateShowTime}>
              <Toggle
                label={t.dateShowTime}
                checked={date.showTime}
                onChange={(showTime) => set({ showTime })}
              />
            </Row>
          </Card>
          <Card title={t.dateColor}>
            <VisualChoices<DesktopDate["color"]>
              label={t.dateColor}
              hideLabel
              value={date.color}
              options={[
                {
                  value: "auto",
                  label: t.themeAuto,
                  hint: t.dateColorAutoHint,
                  preview: <span className="date-ink" data-ink="auto" />,
                },
                {
                  value: "wallpaper",
                  label: t.dateColorWallpaper,
                  hint: t.dateColorWallpaperHint,
                  preview: <span className="date-ink" data-ink="wallpaper" />,
                },
                {
                  value: "light",
                  label: t.dateColorWhite,
                  preview: <span className="date-ink" data-ink="light" />,
                },
                {
                  value: "dark",
                  label: t.dateColorBlack,
                  preview: <span className="date-ink" data-ink="dark" />,
                },
                {
                  value: "custom",
                  label: t.menuBarIconCustom,
                  preview: (
                    <span
                      className="date-ink"
                      style={{ background: date.customColor }}
                    />
                  ),
                },
              ]}
              onChange={(color) => set({ color })}
            />
            <SubRow label={t.iconTintCustom} open={date.color === "custom"}>
              <input
                type="color"
                className="tint-swatch"
                aria-label={t.iconTintCustom}
                value={date.customColor}
                onChange={(event) =>
                  set({ customColor: event.currentTarget.value })
                }
              />
            </SubRow>
            <Row label={t.dateOpacity}>
              <Slider
                label={t.dateOpacity}
                value={date.opacity}
                min={30}
                max={100}
                unit="%"
                onChange={(opacity) => set({ opacity })}
              />
            </Row>
            <Row label={t.dateShadow} hint={t.dateShadowHint}>
              <Toggle
                label={t.dateShadow}
                checked={date.shadow}
                onChange={(shadow) => set({ shadow })}
              />
            </Row>
          </Card>
          <Card title={t.islandPosition}>
            <Row label={t.dateAlign} hint={t.dateAlignHint}>
              <Segmented<DesktopDate["align"]>
                label={t.dateAlign}
                value={date.align}
                options={[
                  { value: "left", label: t.islandPositionLeft },
                  { value: "center", label: t.islandPositionCenter },
                  { value: "right", label: t.islandPositionRight },
                ]}
                onChange={(align) => set({ align })}
              />
            </Row>
            <Row label={t.dateLocked} hint={t.dateLockedHint}>
              <Toggle
                label={t.dateLocked}
                checked={date.locked}
                onChange={(locked) => set({ locked })}
              />
            </Row>
            <Row label={t.dateReset}>
              <button
                type="button"
                className="push"
                onClick={() =>
                  onChange({ desktopDatePlace: DESKTOP_DATE_PLACE })
                }
              >
                {t.iconTileScaleReset}
              </button>
            </Row>
          </Card>
        </>
      ) : null}
    </>
  );
}

/** Data URIs from the app itself; quoted, and base64 cannot close the quote. */
function fontFaces(fonts: DateFonts): string {
  const face = (name: string, uri: string) =>
    `@font-face{font-family:"${name}";src:url("${uri}")}`;
  return (
    face("Muelle Date Display", fonts.display) +
    face("Muelle Date Text", fonts.text) +
    (fonts.own ? face("Muelle Date Own", fonts.own) : "")
  );
}

/** The user's own display in small: the date can be dragged here too. */
function DatePreview({
  date,
  place,
  texts: t,
  wallpaper,
  fonts,
  onMove,
}: {
  date: DesktopDate;
  place: DesktopDatePlace;
  texts: Texts;
  wallpaper: string | null;
  fonts: DateFonts | null;
  onMove: (patch: Partial<DesktopDatePlace>) => void;
}) {
  const stage = useRef<HTMLDivElement>(null);
  const text = useRef<HTMLDivElement>(null);
  const grab = useRef<{ x: number; y: number; from: DesktopDatePlace } | null>(
    null,
  );
  const [native, setNative] = useState<DesktopDatePreview | null>(null);
  const { width, height } = window.screen;
  const aspect = width / height;

  const settings = JSON.stringify(date);
  useEffect(() => {
    let alive = true;
    // Once a drag or a slider rests: the wallpaper is read again each time.
    const timer = window.setTimeout(() => {
      const [outer, inner] = [
        stage.current?.getBoundingClientRect(),
        text.current?.getBoundingClientRect(),
      ];
      if (!outer || !inner || outer.width === 0) return;
      desktopDatePreview(date, aspect, [
        (inner.left - outer.left) / outer.width,
        (inner.top - outer.top) / outer.height,
        (inner.right - outer.left) / outer.width,
        (inner.bottom - outer.top) / outer.height,
      ])
        .then((read) => {
          if (alive) setNative(read);
        })
        .catch(() => {});
    }, 120);
    return () => {
      alive = false;
      window.clearTimeout(timer);
    };
    // The words have a size only once written, and that is what is measured.
  }, [settings, place.x, place.y, wallpaper, fonts, native === null]);

  const drag = (event: PointerEvent) => {
    const box = stage.current?.getBoundingClientRect();
    const start = grab.current;
    if (!box || !start) return;
    let x = start.from.x + ((event.clientX - start.x) / box.width) * STEPS;
    // As on the desktop, it is easy to leave in the middle.
    if (date.align === "center" && Math.abs(x - STEPS / 2) < NUDGE)
      x = STEPS / 2;
    onMove({
      x: clamp(x),
      y: clamp(start.from.y + ((event.clientY - start.y) / box.height) * STEPS),
    });
  };
  const key = (event: KeyboardEvent) => {
    const [dx, dy] = {
      ArrowLeft: [-1, 0],
      ArrowRight: [1, 0],
      ArrowUp: [0, -1],
      ArrowDown: [0, 1],
    }[event.key] ?? [0, 0];
    if (!dx && !dy) return;
    event.preventDefault();
    onMove({ x: clamp(place.x + dx * NUDGE), y: clamp(place.y + dy * NUDGE) });
  };

  return (
    <div
      className="date-stage"
      ref={stage}
      data-off={date.enabled ? undefined : ""}
      style={{ aspectRatio: aspect, "--screen": width } as CSSProperties}
    >
      {wallpaper ? (
        <img className="preview-wallpaper" src={wallpaper} alt="" />
      ) : null}
      <div
        ref={text}
        className="date-text"
        role="group"
        tabIndex={date.enabled ? 0 : -1}
        aria-label={t.dateMove}
        title={t.dateMove}
        data-align={date.align}
        data-font={
          date.font === "file" && !fonts?.own ? "futuristic" : date.font
        }
        data-shadow={
          date.shadow ? ((native?.light ?? true) ? "dark" : "light") : undefined
        }
        style={
          {
            left: `${place.x / 100}%`,
            top: `${place.y / 100}%`,
            color: native?.color ?? "#fff",
            "--opacity": date.opacity / 100,
            "--size": date.size / 100,
            "--spacing": date.spacing / 100,
          } as CSSProperties
        }
        onKeyDown={key}
        onPointerDown={(event) => {
          if (!date.enabled) return;
          event.currentTarget.setPointerCapture(event.pointerId);
          grab.current = { x: event.clientX, y: event.clientY, from: place };
        }}
        onPointerMove={drag}
        onPointerUp={() => {
          grab.current = null;
        }}
        onPointerCancel={() => {
          grab.current = null;
        }}
      >
        <b>{native?.words.day}</b>
        {native?.words.date ? <span>{native.words.date}</span> : null}
        {native?.words.time ? <span>{native.words.time}</span> : null}
      </div>
    </div>
  );
}
