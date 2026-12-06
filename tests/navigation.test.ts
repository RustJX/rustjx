import { afterEach, expect, test } from "bun:test";
import { startNavigation } from "../react/navigation";
import { forgetPage } from "../react/page-cache";

// The transport, clock and events are controlled separately so a click can
// adopt a read before its headers arrive.
function browser() {
  const location = Object.assign(new URL("https://example.test/start"), {
    assign: (url: string) => fallbacks.push(["assign", url]),
    replace: (url: string) => fallbacks.push(["replace", url]),
  });
  const fallbacks: string[][] = [];
  const pushes: string[] = [];
  const renders: unknown[] = [];
  const requests: { href: string; init: RequestInit; finish: (ttl?: number, policy?: string, status?: number) => void }[] = [];
  const listeners = new Map<string, Function>();
  const timers = new Map<number, Function>();
  const props = { textContent: "" };
  const streams: Stream[] = [];
  class Stream {
    readyState = 1;
    onmessage?: Function;
    onerror?: Function;
    constructor() { streams.push(this); }
    close() { this.readyState = 2; }
  }
  const listen = (type: string, fn: Function) => listeners.set(type, fn);
  const window = {
    location, EventSource: Stream,
    addEventListener: listen, scrollTo() {},
    history: {
      pushState(_: unknown, __: string, href: string) { pushes.push(href); location.href = href; },
      replaceState(_: unknown, __: string, href: string) { location.href = href; },
    },
    setTimeout(fn: Function) { const id = ++nextTimer; timers.set(id, fn); return id; },
    clearTimeout(id: number) { timers.delete(id); },
    fetch(href: string, init: RequestInit) {
      return new Promise(resolve => {
        const version = requests.length + 1;
        requests.push({ href, init, finish(ttl = 300, policy = "", status = 200) {
          resolve({ ok: status === 200, status, url: href,
            headers: new Headers({ "Content-Type": "application/vnd.rustjx.page+json", "Cache-Control": policy }),
            json: async () => ({ view: "post", props: { version, text: "<<example" }, head: "", cacheSeconds: ttl }),
          });
        } });
      });
    },
  };
  let nextTimer = 0;
  const document = {
    addEventListener: listen, querySelector: () => null,
    createElement: () => ({ content: {} }), getElementById: () => props,
    head: { querySelectorAll: () => [], append() {} },
  };
  Object.assign(globalThis, { window, document });
  startNavigation({ view: "initial", props: {}, cacheSeconds: 300, revalidation: { keys: [], cursor: "0" } },
    page => renders.push(page.props));
  const ready = () => streams.at(-1)!.onmessage!({ data: "ready", lastEventId: "1" });
  ready();
  function link(type: string, path: string) {
    const anchor = { href: new URL(path, location).href, hasAttribute: (a: string) => a === "data-rustjx-prefetch",
      relList: { contains: () => false } };
    listeners.get(type)!({ button: 0, preventDefault() {}, target: { closest: () => anchor } });
  }
  return { requests, renders, fallbacks, pushes, props, streams, location, listeners, timers, ready,
    hover: (path: string) => link("mouseover", path), click: (path: string) => link("click", path),
    clear: (path: string) => globalThis.window.RustJX.clearPageCache(path) };
}
const settle = () => Bun.sleep(0);
afterEach(() => {
  forgetPage();
  Reflect.deleteProperty(globalThis, "window");
  Reflect.deleteProperty(globalThis, "document");
});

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
  tab.click("/post#original");
  expect(tab.requests[0].init.redirect).toBe("manual");
  tab.requests[0].finish(0, "", 302);
  await settle();
  expect(tab.fallbacks).toEqual([["assign", "https://example.test/post#original"]]);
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
    expect(tab.fallbacks).toEqual([[traversal ? "replace" : "assign", "https://example.test/post"]]);
  });
}
