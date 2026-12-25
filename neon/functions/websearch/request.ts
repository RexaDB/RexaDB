/** Input validation for the websearch function, kept free of I/O for tests. */

export const MAX_QUERY_CHARS = 1000;
export const MAX_URLS = 5;
export const MAX_RESULTS = 10;

export type WebRequest =
  | { kind: "search"; query: string; numResults: number }
  | { kind: "contents"; urls: string[] };

/** Returns the request, or a message that is safe to show the user. */
export function parseWebRequest(body: unknown): WebRequest | string {
  if (!body || typeof body !== "object") return "Send a JSON object.";
  const { query, numResults, urls } = body as Record<string, unknown>;

  if (urls !== undefined) {
    if (!Array.isArray(urls) || urls.length === 0 || urls.length > MAX_URLS) {
      return `Send between 1 and ${MAX_URLS} URLs.`;
    }
    for (const url of urls) {
      if (typeof url !== "string" || url.length > 2048 || !isHttpUrl(url)) {
        return "Only http and https URLs can be fetched.";
      }
    }
    return { kind: "contents", urls: [...new Set(urls as string[])] };
  }

  const text = typeof query === "string" ? query.trim() : "";
  if (!text) return "Search query is required.";
  if (text.length > MAX_QUERY_CHARS) {
    return `Search queries are limited to ${MAX_QUERY_CHARS} characters.`;
  }
  const count = typeof numResults === "number" ? Math.trunc(numResults) : 5;
  return {
    kind: "search",
    query: text,
    numResults: Math.min(MAX_RESULTS, Math.max(1, count || 5)),
  };
}

function isHttpUrl(value: string): boolean {
  try {
    return ["http:", "https:"].includes(new URL(value).protocol);
  } catch {
    return false;
  }
}
