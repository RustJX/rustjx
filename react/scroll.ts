// Leave native fragment and document navigation alone. For a cross-page SPA
// traversal the browser may restore against the outgoing DOM before data arrives.
export function scrollHistory() {
  const { history } = window;
  const positions = new Map<string, [number, number]>();
  const prefix = Math.random().toString(36).slice(2);
  let sequence = 0;
  function entry(): string | undefined {
    const navigation = (window as Window & {
      navigation?: { currentEntry?: { key: string } };
    }).navigation;
    if (navigation?.currentEntry?.key) return navigation.currentEntry.key;
    const id = history.state?.rustjxEntry;
    return typeof id === "string" && id.startsWith(prefix + "-") ? id : undefined;
  }
  let current = entry();
  function save() {
    if (current === undefined) return;
    positions.delete(current);
    positions.set(current, [window.scrollX, window.scrollY]);
    if (positions.size > 256) positions.delete(positions.keys().next().value!);
  }
  return {
    save,
    push(href: string) {
      history.pushState({ rustjxEntry: prefix + "-" + ++sequence }, "", href);
      current = entry();
    },
    select() { current = entry(); },
    restore() {
      const offset = current === undefined ? undefined : positions.get(current);
      if (offset) window.scrollTo(...offset);
    },
  };
}
