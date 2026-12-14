import { expect, test } from "bun:test";
import { cacheDirectives } from "../react/http-cache";

test("splits and normalizes a Cache-Control directive list", () => {
  expect(cacheDirectives("  Public, MAX-AGE=60, Must-Revalidate  ")).toEqual([
    "public",
    "max-age=60",
    "must-revalidate",
  ]);
});

test("keeps quoted commas within their directive", () => {
  expect(cacheDirectives('public, no-cache="Set-Cookie, Authorization", max-age=60')).toEqual([
    "public",
    'no-cache="set-cookie, authorization"',
    "max-age=60",
  ]);
});

test("keeps an escaped quote and the following comma inside the quoted value", () => {
  const directive = String.raw`extension="one\",two"`;
  expect(cacheDirectives(`${directive}, max-age=60`)).toEqual([directive, "max-age=60"]);
});

test("returns only no-store when a quoted value is unclosed", () => {
  expect(cacheDirectives('public, max-age=60, extension="one,two')).toEqual(["no-store"]);
});
