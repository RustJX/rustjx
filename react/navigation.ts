/// <reference path="./client.d.ts" />
import {
  cachedPage, forgetPage, rememberPage,
  type LoadedPage, type PageData,
} from "./page-cache";
const pageType = "application/vnd.rustjx.page+json";

async function loadPage(url: URL, signal: AbortSignal): Promise<LoadedPage> {
  const response = await window.fetch(url.href, {
    headers: { Accept: pageType }, signal, mode: "same-origin", cache: "no-store",
  });
  if ((!response.ok && response.status !== 404) || response.headers.get("content-type")?.split(";")[0] !== pageType) {
    throw new Error("Document navigation required");
  }
  const finalUrl = new URL(response.url);
  if (finalUrl.origin !== window.location.origin) throw new Error("Different origin");
  const page: PageData = await response.json();
  const directives = (response.headers.get("cache-control") ?? "").toLowerCase().split(",").map(value => value.trim());
  const noStore = directives.includes("no-store") || directives.includes("no-cache");
  const expiresAt = response.ok ? Date.now() + (page.cacheSeconds ?? 0) * 1000 : 0;
  return { page, href: finalUrl.href, expiresAt, noStore };
}

function localLink(event: Event) {
  const link = (event.target as Element | null)?.closest?.<HTMLAnchorElement>("a[data-rustjx-link][href]");
  if (!link || link.hasAttribute("download") || link.relList.contains("external")) return;
  const target = link.target || document.querySelector("base[target]")?.getAttribute("target");
  if (target && target.toLowerCase() !== "_self") return;
  const url = new URL(link.href);
  if (["http:", "https:"].includes(url.protocol) && url.origin === window.location.origin) return { link, url };
}

export function startNavigation(initial: Omit<PageData, "head">, render: (page: PageData, path: string) => void) {
  let connected = false;
  let displayed = window.location.pathname + window.location.search;
  if (initial.cacheSeconds) {
    const head = Array.from(document.head.querySelectorAll("[data-rustjx-head]"), node => node.outerHTML).join("");
    rememberPage(displayed, {
      page: { ...initial, head }, href: window.location.href,
      expiresAt: Date.now() + initial.cacheSeconds * 1000, noStore: false,
    });
  }
  // Keep the invalidation marks with the read. A late response can resolve to
  // a redirected URL that was unknown when the developer cleared that URL.
  function read(url: URL, signal: AbortSignal) {
    const key = url.pathname + url.search;
    const invalidated = new Set<string | undefined>();
    let finalKey = key;
    let tokens: string[] = [];
    const loading = loadPage(url, signal).then(result => {
      const final = new URL(result.href);
      finalKey = final.pathname + final.search;
      tokens = result.page.revalidation?.keys ?? [];
      return result;
    });
    return {
      loading,
      invalidate(target?: string) { invalidated.add(target); },
      stale() { return invalidated.has(undefined) || invalidated.has(key) || invalidated.has(finalKey) || tokens.some(token => invalidated.has(token)); },
    };
  }
  type Read = ReturnType<typeof read>;
  type Visit = { controller: AbortController; key: string; read?: Read };
  let pending: Visit | undefined;
  const prefetched = new Map<string, Read>();
  let prefetchController: AbortController | undefined;

  function invalidate(key?: string) {
    forgetPage(key);
    pending?.read?.invalidate(key);
    for (const [source, read] of prefetched) {
      read.invalidate(key);
      if (read.stale()) prefetched.delete(source);
    }
  }

  window.RustJX = {
    clearPageCache(path) {
      let key: string | undefined;
      if (path !== undefined) {
        const url = new URL(path, window.location.href);
        if (url.origin !== window.location.origin) throw new TypeError("Expected a same-origin page URL");
        key = url.pathname + url.search;
      }
      invalidate(key);
    },
  };

  let source: EventSource | undefined;
  let cursor = initial.revalidation?.cursor;
  function subscribe() {
    if (!cursor || source || !window.EventSource) return;
    source = new window.EventSource("/_rustjx/revalidation?since=" + encodeURIComponent(cursor));
    source.onmessage = event => {
      cursor = event.lastEventId;
      if (event.data === "reset") invalidate();
      else if (event.data !== "ready") invalidate(event.data);
      connected = true;
    };
    source.onerror = () => {
      connected = false;
      invalidate();
    };
  }
  if (initial.cacheSeconds || document.querySelector("a[data-rustjx-prefetch]")) subscribe();
  window.addEventListener("pagehide", () => {
    source?.close();
    source = undefined;
    connected = false;
  });
  window.addEventListener("pageshow", event => { if (event.persisted) subscribe(); });

  function prefetch(event: Event) {
    const destination = localLink(event);
    if (!destination?.link.hasAttribute("data-rustjx-prefetch")) return;
    const { url } = destination;
    subscribe();
    if (!connected) return;
    const key = url.pathname + url.search;
    if (key === displayed || key === pending?.key || prefetched.has(key) || cachedPage(key)) return;

    prefetchController ??= new AbortController();
    const source = read(url, prefetchController.signal);
    prefetched.set(key, source);
    const forget = () => {
      if (prefetched.get(key) === source) prefetched.delete(key);
    };
    void source.loading.then(result => { if (result.noStore || source.stale()) forget(); }, forget);
  }
  document.addEventListener("mouseover", prefetch);
  document.addEventListener("focusin", prefetch);

  async function visit(url: URL, traversal: boolean) {
    pending?.controller.abort();
    const request = new AbortController();
    const key = url.pathname + url.search;
    const visitRequest: Visit = { controller: request, key };
    pending = visitRequest;
    let replaceOnFailure = traversal;
    try {
      let loaded = connected ? cachedPage(key) : undefined;
      let prepared = connected ? prefetched.get(key) : undefined;
      while (!loaded) {
        const source = prepared ?? read(url, request.signal);
        visitRequest.read = source;
        const result = await source.loading;
        if (request.signal.aborted) return;
        const expired = prepared && result.page.cacheSeconds && result.expiresAt <= Date.now();
        if (!source.stale() && !expired) loaded = result;
        prepared = undefined;
      }
      const { page } = loaded;
      const target = new URL(loaded.href);
      target.hash = url.hash;
      prefetched.clear();
      prefetchController?.abort();
      prefetchController = undefined;
      if (traversal) {
        if (target.href !== window.location.href) window.history.replaceState(window.history.state, "", target.href);
      } else {
        window.history.pushState(null, "", target.href);
        replaceOnFailure = true;
      }
      displayed = target.pathname + target.search;
      if (!source && page.revalidation) cursor = page.revalidation.cursor;
      if (page.cacheSeconds) subscribe();
      rememberPage(displayed, loaded);
      render(page, target.pathname);

      const template = document.createElement("template");
      template.innerHTML = page.head;
      document.head.querySelectorAll("[data-rustjx-head]").forEach(node => node.remove());
      document.head.append(template.content);
      document.getElementById("props")!.textContent =
        JSON.stringify({ view: page.view, props: page.props }).replaceAll("<", "\\u003c");

      if (!traversal) {
        const heading = document.querySelector<HTMLElement>("main h1");
        if (heading) {
          heading.tabIndex = -1;
          heading.focus({ preventScroll: true });
        }
        let fragment = target.hash.slice(1);
        try { fragment = decodeURIComponent(fragment); } catch { /* A literal fragment can contain %. */ }
        const anchor = fragment && document.getElementById(fragment);
        if (anchor) anchor.scrollIntoView();
        else window.scrollTo(0, 0);
      }
    } catch {
      if (!request.signal.aborted) {
        if (replaceOnFailure) window.location.replace(url.href);
        else window.location.assign(url.href);
      }
    } finally {
      if (pending?.controller === request) pending = undefined;
    }
  }

  document.addEventListener("click", event => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const destination = localLink(event);
    if (!destination) return;
    const { url } = destination;
    if (url.pathname + url.search === displayed && displayed === window.location.pathname + window.location.search) {
      pending?.controller.abort();
      if (!url.hash && url.href === window.location.href) event.preventDefault();
      return;
    }
    event.preventDefault();
    void visit(url, false);
  });

  window.addEventListener("popstate", () => {
    pending?.controller.abort();
    if (window.location.pathname + window.location.search !== displayed) {
      void visit(new URL(window.location.href), true);
    }
  });
}
