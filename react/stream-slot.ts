// A persistent EventSource uses a full connection on HTTP/1. Reserve at most
// two per origin. Web Locks are shared between tabs and released on tab exit.
export async function withStreamSlot(signal: AbortSignal, open: () => void) {
  const hold = async () => {
    if (signal.aborted) return;
    open();
    if (!signal.aborted) {
      await new Promise<void>(resolve => signal.addEventListener("abort", () => resolve(), { once: true }));
    }
  };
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
