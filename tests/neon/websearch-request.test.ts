import { describe, expect, test } from "bun:test";
import { parseWebRequest } from "../../neon/functions/websearch/request";

describe("parseWebRequest", () => {
  test("trims the query and clamps the result count", () => {
    expect(parseWebRequest({ query: "  neon  " })).toEqual({ kind: "search", query: "neon", numResults: 5 });
    expect(parseWebRequest({ query: "a", numResults: 99 })).toMatchObject({ numResults: 10 });
    expect(parseWebRequest({ query: "a", numResults: -3 })).toMatchObject({ numResults: 1 });
    expect(parseWebRequest({ query: "a", numResults: NaN })).toMatchObject({ numResults: 5 });
  });

  test("rejects unusable input", () => {
    for (const body of [null, "x", {}, { query: " " }, { query: "a".repeat(1001) }]) {
      expect(parseWebRequest(body)).toBeString();
    }
  });

  test("accepts one to five http URLs", () => {
    expect(parseWebRequest({ urls: ["https://a.dev", "https://a.dev"] })).toEqual({ kind: "contents", urls: ["https://a.dev"] });
    for (const urls of [[], "https://a.dev", ["file:///etc/passwd"], ["nope"], [1], Array(6).fill("https://a.dev")]) {
      expect(parseWebRequest({ urls })).toBeString();
    }
  });
});
