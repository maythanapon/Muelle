import type { SectionId } from "./icons";
import type { Texts } from "./i18n";

export type SpotlightTarget = "mascot-maker";

export interface FeatureAnnouncementMeta {
  /** Stable unique identifier stored once the user opens or dismisses it. */
  id: string;
  /** Release that introduced this feature (newest entries go first). */
  since: string;
  /** Settings section to open when the user clicks the desktop spotlight card. */
  section: SectionId;
  /** Optional focused sub-control inside the destination section to scroll to. */
  target?: SpotlightTarget;
  /** Desktop Settings localization keys (English title also feeds the web badge). */
  titleKey: keyof Texts;
  bodyKey: keyof Texts;
  /** Optional concise general headline for the landing hero badge. */
  heroTitle?: string;
  /** Optional landing page route opened when clicking the hero badge. */
  href?: string;
}

/** Shared auto-rotation cadence when multiple release announcements are active. */
export const SPOTLIGHT_ROTATE_MS = 5500;

/**
 * Single source of truth for curated high-impact release highlights.
 * Drives both the desktop Settings spotlight card and the web Hero badge.
 * Keep entries ordered newest-first.
 */
export const FEATURE_CATALOG: readonly FeatureAnnouncementMeta[] = [
  {
    id: "custom-mascots-0.1.55",
    since: "0.1.55",
    section: "dock",
    target: "mascot-maker",
    titleKey: "whatsNewCustomMascotTitle",
    bodyKey: "whatsNewCustomMascotBody",
    heroTitle: "Create your own Dock mascot",
    href: "/mascots",
  },
];
