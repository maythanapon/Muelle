import { checkDesign } from "../src/lib/mascot.js";
import { drawCard } from "../src/lib/mascot-card.js";

// GET ?id=<uuid>  the picture that a shared link to a mascot shows

const SITE = "https://muelle.crafter.run";

export default {
  async fetch(request: Request): Promise<Response> {
    const url = new URL(request.url, SITE);
    try {
      const id = url.searchParams.get("id") ?? "";
      const answer = await fetch(new URL(`/api/mascots?${new URLSearchParams({ id })}`, url), {
        signal: AbortSignal.timeout(8_000),
      });
      const design = answer.ok ? checkDesign((await answer.json()).design) : null;
      if (!design)
        return new Response(null, { status: 404, headers: { "Cache-Control": "no-store" } });
      return new Response(new Uint8Array(drawCard(design)), {
        headers: {
          "Content-Type": "image/png",
          // A drawing never changes, but it can be taken out of the gallery.
          "Cache-Control": "public, max-age=3600",
          "Vercel-CDN-Cache-Control": "max-age=3600",
        },
      });
    } catch (error) {
      console.error("Mascot picture", error);
      return new Response(null, { status: 502, headers: { "Cache-Control": "no-store" } });
    }
  },
};
