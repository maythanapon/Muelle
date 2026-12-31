import { next } from "@vercel/functions/middleware";
import { checkDesign } from "./src/lib/mascot.js";
import { introduce } from "./src/lib/mascot-share.js";

export const config = { matcher: "/mascots" };

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

/** A link to one mascot shows that mascot where it is shared. Whatever goes
 *  wrong, the visitor gets the page as it is. */
export default async function middleware(request: Request): Promise<Response> {
  const { origin, searchParams } = new URL(request.url);
  const id = searchParams.get("pet") ?? "";
  if (request.method !== "GET" || !UUID.test(id)) return next();
  try {
    const signal = AbortSignal.timeout(3_000);
    const [page, answer] = await Promise.all([
      // Without a mascot in its address, so it comes from the files.
      fetch(`${origin}/mascots`, { signal }),
      fetch(`${origin}/api/mascots?id=${id}`, { signal }),
    ]);
    if (!page.ok || !answer.ok) return next();
    const { design, author } = await answer.json();
    const checked = checkDesign(design);
    if (!checked) return next();
    const html = introduce(await page.text(), {
      id,
      name: checked.name,
      author: typeof author === "string" ? author : null,
      postcard: searchParams.has("card"),
    });
    return new Response(html, {
      headers: { "Content-Type": "text/html; charset=utf-8", "Cache-Control": "no-store" },
    });
  } catch (error) {
    console.error("Mascot link", error);
    return next();
  }
}
