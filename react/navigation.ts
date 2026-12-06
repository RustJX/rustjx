/// <reference path="./client.d.ts" />
import { cacheDirectives, httpDate } from "./http-cache";
import { shareRead } from "./shared-read";
import { scrollHistory } from "./scroll";
import { withStreamSlot } from "./stream-slot";
import {
  cachedPage, forgetPage, rememberPage,
  type LoadedPage, type PageData,
} from "./page-cache";
const pageType = "application/vnd.rustjx.page+json";

async function loadPage(url: URL, signal: AbortSignal, buildId: string, mount: string): Promise<LoadedPage> {
  const requestTime = Date.now();
  const response = await window.fetch(url.href, {
    headers: { Accept: pageType }, signal, redirect: "manual", mode: "same-origin", cache: "no-store",
  });
  if (response.redirected || !response.url || new URL(response.url).origin !== window.location.origin || (!response.ok && response.status !== 404) || response.headers.get("content-type")?.split(";")[0].trim().toLowerCase() !== pageType) {
    // Initiate cancellation without making document fallback wait for the producer.
    void response.body?.cancel().catch(() => {});
    throw new Error("Document navigation required");
  }
  const finalUrl = new URL(response.url);
  const received = Date.now();
  const headers = response.headers;
  const directives = cacheDirectives(headers.get("cache-control") ?? "");
  const vary = (headers.get("vary") ?? "").toLowerCase().split(",").map(field => field.trim());
  const noStore = vary.some(field => field !== "" && field !== "accept")
    || directives.some(value => /^(no-cache|no-store)(?:\s*=|$)/.test(value));
  const maxAges = directives.filter(value => /^max-age(?:\s*=|$)/.test(value));
  const date = httpDate(headers.get("date"), received);
  const age = Number(headers.get("age") ?? 0) * 1000;
  const elapsed = Math.max(0, received - requestTime);
  const currentAge = Math.max(Number.isFinite(date) ? received - date : 0, age + elapsed);
  let httpLifetime = Infinity;
  if (maxAges.length) {
    httpLifetime = Math.min(...maxAges.map(value => {
      const seconds = /^max-age\s*=\s*(?:"(\d+)"|(\d+))$/.exec(value);
      return seconds ? Number(seconds[1] ?? seconds[2]) * 1000 : 0;
    })) - currentAge;
  } else if (headers.has("expires")) {
    httpLifetime = httpDate(headers.get("expires"), received) - (Number.isFinite(date) ? date : received) - currentAge;
  }
  const page: PageData = await response.json();
  if (typeof page.lang !== "string" || !buildId || page.buildId !== buildId || (page.mount ?? "") !== mount) throw new Error("Document navigation required");
  const lifetime = page.sessionIndependent === true ? Math.min((page.cacheSeconds ?? 0) * 1000, httpLifetime) : 0;
  const expiresAt = response.ok && lifetime > 0 ? received + lifetime : 0;
  return { page, href: finalUrl.href, expiresAt, noStore };
}

function localLink(event: Event, mount: string) {
  const link = (event.target as Element | null)?.closest?.<HTMLAnchorElement>("a[data-rustjx-link][href]");
  if (!link || link.hasAttribute("download") || link.relList.contains("external")) return;
  const target = link.target || document.querySelector("base[target]")?.getAttribute("target");
  if (target && target.toLowerCase() !== "_self") return;
  const url = new URL(link.href);
  if (["http:", "https:"].includes(url.protocol) && url.origin === window.location.origin
      && (!mount || url.pathname === mount || url.pathname.startsWith(mount + "/"))) return { link, url };
}

export function startNavigation(initial: Omit<PageData, "head">, render: (page: PageData, path: string) => void) {
  const mount = initial.mount ?? "";
  let independent = initial.sessionIndependent === true;
  let frozenScroll: { href: string; offset: [number, number] } | undefined;
  let reveal: (() => void) | undefined;
  let connected = false;
  let displayed = window.location.pathname + window.location.search;
  let selectedPath = displayed;
  const scroll = scrollHistory(() => {
    const saveOutgoing = !reveal && selectedPath === displayed;
    selectedPath = window.location.pathname + window.location.search;
    return saveOutgoing;
  });
  // The final document headers can be set by middleware. Only fetch responses
  // expose Cache-Control to the router, so SSR props are used for hydration only.
  function read(url: URL, signal: AbortSignal) {
    const key = url.pathname + url.search;
    const marks = new Set<string>();
    let invalid = false;
    let tokens: string[] = [];
    const loading = loadPage(url, signal, initial.buildId, mount).then(result => {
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
  const active = new Map<string, { read: Read; controller: AbortController; wait: (signal: AbortSignal) => Promise<LoadedPage> }>();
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
    waiting.clear();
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
  let lease: AbortController | undefined;
  const waiting = new Map<string, URL>();
  function sameDomain(result: LoadedPage) {
    const pageEpoch = result.page.revalidation?.cursor.split("-")[0];
    return connected && !!pageEpoch && pageEpoch === cursor?.split("-")[0];
  }
  function disconnect() {
    waiting.clear();
    source?.close();
    source = undefined;
    lease?.abort();
    lease = undefined;
    connected = false;
  }
  function subscribe() {
    if (!cursor || lease || !window.EventSource) return;
    const attempt = new AbortController();
    lease = attempt;
    void withStreamSlot(attempt.signal, () => {
      const stream = new window.EventSource(mount + "/_rustjx/revalidation?since=" + encodeURIComponent(cursor!));
      source = stream;
      stream.onmessage = event => {
        if (source !== stream) return;
        const previous = cursor?.split("-")[0];
        cursor = event.lastEventId;
        if (event.data === "reset" || previous !== cursor.split("-")[0]) invalidate();
        else if (event.data !== "ready") invalidate(event.data);
        connected = true;
        const destinations = [...waiting.values()];
        waiting.clear();
        for (const url of destinations) startPrefetch(url);
      };
      stream.onerror = () => {
        if (source !== stream) return;
        connected = false;
        invalidate();
        if (stream.readyState === 2) disconnect();
      };
    }).catch(() => { if (lease === attempt) disconnect(); }).finally(() => {
      if (lease === attempt) {
        lease = undefined;
        waiting.clear();
      }
    });
  }
  if (initial.cacheSeconds || document.querySelector("a[data-rustjx-prefetch]")) subscribe();
  window.addEventListener("pagehide", event => {
    if (!reveal && displayed === window.location.pathname + window.location.search) scroll.saveSelected();
    if (event?.persisted && !independent && !reveal) {
      // The snapshot may be painted before pageshow. Keep session data hidden
      // until a response from the current session replaces the frozen document.
      if (displayed === window.location.pathname + window.location.search && window.history.scrollRestoration !== "manual") {
        frozenScroll = { href: window.location.href, offset: [window.scrollX, window.scrollY] };
      }
      const style = document.documentElement.style;
      const display = style.getPropertyValue("display");
      const priority = style.getPropertyPriority("display");
      style.setProperty("display", "none", "important");
      reveal = () => style.setProperty("display", display, priority);
    }
    pending?.controller.abort();
    clearPrefetches();
    disconnect();
  });
  window.addEventListener("pageshow", event => {
    if (!event.persisted) return;
    scroll.select();
    selectedPath = window.location.pathname + window.location.search;
    subscribe();
    if (!independent) invalidate();
    if (!independent || selectedPath !== displayed) {
      void visit(new URL(window.location.href), true, true);
    }
  });

  function prefetch(event: Event) {
    const destination = localLink(event, mount);
    if (!destination?.link.hasAttribute("data-rustjx-prefetch")) return;
    const { url } = destination;
    if (!connected) {
      subscribe();
      if (lease && waiting.size < 4) waiting.set(url.pathname + url.search, url);
      return;
    }
    startPrefetch(url);
  }

  function startPrefetch(url: URL) {
    const key = url.pathname + url.search;
    if (key === displayed || key === pending?.key || active.has(key) || prepared.has(key) || cachedPage(key)) return;
    if (active.size >= 4) return;
    const controller = new AbortController();
    const speculative = read(url, controller.signal);
    active.set(key, { read: speculative, controller, wait: shareRead(speculative.loading) });
    void speculative.loading.then(result => {
      const remaining = result.expiresAt - Date.now();
      if (!sameDomain(result) || controller.signal.aborted || speculative.stale() || result.noStore || remaining <= 0) return;
      if (prepared.size >= 16) discard(prepared.keys().next().value!);
      const timer = window.setTimeout(() => discard(key), Math.min(remaining, 60_000));
      prepared.set(key, { result, timer });
    }, () => {}).finally(() => active.delete(key));
  }
  document.addEventListener("mouseover", prefetch);
  document.addEventListener("focusin", prefetch);

  async function visit(url: URL, traversal: boolean, restoreScroll = false) {
    pending?.controller.abort();
    const request = new AbortController();
    const key = url.pathname + url.search;
    const visitRequest: Visit = { controller: request, key };
    pending = visitRequest;
    waiting.clear();
    let replaceOnFailure = traversal;
    const restoration = restoreScroll ? scroll.prepareTraversal(request.signal) : undefined;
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
        let result: LoadedPage;
        try {
          result = await (speculative ? speculative.wait(request.signal) : current.loading);
        } catch (error) {
          if (request.signal.aborted) return;
          if (!speculative) throw error;
          speculative = undefined;
          continue;
        }
        if (request.signal.aborted) return;
        const reusable = sameDomain(result) && !result.noStore && result.expiresAt > Date.now();
        if (!current.stale() && (!speculative || reusable)) loaded = result;
        speculative = undefined;
      }
      if (!loaded) throw new Error("Document navigation required");
      const { page } = loaded;
      const target = new URL(loaded.href);
      // Native fragment changes can select a new entry while a private restore is pending.
      const restoring = !!reveal && traversal && key === window.location.pathname + window.location.search;
      target.hash = restoring ? window.location.hash : url.hash;
      const changedFragment = restoring && target.hash !== url.hash;
      clearPrefetches();
      if (traversal) {
        if (target.href !== window.location.href) window.history.replaceState(window.history.state, "", target.href);
      } else {
        if (!reveal && displayed === window.location.pathname + window.location.search) scroll.saveSelected();
        scroll.push(target.href);
        replaceOnFailure = true;
      }
      displayed = target.pathname + target.search;
      selectedPath = displayed;
      // A page snapshot cannot acknowledge events missed by the stream.
      cursor ??= page.revalidation?.cursor;
      if (page.cacheSeconds) subscribe();
      if (sameDomain(loaded)) rememberPage(displayed, loaded);
      else forgetPage(displayed);
      const offset = restoring && frozenScroll?.href === target.href ? frozenScroll.offset : restoration?.offset();
      frozenScroll = undefined;
      document.documentElement.lang = page.lang;
      render(page, target.pathname);
      independent = page.sessionIndependent === true;
      reveal?.();
      reveal = undefined;

      const template = document.createElement("template");
      template.innerHTML = page.head;
      document.head.querySelectorAll("[data-rustjx-head]").forEach(node => node.remove());
      document.head.append(template.content);
      document.getElementById("props")!.textContent =
        JSON.stringify({ lang: page.lang, view: page.view, props: page.props }).replace(/</g, "\\u003c");

      restoration?.release();
      if (offset && window.history.scrollRestoration !== "manual") window.scrollTo(...offset);
      if (!traversal) {
        const heading = document.querySelector<HTMLElement>("main h1");
        if (heading) {
          heading.tabIndex = -1;
          heading.focus({ preventScroll: true });
        }
      }
      if (!traversal || changedFragment) {
        let fragment = target.hash.slice(1);
        try { fragment = decodeURIComponent(fragment); } catch { /* A literal fragment can contain %. */ }
        const anchor = fragment && (document.getElementById(fragment)
          ?? Array.from(document.getElementsByName(fragment)).find(node => node.localName === "a"));
        if (anchor) anchor.scrollIntoView();
        else window.scrollTo(0, 0);
      }
    } catch {
      if (!request.signal.aborted) {
        const selected = window.location;
        if (url.pathname === selected.pathname && url.search === selected.search
            && (replaceOnFailure || displayed !== key)) {
          // Finish the already-selected traversal entry with the requested fragment.
          if (!reveal && url.href !== selected.href) window.history.replaceState(window.history.state, "", url.href);
          selected.reload();
        }
        else if (replaceOnFailure) window.location.replace(url.href);
        else window.location.assign(url.href);
      }
    } finally {
      restoration?.release();
      if (pending?.controller === request) pending = undefined;
    }
  }

  document.addEventListener("click", event => {
    if (event.defaultPrevented || event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) return;
    const destination = localLink(event, mount);
    if (!destination) return;
    const { url } = destination;
    if (url.pathname + url.search === displayed && displayed === window.location.pathname + window.location.search) {
      if (reveal) {
        if (url.href === window.location.href && !url.hash) event.preventDefault();
        if (pending?.key !== displayed) void visit(new URL(window.location.href), true, true);
        return;
      }
      pending?.controller.abort();
      if (!url.hash && url.href === window.location.href) {
        event.preventDefault();
        if (!independent || !connected || !cachedPage(displayed)) void visit(url, true);
      }
      return;
    }
    event.preventDefault();
    void visit(url, false);
  });

  window.addEventListener("popstate", () => {
    // A traversal can select a different legacy entry even at the same URL.
    frozenScroll = undefined;
    if (!reveal && displayed === selectedPath) scroll.saveOutgoing();
    scroll.select();
    selectedPath = window.location.pathname + window.location.search;
    if (reveal && pending?.key === selectedPath) return;
    pending?.controller.abort();
    if (reveal || selectedPath !== displayed) {
      void visit(new URL(window.location.href), true, true);
    }
  });
}
