import { afterEach, expect, spyOn, test } from "bun:test";
import { httpDate } from "../react/http-cache";
import { startNavigation } from "../react/navigation";
import { forgetPage } from "../react/page-cache";

import { mockGlobal } from "./browser-globals";

const restoreGlobals: (() => void)[] = [];
type AnchorOptions = { target?: string; download?: boolean; rel?: string };

// The transport, clock and events are controlled separately so a click can
// adopt a read before its headers arrive.
function browser(initialLifetime = 300, initialState: unknown = null, withNavigation = true, sessionIndependent = true) {
  const location = Object.assign(new URL("https://example.test/start"), {
    assign: (url: string) => fallbacks.push(["assign", url]),
    reload: () => fallbacks.push(["reload", location.href]),
    replace: (url: string) => fallbacks.push(["replace", url]),
  });
  const fallbacks: string[][] = [];
  const pushes: string[] = [];
  const prevented: string[] = [];
  const renders: unknown[] = [];
  const requests: { href: string; init: RequestInit; reject: () => void; finish: (ttl?: number, policy?: string, status?: number, headers?: Record<string, string>, epoch?: string, revision?: string, independent?: boolean, buildId?: string, lang?: string) => void }[] = [];
  const listeners = new Map<string, Function>();
  const timers = new Map<number, Function>();
  const props = { textContent: "" };
  const streams: Stream[] = [];
  class Stream {
    readyState = 1;
    onmessage?: Function;
    onerror?: Function;
    constructor(public url: string) { streams.push(this); }
    close() { this.readyState = 2; }
  }
  const listen = (type: string, fn: Function) => listeners.set(type, fn);
  const window = {
    location, EventSource: Stream,
    navigation: withNavigation ? { currentEntry: { key: "initial" }, addEventListener: listen } : undefined,
    navigator: { locks: { request: (_: string, __: unknown, fn: Function) => fn({}) } as { request: Function } | undefined },
    scrollX: 0, scrollY: 0,
    addEventListener: listen, scrollTo(x: number, y: number) { this.scrollX = x; this.scrollY = y; },
    history: {
      state: initialState,
      pushState(state: unknown, _: string, href: string) { this.state = state; if (window.navigation) window.navigation.currentEntry.key = String(pushes.length); pushes.push(href); location.href = href; listeners.get("currententrychange")?.({ navigationType: "push" }); },
      replaceState(state: unknown, _: string, href?: string) { this.state = state; if (href) location.href = href; },
    },
    setTimeout(fn: Function) { const id = ++nextTimer; timers.set(id, fn); return id; },
    clearTimeout(id: number) { timers.delete(id); },
    fetch(href: string, init: RequestInit) {
      return new Promise((resolve, reject) => {
        const version = requests.length + 1;
        requests.push({ href, init, reject: () => reject(new TypeError("fetch failed")), finish(ttl = 300, policy = "", status = 200, headers = {}, epoch = "replicaA", revision = "0", independent = true, buildId = "release-a", lang = "en") {
          // A header passed as "" is left out, as on an empty 204.
          const fields = Object.entries({ "Content-Type": "application/vnd.rustjx.page+json", "Cache-Control": policy, ...headers }).filter(([, value]) => value !== "");
          resolve({ ok: status >= 200 && status < 300, status, url: href,
            headers: new Headers(fields),
            json: async () => ({ lang, buildId, sessionIndependent: independent, view: "post", props: { version, text: "<<example" }, head: "", cacheSeconds: ttl, revalidation: { cursor: epoch + "-" + revision, keys: [] } }),
          });
        } });
      });
    },
  };
  let nextTimer = 0;
  const document = {
    documentElement: { lang: "en" },
    addEventListener: listen, querySelector: () => null,
    createElement: () => ({ content: {} }), getElementById: () => props,
    head: { querySelectorAll: () => [], append() {} },
  };
  restoreGlobals.push(mockGlobal("window", window));
  restoreGlobals.push(mockGlobal("document", document));
  startNavigation({ lang: "en", buildId: "release-a", sessionIndependent, view: "initial", props: {}, cacheSeconds: initialLifetime, revalidation: { keys: [], cursor: "replicaA-0" } },
    page => renders.push(page.props));
  const ready = () => streams.at(-1)!.onmessage!({ data: "ready", lastEventId: "replicaA-1" });
  if (initialLifetime) ready();
  function link(type: string, path: string, event: Record<string, unknown> = {}, options: AnchorOptions = {}) {
    const anchor = { href: new URL(path, location).href, target: options.target ?? "",
      hasAttribute: (a: string) => a === "data-rustjx-prefetch" || (a === "download" && !!options.download),
      relList: { contains: (rel: string) => rel === options.rel } };
    listeners.get(type)!({ button: 0, ...event, preventDefault() { prevented.push(path); }, target: { closest: () => anchor } });
  }
  return { window, link, requests, renders, fallbacks, pushes, prevented, props, streams, location, listeners, timers, ready,
    hover: (path: string) => link("mouseover", path), click: (path: string, event?: Record<string, unknown>, options?: AnchorOptions) => link("click", path, event, options),
    clear: (path: string) => globalThis.window.RustJX!.clearPageCache(path) };
}
const settle = () => Bun.sleep(0);
afterEach(() => {
  forgetPage();
  for (const restore of restoreGlobals.splice(0).reverse()) restore();
});

test("modified and middle clicks keep native browser behavior", async () => {
  const tab = browser();
  for (const event of [{ metaKey: true }, { ctrlKey: true }, { shiftKey: true }, { altKey: true }, { button: 1 }]) {
    tab.click("/post", event);
  }
  await settle();
  expect(tab.requests).toEqual([]);
  expect(tab.prevented).toEqual([]);
  expect(tab.pushes).toEqual([]);
  expect(tab.renders).toEqual([]);
  tab.click("/post");
  expect(tab.requests.length).toBe(1);
  expect(tab.prevented).toEqual(["/post"]);
});

for (const [attribute, options] of [
  ["target=_blank", { target: "_blank" }],
  ["download", { download: true }],
  ["rel=external", { rel: "external" }],
] as const) {
  test(`links with ${attribute} keep native browser behavior`, async () => {
    const tab = browser();
    tab.click("/post", {}, options);
    await settle();
    expect(tab.prevented).toEqual([]);
    expect(tab.requests).toEqual([]);
    expect(tab.pushes).toEqual([]);

    tab.click("/post");
    expect(tab.prevented).toEqual(["/post"]);
    expect(tab.requests.length).toBe(1);
  });
}

for (const [ttl, policy] of [[0, ""], [300, "no-store"], [300, 'no-cache="Set-Cookie"']] as const) {
  test(`an adopted prefetch respects lifetime ${ttl} and policy '${policy}'`, async () => {
    const tab = browser();
    tab.hover("/post");
    tab.click("/post");
    tab.requests[0].finish(ttl, policy);
    await settle();
    expect(tab.requests.length).toBe(2);
    expect(tab.renders).toEqual([]);
    tab.requests[1].finish();
    await settle();
    expect(tab.renders).toEqual([{ version: 2, text: "<<example" }]);
    expect(tab.props.textContent).toContain("\\u003c\\u003c");
  });
}

test("SSR, expiry and eviction allow an exact self-link to refresh without adding history", async () => {
  const tab = browser();
  for (const [i, ttl] of [0, 300, 300].entries()) {
    if (i === 2) tab.clear("/start");
    tab.click("/start");
    expect(tab.requests.length).toBe(i + 1);
    tab.requests[i].finish(ttl);
    await settle();
  }
  expect(tab.pushes).toEqual([]);
  tab.click("/start#heading");
  expect(tab.requests.length).toBe(3);
});

test("prefetch tracks cancelled reads until settlement and bounds retained results", async () => {
  const tab = browser();
  for (let i = 0; i < 10; i++) tab.hover("/p" + i);
  expect(tab.requests.length).toBe(4);
  tab.clear("/p0");
  expect(tab.requests[0].init.signal?.aborted).toBe(true);
  tab.hover("/p0");
  expect(tab.requests.length).toBe(4);
  tab.requests.forEach(req => req.finish());
  await settle();
  for (let i = 10; i < 30; i++) {
    tab.hover("/p" + i);
    tab.requests.at(-1)!.finish();
    await settle();
  }
  expect(tab.timers.size).toBe(16);
  for (const expire of [...tab.timers.values()]) expire();
  expect(tab.timers.size).toBe(0);
  tab.hover("/p29");
  expect(tab.requests.length).toBe(25);
});

test("a closed stream can reconnect and manual redirects use document navigation", async () => {
  const tab = browser();
  tab.streams[0].close();
  tab.streams[0].onerror!();
  tab.hover("/post");
  expect(tab.streams.length).toBe(2);
  expect(tab.requests.length).toBe(0);
  tab.ready();
  tab.click("/redirect#original");
  expect(tab.requests[1].init.redirect).toBe("manual");
  tab.requests[1].finish(0, "", 302);
  await settle();
  expect(tab.fallbacks).toEqual([["assign", "https://example.test/redirect#original"]]);
});

for (const traversal of [false, true]) {
  test(`repeated invalidation falls back after three reads (traversal=${traversal})`, async () => {
    const tab = browser();
    if (traversal) {
      tab.location.pathname = "/post";
      tab.listeners.get("popstate")!();
    } else tab.click("/post");
    for (let i = 0; i < 3; i++) {
      tab.clear("/post");
      tab.requests[i].finish();
      await settle();
    }
    expect(tab.requests.length).toBe(3);
    expect(tab.pushes).toEqual([]);
    expect(tab.renders).toEqual([]);
    expect(tab.fallbacks).toEqual([[traversal ? "reload" : "assign", "https://example.test/post"]]);
  });
}

for (const traversal of [true, false]) {
  test("fragment fallback reloads the selected document (traversal=" + traversal + ")", async () => {
    const tab = browser();
    if (traversal) {
      tab.location.href = "https://example.test/post#article";
      tab.listeners.get("popstate")!();
      tab.requests[0].reject();
    } else {
      tab.renders.push = () => { throw new Error("render failed"); };
      tab.click("/post#article");
      tab.requests[0].finish();
    }
    await settle();
    expect(tab.fallbacks).toEqual([["reload", "https://example.test/post#article"]]);
    expect(tab.pushes.length).toBe(traversal ? 0 : 1);
  });
}

test("self-link refreshes a positive lifetime only after expiry", async () => {
  const clock = spyOn(Date, "now").mockReturnValue(1000);
  try {
    const tab = browser();
    tab.click("/start");
    tab.requests[0].finish(1);
    await settle();
    clock.mockReturnValue(1999);
    tab.click("/start");
    expect(tab.requests.length).toBe(1);
    clock.mockReturnValue(2000);
    tab.click("/start");
    expect(tab.requests.length).toBe(2);
    expect(tab.pushes).toEqual([]);
  } finally { clock.mockRestore(); }
});

for (const [policy, headers, epoch] of [
  ["", { Vary: "Cookie" }, "replicaA"],
  ["", { Vary: "*" }, "replicaA"],
  ['feature="one, max-age=300, two"', { Expires: "Thu, 01 Jan 1970 00:00:00 GMT" }, "replicaA"],
  [String.raw`feature="one\", max-age=300, two"`, { Expires: "Thu, 01 Jan 1970 00:00:00 GMT" }, "replicaA"],
  ["", { Expires: "2099-12-31T23:59:59Z" }, "replicaA"],
  ["max-age=0", {}, "replicaA"],
  ["max-age=10", { Age: "10" }, "replicaA"],
  ["", { Vary: "Accept" }, "replicaB"],
] as [string, Record<string, string>, string][]) {
  test(`prefetch and visited cache respect ${JSON.stringify({policy, headers, epoch})}`, async () => {
    const tab = browser();
    tab.hover("/post");
    tab.requests[0].finish(300, policy, 200, headers, epoch);
    await settle();
    tab.click("/post");
    expect(tab.requests.length).toBe(2);
    tab.requests[1].finish(300, policy, 200, headers, epoch);
    await settle();
    tab.click("/post");
    expect(tab.requests.length).toBe(3);
  });
}

for (const terminal of [true, false]) {
  test("queued prefetches follow their stream lease (terminal=" + terminal + ")", async () => {
    const tab = browser(0);
    for (let i = 0; i < 4; i++) tab.hover("/old" + i);
    const stream = tab.streams[0];
    stream.readyState = terminal ? 2 : 0;
    stream.onerror!();
    tab.hover("/new");
    await settle();
    expect(tab.streams.length).toBe(terminal ? 2 : 1);
    tab.ready();
    expect(tab.requests.map(r => new URL(r.href).pathname))
      .toEqual(terminal ? ["/new"] : ["/old0", "/old1", "/old2", "/old3"]);
  });
}

test("a single focus opens a stream and starts prefetch on readiness", () => {
  const tab = browser(0);
  tab.link("focusin", "/post");
  expect(tab.streams.length).toBe(1);
  expect(tab.requests.length).toBe(0);
  tab.ready();
  expect(tab.requests.length).toBe(1);
});

for (const cancel of [true, false]) {
  test(`a rejected adopted prefetch retries only for a live visit (cancel=${cancel})`, async () => {
    const tab = browser();
    tab.hover("/post");
    tab.click("/post");
    if (cancel) tab.listeners.get("pagehide")!();
    tab.requests[0].reject();
    await settle();
    expect(tab.requests.length).toBe(cancel ? 1 : 2);
    if (!cancel) {
      tab.requests[1].finish();
      await settle();
      expect(tab.location.pathname).toBe("/post");
    }
    expect(tab.fallbacks).toEqual([]);
  });
}

test("BFCache restore cancels the old read and reconciles a pending traversal", async () => {
  const tab = browser();
  tab.location.pathname = "/back";
  tab.listeners.get("popstate")!();
  tab.listeners.get("pagehide")!();
  expect(tab.requests[0].init.signal?.aborted).toBe(true);
  tab.listeners.get("pageshow")!({ persisted: true });
  tab.requests[0].finish();
  await settle();
  expect(tab.renders).toEqual([]);
  tab.requests[1].finish();
  await settle();
  expect(tab.renders.length).toBe(1);
  expect(tab.pushes).toEqual([]);
});

for (const state of [17, ["foreign"]]) test("traversal preserves application state " + JSON.stringify(state), async () => {
  const tab = browser(300, state);
  expect(tab.window.history.state).toEqual(state);
  const originalEntry = tab.window.history.state;
  tab.window.scrollY = 1200;
  tab.click("/short");
  tab.requests[0].finish();
  await settle();
  expect(tab.window.scrollY).toBe(0);
  tab.location.pathname = "/start";
  tab.window.history.state = originalEntry;
  tab.window.navigation!.currentEntry.key = "initial";
  tab.listeners.get("popstate")!();
  expect(tab.window.scrollY).toBe(0);
  tab.requests[1].finish();
  await settle();
  expect(tab.window.scrollY).toBe(1200);
  expect(tab.window.history.state).toEqual(state);
  tab.window.scrollY = 200;
  tab.location.hash = "#heading";
  tab.listeners.get("popstate")!();
  expect(tab.window.scrollY).toBe(200);
  expect(tab.requests.length).toBe(2);
});

test("legacy Back keeps the native scroll range until the uncached page renders", async () => {
  const tab = browser(0, 17, false);
  const viewport = { clientWidth: 800, clientHeight: 600, scrollWidth: 800, scrollHeight: 2400 };
  let spacer: { style: { height: string } } | undefined;
  Object.assign(document, {
    scrollingElement: viewport,
    documentElement: { append(node: typeof spacer) { spacer = node; } },
    createElement: () => ({ style: {}, remove() { spacer = undefined; } }),
  });

  tab.window.scrollY = 1200;
  tab.click("/short");
  tab.requests[0].finish(0);
  await settle();
  viewport.scrollHeight = viewport.clientHeight;
  tab.location.pathname = "/start";
  tab.window.history.state = 17;
  tab.listeners.get("popstate")!();
  expect(spacer!.style.height).toBe("1800px");
  // The browser restores its selected entry before the delayed fetch finishes.
  tab.window.scrollY = 1200;
  tab.renders.push = () => { tab.window.scrollY = 0; return 0; };
  tab.requests[1].finish(0);
  await settle();
  expect(tab.window.scrollY).toBe(1200);
  expect(tab.window.history.state).toBe(17);
  expect(spacer).toBeUndefined();
});

test("a disconnected visit cannot acknowledge a missed invalidation", async () => {
  const tab = browser();
  tab.click("/saved");
  tab.requests[0].finish();
  await settle();
  tab.listeners.get("pagehide")!();
  const locks = tab.window.navigator.locks;
  tab.window.navigator.locks = undefined;
  tab.listeners.get("pageshow")!({ persisted: true });
  tab.click("/other");
  tab.requests[1].finish(300, "", 200, {}, "replicaA", "2");
  await settle();
  tab.window.navigator.locks = locks;
  tab.hover("/saved");
  const reconnect = tab.streams.at(-1)!;
  expect(reconnect.url).toContain("since=replicaA-1");
  reconnect.onmessage!({ data: "reset", lastEventId: "replicaA-2" });
  tab.click("/saved");
  expect(tab.requests.length).toBe(3);
  tab.requests[2].finish();
  await settle();
  expect(tab.renders.at(-1)).toMatchObject({ version: 3 });
});

for (const via of ["hover", "click"] as const) {
  test(`rejecting streaming non-page data cancels the body on ${via}`, async () => {
    const tab = browser();
    let cancelled = false;
    const body = new ReadableStream({ cancel() { cancelled = true; } });
    tab.window.fetch = async () => ({
      url: "https://example.test/feed", status: 200, ok: true, body,
      headers: new Headers({ "content-type": "text/event-stream" }),
    });
    tab[via]("/feed");
    await settle();
    expect(cancelled).toBe(true);
    expect(tab.fallbacks.length).toBe(via === "click" ? 1 : 0);
  });
}

for (const mode of ["auto", "manual", "switch during render"]) {
  test("tagged traversal respects scroll restoration: " + mode, async () => {
    const tab = browser(0);
    tab.window.scrollY = 800;
    tab.click("/short");
    tab.requests[0].finish(0);
    await settle();
    const history = Object.assign(tab.window.history, { scrollRestoration: mode === "manual" ? "manual" : "auto" });
    tab.location.pathname = "/start";
    tab.window.navigation!.currentEntry.key = "initial";
    const scroll = spyOn(tab.window, "scrollTo");
    tab.renders.push = () => {
      if (mode === "switch during render") history.scrollRestoration = "manual";
      tab.window.scrollY = 25;
      return 0;
    };
    tab.listeners.get("popstate")!();
    tab.requests[1].finish(0);
    await settle();
    expect(scroll.mock.calls.length).toBe(mode === "auto" ? 1 : 0);
    expect(tab.window.scrollY).toBe(mode === "auto" ? 800 : 25);
  });
}

test("a failed fragment click during Back reloads the selected entry", async () => {
  const tab = browser(0);
  tab.location.pathname = "/back";
  tab.listeners.get("popstate")!();
  tab.click("/back#target");
  tab.requests[1].reject();
  await settle();
  expect(tab.fallbacks).toEqual([["reload", "https://example.test/back#target"]]);
  expect(tab.pushes).toEqual([]);
});

// A server-only page answers navigation with an empty 204 and no page media type.
const serverOnly = { "Content-Type": "", "Vary": "Accept" };

test("clicking a server-only page falls back to a full page load", async () => {
  const tab = browser();
  tab.click("/static");
  expect(tab.prevented).toEqual(["/static"]);
  tab.requests[0].finish(0, "", 204, serverOnly);
  await settle();
  expect(tab.renders).toEqual([]);
  expect(tab.pushes).toEqual([]);
  expect(tab.fallbacks).toEqual([["assign", "https://example.test/static"]]);
});

test("hovering a server-only page prefetches without navigating", async () => {
  const tab = browser();
  tab.hover("/static");
  expect(tab.requests.length).toBe(1);
  tab.requests[0].finish(0, "", 204, serverOnly);
  await settle();
  expect(tab.renders).toEqual([]);
  expect(tab.pushes).toEqual([]);
  expect(tab.fallbacks).toEqual([]);

  // The failed prefetch is not reused: the click asks again and loads the document.
  tab.click("/static");
  expect(tab.requests.length).toBe(2);
  tab.requests[1].finish(0, "", 204, serverOnly);
  await settle();
  expect(tab.fallbacks).toEqual([["assign", "https://example.test/static"]]);
});

test("navigation accepts a mixed-case page media type with parameters", async () => {
  const tab = browser(0);
  tab.click("/post");
  tab.requests[0].finish(0, "", 200, { "Content-Type": "Application/Vnd.RustJX.Page+Json ; charset=UTF-8" });
  await settle();
  expect(tab.renders.length).toBe(1);
  expect(tab.fallbacks).toEqual([]);
});

test("a private article is fetched again after switching accounts, including an exact self-link", async () => {
  const tab = browser();
  const account = (i: number) => tab.requests[i].finish(300, "private", 200, {}, "replicaA", "1", false);
  tab.hover("/account");
  account(0);
  await settle();
  tab.click("/account");
  account(1);
  await settle();
  tab.click("/account");
  expect(tab.requests.length).toBe(3);
  account(2);
  await settle();
  tab.click("/public");
  tab.requests[3].finish();
  await settle();
  tab.click("/account");
  expect(tab.requests.length).toBe(5);
  account(4);
  await settle();
  expect(tab.renders.at(-1)).toMatchObject({ version: 5 });
});

test("incompatible page data falls back before rendering the existing view", async () => {
  const tab = browser();
  tab.click("/post");
  tab.requests[0].finish(300, "", 200, {}, "replicaB", "1", true, "release-b");
  await settle();
  expect(tab.renders).toEqual([]);
  expect(tab.fallbacks).toEqual([["assign", "https://example.test/post"]]);
});

test("a foreign same-URL history push saves its own scroll offset", async () => {
  const tab = browser(0);
  const state = { app: 42 };
  tab.window.history.pushState(state, "", tab.location.href);
  const key = tab.window.navigation!.currentEntry.key;
  tab.window.scrollY = 940;
  tab.click("/short");
  tab.requests[0].finish(0);
  await settle();
  tab.location.pathname = "/start";
  tab.window.history.state = state;
  tab.window.navigation!.currentEntry.key = key;
  tab.listeners.get("popstate")!();
  tab.requests[1].finish(0);
  await settle();
  expect(tab.window.scrollY).toBe(940);
  expect(tab.window.history.state).toBe(state);
});

for (const hasId of [false, true]) test("cross-page fragments match named anchors, ID present=" + hasId, async () => {
  const tab = browser(0);
  const seen: string[] = [];
  Object.assign(document, {
    getElementById: (id: string) => id !== "section" ? tab.props : hasId ? { scrollIntoView: () => seen.push("id") } : null,
    getElementsByName: () => [{ localName: "input" }, { localName: "a", scrollIntoView: () => seen.push("name") }],
  });
  tab.click("/post#section");
  tab.requests[0].finish(0);
  await settle();
  expect(seen).toEqual([hasId ? "id" : "name"]);
});

test("persisted session-sensitive DOM stays hidden until the fresh response renders", async () => {
  const tab = browser();
  const values = new Map<string,string>();
  Object.assign(document, { documentElement: { style: {
    getPropertyValue: (key: string) => values.get(key) ?? "",
    getPropertyPriority: () => "",
    setProperty: (key: string, value: string) => values.set(key, value),
  } } });
  tab.click("/account");
  tab.requests[0].finish(300, "private", 200, {}, "replicaA", "1", false);
  await settle();
  tab.window.scrollY = 480;
  tab.listeners.get("pagehide")!({ persisted: true });
  tab.window.scrollY = 0;
  tab.listeners.get("pageshow")!({ persisted: true });
  Object.assign(document, { getElementById: (id: string) => id === "details" ? { scrollIntoView() {} } : tab.props });
  tab.click("/account#details");
  tab.location.hash = "details";
  tab.listeners.get("popstate")!();
  expect(tab.requests[1].init.signal?.aborted).toBe(false);
  expect(values.get("display")).toBe("none");
  expect(tab.requests.length).toBe(2);
  tab.requests[1].finish(300, "private", 200, {}, "replicaA", "1", false);
  await settle();
  expect(values.get("display")).toBe("");
  expect(tab.location.hash).toBe("#details");
  expect(tab.renders.at(-1)).toMatchObject({ version: 2 });
});

test("direct traversal saves the outgoing application entry after a same-URL push", async () => {
  const tab = browser(0);
  tab.window.scrollY = 210;
  tab.window.history.pushState({ app: true }, "", tab.location.href);
  const appKey = tab.window.navigation!.currentEntry.key;
  tab.window.scrollY = 980;
  const traverse = async (path: string, key: string) => {
    tab.location.pathname = path;
    tab.window.navigation!.currentEntry.key = key;
    tab.listeners.get("popstate")!();
    if (tab.requests.at(-1)) tab.requests.at(-1)!.finish(0);
    await settle();
  };
  await traverse("/short", "short");
  await traverse("/start", appKey);
  expect(tab.window.scrollY).toBe(980);
  await traverse("/short", "short");
  await traverse("/start", "initial");
  expect(tab.window.scrollY).toBe(210);
});

for (const manual of [true, false]) test("legacy private BFCache preserves its entry scroll, manual=" + manual, async () => {
  const tab = browser(0, { app: true }, false, false);
  Object.assign(tab.window.history, { scrollRestoration: manual ? "manual" : "auto" });
  Object.assign(document, { documentElement: { style: {
    getPropertyValue: () => "", getPropertyPriority: () => "",
    setProperty() {},
  } } });
  tab.window.scrollY = 620;
  tab.listeners.get("pagehide")!({ persisted: true });
  tab.window.scrollY = 0; // Simulate a browser that has not restored the offset yet.
  tab.listeners.get("pageshow")!({ persisted: true });
  tab.requests[0].finish(0);
  await settle();
  expect(tab.window.scrollY).toBe(manual ? 0 : 620);
  expect(tab.window.history.state).toEqual({ app: true });
});

test("valid HTTP Expires allows a fresh prefetch to serve a click", async () => {
  const tab = browser();
  tab.hover("/future");
  tab.requests[0].finish(300, 'feature="max-age=0, later"', 200, { Expires: new Date(Date.now() + 60_000).toUTCString() });
  await settle();
  tab.click("/future");
  await settle();
  expect(tab.requests.length).toBe(1);
  expect(tab.renders.length).toBe(1);
});

test("HTTP dates use the wire calendar, UTC and the rolling two-digit year", () => {
  const now = Date.UTC(2026, 11, 6);
  for (const date of ["Sun, 06 Nov 1994 08:49:37 GMT", "Sunday, 06-Nov-94 08:49:37 GMT", "Sun Nov  6 08:49:37 1994"]) {
    expect(httpDate(date, now)).toBe(Date.UTC(1994, 10, 6, 8, 49, 37));
  }
  for (const date of ["2099-01-01", "Sun, 31 Feb 2099 00:00:00 GMT", "Mon, 06 Nov 1994 08:49:37 GMT"]) {
    expect(httpDate(date, now)).toBeNaN();
  }
});

test("only announced UTC leap seconds round down to the preceding second", () => {
  const now = Date.UTC(2026, 11, 6);
  for (const date of ["Sat, 31 Dec 2016 23:59:60 GMT", "Saturday, 31-Dec-16 23:59:60 GMT", "Sat Dec 31 23:59:60 2016"]) {
    expect(httpDate(date, now)).toBe(Date.UTC(2016, 11, 31, 23, 59, 59));
  }
  for (const date of ["Sat, 31 Dec 2016 12:00:60 GMT", "Sat, 31 Dec 2022 23:59:60 GMT"]) {
    expect(httpDate(date, now)).toBeNaN();
  }
});

test("the selected page updates html lang on click, cache traversal and 404", async () => {
  const tab = browser();
  tab.hover("/tr/about");
  tab.requests[0].finish(300, "", 200, {}, "replicaA", "1", true, "release-a", "tr");
  await settle();
  expect(document.documentElement.lang).toBe("en");
  tab.click("/tr/about");
  await settle();
  expect(document.documentElement.lang).toBe("tr");
  tab.click("/fr/about");
  tab.requests[1].finish(0, "", 404, {}, "replicaA", "1", false, "release-a", "en");
  await settle();
  expect(document.documentElement.lang).toBe("en");
  tab.location.pathname = "/tr/about";
  tab.listeners.get("popstate")!();
  await settle();
  expect(document.documentElement.lang).toBe("tr");
  expect(tab.requests.length).toBe(2);
  expect(tab.fallbacks).toEqual([]);
});
