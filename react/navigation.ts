/// <reference path="./client.d.ts" />
import {
  cachedPage, forgetPage, rememberPage,
  type LoadedPage, type PageData,
} from "./page-cache";
const pageType = "application/vnd.rustjx.page+json";

async function loadPage(url: URL, signal: AbortSignal): Promise<LoadedPage> {
  const response = await window.fetch(url.href, {
    headers: { Accept: pageType }, signal, redirect: "manual", mode: "same-origin", cache: "no-store",
  });
  if (response.redirected || (!response.ok && response.status !== 404) || response.headers.get("content-type")?.split(";")[0] !== pageType) {
    throw new Error("Document navigation required");
  }
  const finalUrl = new URL(response.url);
  if (finalUrl.origin !== window.location.origin) throw new Error("Different origin");
  const page: PageData = await response.json();
  const directives = (response.headers.get("cache-control") ?? "").toLowerCase().split(",").map(value => value.trim().split("=")[0].trim());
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
  // The final document headers can be set by middleware. Only fetch responses
  // expose Cache-Control to the router, so SSR props are used for hydration only.
  function read(url: URL, signal: AbortSignal) {
    const key = url.pathname + url.search;
    const marks = new Set<string>();
    let invalid = false;
    let tokens: string[] = [];
    const loading = loadPage(url, signal).then(result => {
      tokens = result.page.revalidation?.keys ?? [];
      return result;
    });
    return {
      loading,
      invalidate(target?: string) {
        if (invalid) return;
        if (target === undefined || target === key) invalid = true;
        if (target?.startsWith("p:")) {
          marks.add(target);
          if (marks.size >= 32) invalid = true;
        }
      },
      stale() { return invalid || tokens.some(token => marks.has(token)); },
    };
  }
  type Read = ReturnType<typeof read>;
  type Visit = { controller: AbortController; key: string; read?: Read };
  let pending: Visit | undefined;
  const active = new Map<string, { read: Read; controller: AbortController }>();
  const prepared = new Map<string, { result: LoadedPage; timer: number }>();

  function discard(key: string) {
    const entry = prepared.get(key);
    if (entry) window.clearTimeout(entry.timer);
    prepared.delete(key);
  }

  function invalidate(key?: string) {
    forgetPage(key);
    pending?.read?.invalidate(key);
    for (const [url, entry] of prepared) {
      if (!key || key === url || entry.result.page.revalidation?.keys.includes(key)) discard(url);
    }
    for (const entry of active.values()) {
      entry.read.invalidate(key);
      if (entry.read.stale() && pending?.read !== entry.read) entry.controller.abort();
    }
  }

  function clearPrefetches() {
    for (const key of prepared.keys()) discard(key);
    for (const entry of active.values()) entry.controller.abort();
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
      if (source?.readyState === 2) source = undefined;
      invalidate();
    };
  }
  if (initial.cacheSeconds || document.querySelector("a[data-rustjx-prefetch]")) subscribe();
  window.addEventListener("pagehide", () => {
    clearPrefetches();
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
    if (key === displayed || key === pending?.key || active.has(key) || prepared.has(key) || cachedPage(key)) return;
    if (active.size >= 4) return;
    const controller = new AbortController();
    const speculative = read(url, controller.signal);
    active.set(key, { read: speculative, controller });
    void speculative.loading.then(result => {
      const remaining = result.expiresAt - Date.now();
      if (controller.signal.aborted || speculative.stale() || result.noStore || remaining <= 0) return;
      if (prepared.size >= 16) discard(prepared.keys().next().value!);
      const timer = window.setTimeout(() => discard(key), Math.min(remaining, 60_000));
      prepared.set(key, { result, timer });
    }, () => {}).finally(() => active.delete(key));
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
      const ready = connected ? prepared.get(key)?.result : undefined;
      if (!loaded && ready && ready.expiresAt > Date.now()) loaded = ready;
      discard(key);
      let speculative = connected ? active.get(key) : undefined;
      if (speculative?.controller.signal.aborted) speculative = undefined;
      for (let attempt = 0; !loaded && attempt < 3; attempt++) {
        const current = speculative?.read ?? read(url, request.signal);
        visitRequest.read = current;
        const result = await current.loading;
        if (request.signal.aborted) return;
        const reusable = !result.noStore && result.expiresAt > Date.now();
        if (!current.stale() && (!speculative || reusable)) loaded = result;
        speculative = undefined;
      }
      if (!loaded) throw new Error("Document navigation required");
      const { page } = loaded;
      const target = new URL(loaded.href);
      target.hash = url.hash;
      clearPrefetches();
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
        JSON.stringify({ view: page.view, props: page.props }).replace(/</g, "\\u003c");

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
      if (!url.hash && url.href === window.location.href) {
        event.preventDefault();
        if (!connected || !cachedPage(displayed)) void visit(url, true);
      }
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
