import { createHash, createHmac, randomBytes } from "node:crypto";
import { neon } from "@neondatabase/serverless";
import { checkDesign, tidyName } from "../src/lib/mascot.js";

// The mascot gallery. The site and Muelle only talk to this: the database
// (`database/migrations`) is closed to everyone else, and every drawing is
// checked here again, because anyone can call an API without the app.
//
// GET              ?before=<created>&q=<name>  a page, newest first
// GET              ?sort=liked|used&skip=<n>&q=<name>  the same, those first
// GET              ?id=<uuid>                  one mascot
// POST   {action: "publish", design, author?}  {id, status, key?}, to be reviewed
// POST   {action: "review", key}               one in any state, for the maintainer
// POST   {action: "status", id, key}           its author asks how it went
// POST   {action: "remove", id, key}
// POST   {action: "report", id}
// POST   {action: "like", id, device, on}  {likes, uses}
// POST   {action: "use", id, device}       {likes, uses}

const PAGE = 48;
const SORTS: Record<string, string> = { liked: "like", used: "use" };
const MAX_SKIP = 10_000;
const MAX_BODY = 16 * 1024;
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/;

class Problem extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
  ) {
    super(code);
  }
}

/** Neon's connection string: whoever holds it owns the database. */
function connection(): string {
  const url = process.env.DATABASE_URL;
  if (!url) throw new Error("DATABASE_URL is not set");
  return url;
}

/** Runs one of the functions in `database/migrations`. Their names come from
 *  this file; what a visitor sends goes only as parameters. */
async function database(call: string, args: Record<string, unknown>): Promise<unknown> {
  const names = Object.keys(args).map((name, at) => `${name} => $${at + 1}`);
  const [row] = await neon(connection()).query(
    `select public.${call}(${names.join(", ")}) as answer`,
    Object.values(args),
    { fetchOptions: { signal: AbortSignal.timeout(8_000) } },
  );
  return row?.answer ?? null;
}

const sha256 = (text: string) => createHash("sha256").update(text).digest("hex");

/** One connection holds a whole IPv6 /64: counting single addresses would let
 *  the same person be as many as they like. */
function household(address: string): string {
  if (!address.includes(":") || address.includes(".")) return address;
  const [start, end] = address.split("::");
  const groups = start ? start.split(":") : [];
  if (end !== undefined) {
    const rest = end ? end.split(":") : [];
    while (groups.length + rest.length < 8) groups.push("0");
    groups.push(...rest);
  }
  return groups
    .slice(0, 4)
    .map((group) => Number.parseInt(group, 16).toString(16))
    .join(":");
}

/** Who is asking, for one purpose only: the address itself is never kept. */
function caller(request: Request, purpose: string): string {
  // Vercel sets this one itself; a visitor cannot.
  const address = household(request.headers.get("x-real-ip") ?? "unknown");
  return createHmac("sha256", connection()).update(`${purpose}\n${address}`).digest("hex");
}

/** Vercel may keep what is public for a minute; a browser asks every time, so
 *  one taken down does not linger. */
function json(body: unknown, status = 200, shared = false): Response {
  return new Response(JSON.stringify(body), {
    status,
    headers: {
      "Cache-Control": "no-store",
      ...(shared && { "Vercel-CDN-Cache-Control": "max-age=60" }),
      "Content-Type": "application/json; charset=utf-8",
    },
  });
}

async function read(request: Request): Promise<Response> {
  const query = new URL(request.url, "https://muelle.crafter.run").searchParams;
  const id = query.get("id");
  if (id !== null) {
    if (!UUID.test(id)) throw new Problem(400, "invalid");
    const mascot = await database("get_mascot", { wanted: id });
    if (!mascot) throw new Problem(404, "missing");
    return json(mascot, 200, true);
  }
  const before = query.get("before");
  if (before !== null && (before.length > 40 || Number.isNaN(Date.parse(before))))
    throw new Problem(400, "invalid");
  const wanted = query.get("q")?.trim().slice(0, 24) || null;
  const sort = query.get("sort");
  const skip = Number(query.get("skip") ?? 0);
  if (sort !== null && !Object.hasOwn(SORTS, sort)) throw new Problem(400, "invalid");
  if (!Number.isInteger(skip) || skip < 0 || skip > MAX_SKIP) throw new Problem(400, "invalid");
  // One more than a page tells whether there is another.
  const how_many = PAGE + 1;
  const found = (await (sort === null
    ? database("list_mascots", { before, wanted, how_many })
    : database("top_mascots", { by_kind: SORTS[sort], wanted, how_many, skip }))) as {
    mascots: unknown[];
    total: number;
  };
  return json(
    { ...found, mascots: found.mascots.slice(0, PAGE), more: found.mascots.length > PAGE },
    200,
    true,
  );
}

async function readBody(request: Request): Promise<Record<string, unknown>> {
  // JSON only: another site cannot send it from a visitor's browser.
  if (!request.headers.get("content-type")?.startsWith("application/json"))
    throw new Problem(415, "invalid");
  if (Number(request.headers.get("content-length") ?? 0) > MAX_BODY)
    throw new Problem(413, "invalid");
  const text = await request.text();
  if (text.length > MAX_BODY) throw new Problem(413, "invalid");
  try {
    const body: unknown = JSON.parse(text);
    if (typeof body === "object" && body !== null) return body as Record<string, unknown>;
  } catch {
    // Refused below, like any other body that is not an object.
  }
  throw new Problem(400, "invalid");
}

async function write(request: Request): Promise<Response> {
  const body = await readBody(request);
  if (body.action === "publish") {
    const design = checkDesign(body.design);
    if (!design) throw new Problem(422, "drawing");
    const { name, ...drawing } = design;
    const key = randomBytes(24).toString("base64url");
    const author = typeof body.author === "string" ? tidyName(body.author.slice(0, 200)) : "";
    const result = (await database("publish_mascot", {
      new_name: name,
      new_author: author || null,
      new_design: design,
      new_fingerprint: sha256(JSON.stringify(drawing)),
      new_publisher: caller(request, `publish ${new Date().toISOString().slice(0, 10)}`),
      new_key_hash: sha256(key),
    })) as { id?: string; mine?: boolean; status?: string; problem?: string };
    if (result.problem) throw new Problem(result.problem === "busy" ? 429 : 403, result.problem);
    const { id, status } = result;
    return json(result.mine ? { id, status, key } : { id, status });
  }
  if (body.action === "review") {
    // Not in the address, which is kept in logs.
    if (typeof body.key !== "string" || !UUID.test(body.key)) throw new Problem(400, "invalid");
    const mascot = await database("review_mascot", { wanted: body.key });
    if (!mascot) throw new Problem(404, "missing");
    return json(mascot);
  }
  const { id } = body;
  if (typeof id !== "string" || !UUID.test(id)) throw new Problem(400, "invalid");
  if (body.action === "report") {
    await database("report_mascot", { wanted: id, by_reporter: caller(request, `report ${id}`) });
    return json({});
  }
  if (body.action === "like" || body.action === "use") {
    const purpose = `${body.action} ${id}`;
    // Whoever shares a connection still counts apart, up to a few: a device's
    // number is made by its own browser, so it proves nothing.
    const device = typeof body.device === "string" && UUID.test(body.device) ? body.device : null;
    const counts = await database("mark_mascot", {
      wanted: id,
      as_kind: body.action,
      by_person: caller(request, device ? `${purpose} ${device}` : purpose),
      by_home: caller(request, purpose),
      leave: body.action === "use" || body.on !== false,
    });
    if (!counts) throw new Problem(404, "missing");
    return json(counts);
  }
  if (body.action === "status" && typeof body.key === "string") {
    const status = await database("mascot_status", { wanted: id, with_key_hash: sha256(body.key) });
    if (!status) throw new Problem(404, "missing");
    return json(status);
  }
  if (body.action === "remove" && typeof body.key === "string") {
    if (!(await database("remove_mascot", { wanted: id, with_key_hash: sha256(body.key) }))) {
      throw new Problem(404, "missing");
    }
    return json({});
  }
  throw new Problem(400, "invalid");
}

export default {
  async fetch(request: Request): Promise<Response> {
    try {
      if (request.method === "GET") return await read(request);
      if (request.method === "POST") return await write(request);
      return new Response(null, {
        status: 405,
        headers: { Allow: "GET, POST", "Cache-Control": "no-store" },
      });
    } catch (error) {
      if (error instanceof Problem) return json({ problem: error.code }, error.status);
      console.error("Mascot gallery", error);
      return json({ problem: "unavailable" }, 502);
    }
  },
};
