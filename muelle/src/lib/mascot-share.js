// What a link to one mascot says of itself in a chat: the page is the same for
// all of them, so its head is changed on the way out (`middleware.ts`).

const SITE = "https://muelle.crafter.run";

/** @param {string} text */
const escape = (text) => text.replace(/[&<>"']/g, (character) => `&#${character.charCodeAt(0)};`);

/**
 * @param {string} html the gallery's page
 * @param {{ id: string, name: string, author: string | null, postcard: boolean }} mascot
 */
export function introduce(html, { id, name, author, postcard }) {
  const title = postcard ? `${name} brought you a postcard` : `${name} · Muelle mascot`;
  const description = postcard
    ? "Open the envelope to see where it has been."
    : `A pixel pet${author ? ` by ${author}` : ""} for your Windows Dock. See it move and use it in Muelle.`;
  const image = `${SITE}/api/mascot-image?id=${id}`;
  const url = `${SITE}/mascots?pet=${id}`;
  /** @type {Record<string, string>} */
  const says = {
    "og:title": title,
    "og:description": description,
    "og:url": url,
    "og:image": image,
    "og:image:secure_url": image,
    "og:image:width": "1200",
    "og:image:height": "630",
    "og:image:type": "image/png",
    "og:image:alt": `${name}, a pixel art mascot standing on a Dock`,
    "twitter:title": title,
    "twitter:description": description,
    "twitter:image": image,
    "twitter:image:alt": `${name}, a pixel art mascot standing on a Dock`,
  };
  return html.replace(
    /<meta (property|name)="((?:og|twitter):[a-z:_]+)" content="[^"]*"\s*\/?>/g,
    (tag, kind, key) =>
      Object.hasOwn(says, key) ? `<meta ${kind}="${key}" content="${escape(says[key])}">` : tag,
  );
}
