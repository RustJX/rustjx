import { expect, test } from "bun:test";
import { fileRoute, registerView } from "../react/routes";

test("equivalent dynamic routes report both files, while different matchers coexist", () => {
  const sources = new Map<string, string>();
  for (const dir of ["blog/[id]/edit", "blog/static/edit", "blog/[slug]/view", "blog/{id}/edit"]) {
    registerView(sources, fileRoute(dir), dir + "/page.tsx");
  }
  expect(() => registerView(sources, fileRoute("blog/[slug]/edit"), "blog/[slug]/edit/page.tsx"))
    .toThrow("app/blog/[id]/edit/page.tsx and app/blog/[slug]/edit/page.tsx");
});

test("file routes preserve parameter syntax and encode literal browser path segments", () => {
  expect(fileRoute("release notes/[id]")).toBe("/release%20notes/{id}");
  expect(fileRoute("café/#100%?")).toBe("/caf%C3%A9/%23100%25%3F");
  expect(fileRoute("blog/{slug}")).toBe("/blog/%7Bslug%7D");
  expect(fileRoute("a\tb/c\rd/e\nf")).toBe("/a%09b/c%0Dd/e%0Af");
  expect(fileRoute("team/@docs")).toBe("/team/@docs");
});
