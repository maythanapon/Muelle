import type { Config } from "./config";
import spotlightVentura from "./assets/spotlight-ventura.webp";
import {
  FEATURE_CATALOG,
  type FeatureAnnouncementMeta,
  SPOTLIGHT_ROTATE_MS,
  type SpotlightTarget,
} from "./whatsNewCatalog";

export { FEATURE_CATALOG, SPOTLIGHT_ROTATE_MS, type FeatureAnnouncementMeta, type SpotlightTarget };

export interface FeatureAnnouncement extends FeatureAnnouncementMeta {
  /** Optimized artwork background shown behind the minimalist typography. */
  backdrop: string;
  /** Automatically skip if the user has already adopted the feature. */
  alreadyUsed?: (config: Config) => boolean;
}

const ADOPTION_CHECKS: Readonly<Record<string, (config: Config) => boolean>> = {
  "custom-mascots-0.1.55": (config) =>
    Boolean(config.mascotDesign || config.mascotDesigns?.length),
};

const BACKDROPS: Readonly<Record<string, string>> = {
  "custom-mascots-0.1.55": spotlightVentura,
};

/**
 * Desktop announcements built directly from the shared `FEATURE_CATALOG` so
 * Settings and the landing page never maintain separate feature lists.
 */
export const FEATURE_ANNOUNCEMENTS: readonly FeatureAnnouncement[] =
  FEATURE_CATALOG.map((item) => ({
    ...item,
    backdrop: BACKDROPS[item.id] ?? spotlightVentura,
    alreadyUsed: ADOPTION_CHECKS[item.id],
  }));

const STORAGE_KEY = "muelle:whats-new-dismissed:v1";

export function loadDismissedAnnouncements(): string[] {
  try {
    if (typeof localStorage === "undefined") return [];
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return [];
    const parsed: unknown = JSON.parse(raw);
    return Array.isArray(parsed)
      ? parsed.filter((id): id is string => typeof id === "string")
      : [];
  } catch {
    return [];
  }
}

export function saveDismissedAnnouncements(ids: readonly string[]): void {
  try {
    if (typeof localStorage === "undefined") return;
    localStorage.setItem(STORAGE_KEY, JSON.stringify([...new Set(ids)]));
  } catch {
    /* Storage may be unavailable in private/headless environments. */
  }
}

/**
 * Returns the ordered announcements the user has not dismissed and has not
 * already adopted, ready to cycle in the sidebar.
 */
export function pendingAnnouncements(
  config: Config,
  dismissed: readonly string[],
  catalog: readonly FeatureAnnouncement[] = FEATURE_ANNOUNCEMENTS,
): FeatureAnnouncement[] {
  const seen = new Set(dismissed);
  return catalog.filter(
    (item) => !seen.has(item.id) && !item.alreadyUsed?.(config),
  );
}
