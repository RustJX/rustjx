import { expect, test } from "bun:test";
import { withStreamSlot } from "../react/stream-slot";

test("eight HTTP/1 tabs share a two-connection SSE budget and reuse a released slot", async () => {
  const held = new Set<string>();
  const locks = {
    async request(name: string, _: unknown, fn: (lock: object | null) => Promise<boolean>) {
      if (held.has(name)) return fn(null);
      held.add(name);
      try { return await fn({ name }); } finally { held.delete(name); }
    },
  };
  Object.assign(globalThis, { window: { navigator: { locks }, performance: {
    getEntriesByType: () => [{ nextHopProtocol: "http/1.1" }],
  } } });
  const tabs = Array.from({ length: 8 }, () => new AbortController());
  const open = new Set<number>();
  const runs = tabs.map((tab, i) => withStreamSlot(tab.signal, () => open.add(i)));
  try {
    await Bun.sleep(0);
    expect(open.size).toBe(2);
    const first = [...open][0];
    tabs[first].abort();
    await runs[first];
    const spare = tabs.findIndex((_, i) => !open.has(i));
    runs[spare] = withStreamSlot(tabs[spare].signal, () => open.add(spare));
    await Bun.sleep(0);
    expect(open.has(spare)).toBe(true);
    expect(held.size).toBe(2);
  } finally {
    tabs.forEach(tab => tab.abort());
    await Promise.all(runs);
    Reflect.deleteProperty(globalThis, "window");
  }
});
