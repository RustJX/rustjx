// A persistent EventSource uses a full connection on HTTP/1. Reserve at most
// two per origin. Web Locks are shared between tabs and released on tab exit.
export async function withStreamSlot(signal: AbortSignal, open: () => void) {
  const hold = async () => {
    if (signal.aborted) return;
    const closed = new Promise<void>(resolve => signal.addEventListener("abort", () => resolve(), { once: true }));
    open();
    await closed;
  };
  const navigation = window.performance?.getEntriesByType?.("navigation")[0] as PerformanceNavigationTiming | undefined;
  if (["h2", "h3"].includes(navigation?.nextHopProtocol ?? "")) return hold();
  const locks = window.navigator?.locks;
  if (!locks) return;
  for (let slot = 0; slot < 2 && !signal.aborted; slot++) {
    const acquired = await locks.request("rustjx-revalidation-" + slot, { ifAvailable: true }, async lock => {
      if (!lock) return false;
      await hold();
      return true;
    });
    if (acquired) return;
  }
}
