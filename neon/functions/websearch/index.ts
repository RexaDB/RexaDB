import { attachDatabasePool } from "@neon/functions";
import { makePool, verifyNeonUser } from "../_shared/auth";
import { json } from "../_shared/cors";
import { parseWebRequest, type WebRequest } from "./request";

// Free web search for signed-in RexaDB users. The Exa key stays on the server.
// Queries and URLs are forwarded to Exa and are never logged or stored.

const pool = makePool();
attachDatabasePool(pool);

const EVERYONE = "00000000-0000-0000-0000-000000000000";
const MAX_BODY_CHARS = 16_384;

function limit(name: string, fallback: number): number {
  const value = Number(process.env[name]);
  return Number.isInteger(value) && value > 0 ? value : fallback;
}
const USER_LIMIT = limit("WEB_SEARCH_USER_DAILY_LIMIT", 50);
const GLOBAL_LIMIT = limit("WEB_SEARCH_GLOBAL_DAILY_LIMIT", 1000);

type Reservation = { day: string } | { blocked: "user" | "global" };

/** Count one request against both budgets, or against neither. */
async function reserve(userId: string): Promise<Reservation> {
  const client = await pool.connect();
  try {
    await client.query("BEGIN");
    const { rows } = await client.query<{ day: string }>(
      "SELECT (now() AT TIME ZONE 'utc')::date::text AS day",
    );
    const day = rows[0].day;
    for (const [id, max, blocked] of [
      [userId, USER_LIMIT, "user"],
      [EVERYONE, GLOBAL_LIMIT, "global"],
    ] as const) {
      const result = await client.query(
        `INSERT INTO rexa_private.web_search_usage AS u (day, user_id, used)
         VALUES ($1, $2, 1)
         ON CONFLICT (day, user_id) DO UPDATE SET used = u.used + 1
         WHERE u.used < $3`,
        [day, id, max],
      );
      if (result.rowCount === 0) {
        await client.query("ROLLBACK");
        return { blocked };
      }
    }
    await client.query("COMMIT");
    return { day };
  } catch (error) {
    await client.query("ROLLBACK").catch(() => {});
    throw error;
  } finally {
    client.release();
  }
}

/** Give the request back when Exa did not serve it. */
async function refund(userId: string, day: string): Promise<void> {
  // One row per statement: locking both at once could deadlock with reserve().
  for (const id of [userId, EVERYONE]) {
    await pool
      .query(
        `UPDATE rexa_private.web_search_usage SET used = used - 1
         WHERE day = $1 AND user_id = $2 AND used > 0`,
        [day, id],
      )
      .catch((error) => console.error("websearch refund", error?.message));
  }
}

async function callExa(request: WebRequest, key: string): Promise<unknown[]> {
  const [path, body] =
    request.kind === "search"
      ? [
          "/search",
          {
            query: request.query,
            numResults: request.numResults,
            type: "auto",
            contents: {
              text: { maxCharacters: 3000 },
              highlights: { maxCharacters: 1000 },
            },
          },
        ]
      : ["/contents", { urls: request.urls, text: { maxCharacters: 6000 } }];
  const response = await fetch(`https://api.exa.ai${path}`, {
    method: "POST",
    headers: { "x-api-key": key, "Content-Type": "application/json" },
    body: JSON.stringify(body),
    signal: AbortSignal.timeout(20_000),
  });
  if (!response.ok) throw new Error(`Exa returned HTTP ${response.status}`);
  const data = (await response.json()) as { results?: unknown };
  if (!Array.isArray(data.results)) throw new Error("Exa returned no results");
  return data.results.map((r) => ({
    title: r.title ?? null,
    url: r.url,
    publishedDate: r.publishedDate ?? null,
    author: r.author ?? null,
    text: r.text ?? null,
    highlights: r.highlights ?? null,
  }));
}

export default {
  async fetch(req: Request): Promise<Response> {
    // Native clients only, so there is no CORS preflight to answer.
    if (req.method !== "POST") return json({ error: "Use POST." }, 405);
    const key = process.env.EXA_API_KEY;
    if (!key) return json({ error: "Web search is not configured." }, 503);

    try {
      const user = await verifyNeonUser(req.headers.get("Authorization"));
      if (!user) return json({ error: "Sign in to use web search." }, 401);

      const raw = await req.text();
      if (raw.length > MAX_BODY_CHARS) {
        return json({ error: "Request is too large." }, 413);
      }
      let body: unknown = null;
      try {
        body = JSON.parse(raw);
      } catch {
        // parseWebRequest reports it.
      }
      const request = parseWebRequest(body);
      if (typeof request === "string") return json({ error: request }, 400);

      const slot = await reserve(user.id);
      if ("blocked" in slot) {
        const error =
          slot.blocked === "user"
            ? `You have used today's ${USER_LIMIT} free web searches.`
            : "Free web search has reached its limit for today.";
        return json({ error, scope: slot.blocked }, 429);
      }
      try {
        return json({ results: await callExa(request, key) });
      } catch (error) {
        await refund(user.id, slot.day);
        console.error("websearch upstream", (error as Error).message);
        return json({ error: "Web search is unavailable. Try again." }, 502);
      }
    } catch (error) {
      console.error("websearch failed", (error as Error).message);
      return json({ error: "Web search is unavailable. Try again." }, 500);
    }
  },
};
