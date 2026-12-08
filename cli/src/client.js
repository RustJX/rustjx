import {hydrateRoot} from "react-dom/client";
import {flushSync} from "react-dom";
const input = JSON.parse(document.getElementById("props").textContent);
let generation = 0;
let independent = input.sessionIndependent === true;
let rendering = false;
let failed = false;
let navigated = false;
function tree(page, path) {
  return createElement(Fragment, {key: generation}, view(page, path));
}
const root = hydrateRoot(document.getElementById("root"), tree(input, window.location.pathname), {
  onUncaughtError(error) {
    if (rendering) failed = true;
    else if (navigated) window.location.reload();
    else if (typeof window.reportError === "function") window.reportError(error);
    else console.error(error);
  },
});
startNavigation(input, (page, path) => {
  if (!independent || page.sessionIndependent !== true) generation++;
  independent = page.sessionIndependent === true;
  rendering = true;
  failed = false;
  try {
    flushSync(() => root.render(tree(page, path)));
    if (failed) throw new Error("React could not render the destination");
    navigated = true;
  } finally {
    rendering = false;
  }
});
