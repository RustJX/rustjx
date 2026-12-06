import { afterEach, expect, spyOn, test } from "bun:test";
import { withStreamSlot } from "../react/stream-slot";

import { mockGlobal } from "./browser-globals";

let restoreWindow: (() => void) | undefined;
afterEach(() => {
  restoreWindow?.();
  restoreWindow = undefined;
});

for (const protocol of ["http/1.1", "h2", "h3"]) test("eight tabs share two slots after loading over " + protocol, async () => {
  const held = new Set<string>();
  const locks = {
    async request(name: string, _: unknown, fn: (lock: object | null) => Promise<boolean>) {
      if (held.has(name)) return fn(null);
      held.add(name);
      try { return await fn({ name }); } finally { held.delete(name); }
    },
  };
  restoreWindow = mockGlobal("window", { navigator: { locks }, performance: {
    getEntriesByType: () => [{ nextHopProtocol: protocol }],
  } });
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
  }
});

test("failed stream setup leaves no abort listener on a reusable signal", async () => {
  const controller = new AbortController();
  const add = spyOn(controller.signal, "addEventListener");
  restoreWindow = mockGlobal("window", { navigator: { locks: {
    request: (_: string, __: unknown, fn: Function) => fn({}),
  } } });
  try {
    for (let i = 0; i < 3; i++) {
      await expect(withStreamSlot(controller.signal, () => { throw Error("setup"); })).rejects.toThrow("setup");
    }
    expect(add).not.toHaveBeenCalled();
  } finally {
    add.mockRestore();
  }
});
