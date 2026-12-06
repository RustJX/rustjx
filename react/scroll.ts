// Leave native fragment and document navigation alone. For a cross-page SPA
// traversal the browser may restore against the outgoing DOM before data arrives.
export function scrollHistory(onEntryChange: () => boolean) {
  const { history } = window;
  const positions = new Map<string, [number, number]>();
  const prefix = Math.random().toString(36).slice(2);
  let sequence = 0;
  let untaggedWidth = 0;
  let untaggedHeight = 0;
  const navigation = (window as Window & {
    navigation?: {
      currentEntry?: { key: string };
      addEventListener?: (name: "currententrychange", fn: (event: { navigationType: string | null }) => void) => void;
    };
  }).navigation;
  function entry(): string | undefined {
    if (navigation?.currentEntry?.key) return navigation.currentEntry.key;
    const id = history.state?.rustjxEntry;
    return typeof id === "string" && id.startsWith(prefix + "-") ? id : undefined;
  }
  let current = entry();
  function save() {
    if (current === undefined) {
      const root = document.scrollingElement;
      if (root) {
        untaggedWidth = Math.max(untaggedWidth, Math.ceil(Math.abs(window.scrollX) + root.clientWidth));
        untaggedHeight = Math.max(untaggedHeight, Math.ceil(Math.abs(window.scrollY) + root.clientHeight));
      }
      return;
    }
    positions.delete(current);
    positions.set(current, [window.scrollX, window.scrollY]);
    if (positions.size > 256) positions.delete(positions.keys().next().value!);
  }
  // History API pushes and replacements fire this event without popstate.
  // Traversals save the outgoing key in popstate before selecting the destination.
  navigation?.addEventListener?.("currententrychange", event => {
    if (event.navigationType !== "push" && event.navigationType !== "replace") return;
    if (onEntryChange()) save();
    current = entry();
  });
  return {
    saveSelected() { current = entry(); save(); },
    saveOutgoing: save,
    push(href: string) {
      history.pushState({ rustjxEntry: prefix + "-" + ++sequence }, "", href);
      current = entry();
    },
    select() { current = entry(); },
    prepareTraversal(signal: AbortSignal) {
      // The legacy History API cannot identify two application entries with the
      // same URL and state. Let the browser select its own per-entry offset.
      const root = document.scrollingElement;
      let spacer: HTMLElement | undefined;
      if (current === undefined && root && history.scrollRestoration !== "manual"
          && (untaggedWidth > root.scrollWidth || untaggedHeight > root.scrollHeight)) {
        spacer = document.createElement("div");
        spacer.style.cssText = "position:absolute;inset-inline-start:0;inset-block-start:0;visibility:hidden;pointer-events:none;";
        spacer.style.width = untaggedWidth + "px";
        spacer.style.height = untaggedHeight + "px";
        document.documentElement.append(spacer);
      }
      function release() {
        spacer?.remove();
        signal.removeEventListener("abort", release);
      }
      if (spacer) signal.addEventListener("abort", release, { once: true });
      return {
        offset(): [number, number] | undefined {
          if (history.scrollRestoration === "manual") return;
          if (current !== undefined) return positions.get(current);
          return [window.scrollX, window.scrollY];
        },
        release,
      };
    },
  };
}
