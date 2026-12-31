import type { Texts } from "./i18n";
import type { FeatureAnnouncement } from "./whatsNew";

interface FeatureSpotlightProps {
  t: Texts;
  items: readonly FeatureAnnouncement[];
  index: number;
  onSelect: (item: FeatureAnnouncement) => void;
  onDismiss: (id: string) => void;
  onJump: (index: number) => void;
  onPauseChange?: (paused: boolean) => void;
}

/**
 * Minimalist macOS poster-style sidebar card highlighting notable new features.
 * Automatically rotates when multiple releases are pending and scrolls directly
 * to the target setting on click.
 */
export function FeatureSpotlight({
  t,
  items,
  index,
  onSelect,
  onDismiss,
  onJump,
  onPauseChange,
}: FeatureSpotlightProps) {
  if (!items.length) return null;
  const safeIndex = ((index % items.length) + items.length) % items.length;
  const item = items[safeIndex];
  const title = String(t[item.titleKey]);
  const body = String(t[item.bodyKey]);

  return (
    <section
      className="spotlight-card"
      data-spotlight-id={item.id}
      data-multi={items.length > 1 ? "true" : undefined}
      aria-label={title}
      onMouseEnter={() => onPauseChange?.(true)}
      onMouseLeave={() => onPauseChange?.(false)}
      onFocus={() => onPauseChange?.(true)}
      onBlur={() => onPauseChange?.(false)}
    >
      <img
        className="spotlight-bg"
        src={item.backdrop}
        alt=""
        aria-hidden="true"
        draggable={false}
      />
      <div className="spotlight-scrim" aria-hidden="true" />

      <button
        type="button"
        className="spotlight-dismiss"
        aria-label={t.whatsNewDismiss}
        onClick={() => onDismiss(item.id)}
      >
        <svg viewBox="0 0 12 12" width="9" height="9" fill="none" aria-hidden="true">
          <path
            d="M3 3l6 6M9 3 3 9"
            stroke="currentColor"
            strokeWidth="1.6"
            strokeLinecap="round"
          />
        </svg>
      </button>

      <button
        type="button"
        className="spotlight-action"
        onClick={() => onSelect(item)}
      >
        <div className="spotlight-copy" key={item.id}>
          <span className="spotlight-eyebrow">{t.whatsNewBadge}</span>
          <strong className="spotlight-title">{title}</strong>
          <span className="spotlight-sub">{body}</span>
        </div>
      </button>

      {items.length > 1 ? (
        <div className="spotlight-dots" aria-label={t.whatsNewNext}>
          {items.map((entry, idx) => (
            <button
              key={entry.id}
              type="button"
              className="spotlight-dot-btn"
              data-active={idx === safeIndex ? "true" : undefined}
              aria-label={String(t[entry.titleKey])}
              aria-current={idx === safeIndex ? "true" : undefined}
              onClick={() => onJump(idx)}
            />
          ))}
        </div>
      ) : null}
    </section>
  );
}
