// Leave native fragment and document navigation alone. For a cross-page SPA
// traversal the browser may restore against the outgoing DOM before data arrives.
export function scrollHistory() {
  const { history } = window;
  const positions = new Map<string, [number, number]>();
  const prefix = Math.random().toString(36).slice(2);
  let sequence = 0;
  function entry() {
    const state = history.state;
    if (typeof state?.rustjxEntry === "string") return state.rustjxEntry as string;
    const id = prefix + "-" + ++sequence;
    history.replaceState({ ...state, rustjxEntry: id }, "");
    return id;
  }
  let current = entry();
  function save() {
    positions.delete(current);
    positions.set(current, [window.scrollX, window.scrollY]);
    if (positions.size > 256) positions.delete(positions.keys().next().value!);
  }
  return {
    save,
    select() { current = entry(); },
    restore() {
      const offset = positions.get(current);
      if (offset) window.scrollTo(...offset);
    },
  };
}
