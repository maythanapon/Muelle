import type { Config } from "./config";
import { SubRow, Toggle } from "./controls";
import type { Texts } from "./i18n";

interface ShelfAutoRowsProps {
  t: Texts;
  config: Config;
  update: (patch: Partial<Config>) => void;
  /** Shown under the shelf that is on; both shelves are the same one. */
  open: boolean;
}

/** New captures and downloaded images that go to the shelf by themselves. */
export function ShelfAutoRows({ t, config, update, open }: ShelfAutoRowsProps) {
  return (
    <>
      <SubRow
        label={t.shelfAutoScreenshots}
        hint={t.shelfAutoScreenshotsHint}
        open={open}
      >
        <Toggle
          label={t.shelfAutoScreenshots}
          checked={config.shelfAutoScreenshots ?? false}
          onChange={(shelfAutoScreenshots) => update({ shelfAutoScreenshots })}
        />
      </SubRow>
      <SubRow
        label={t.shelfAutoDownloads}
        hint={t.shelfAutoDownloadsHint}
        open={open}
      >
        <Toggle
          label={t.shelfAutoDownloads}
          checked={config.shelfAutoDownloads ?? false}
          onChange={(shelfAutoDownloads) => update({ shelfAutoDownloads })}
        />
      </SubRow>
    </>
  );
}
