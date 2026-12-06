// Run from the application's directory. Both targets compile the same route tree.
import { readConfig } from "./config";
import { discoverViews } from "./routes";
import { createRequire } from "node:module";
import { readFile } from "node:fs/promises";
import { publishBuild } from "./publish";
import { dirname, join, posix, resolve, sep } from "node:path";

const config = await readConfig(".");
const requireApp = createRequire(resolve("package.json"));
const { build } = requireApp("esbuild");
const reactDom = dirname(requireApp.resolve("react-dom/package.json"));
const reactVersion = requireApp("react/package.json").version;
const domVersion = requireApp("react-dom/package.json").version;
if (!reactVersion.startsWith("19.") || domVersion !== reactVersion) {
  throw new Error(`RustJX requires matching React 19 and React DOM 19 versions (found ${reactVersion} and ${domVersion}).`);
}
const files = new Bun.Glob("**/*.tsx").scanSync({ cwd: "app" });
const loaders = new Set(Array.from(new Bun.Glob("**/page.rs").scanSync({ cwd: "app" }), file => file.split(sep).join("/")));
const registrations: string[] = [];
const components = new Map<string, string>();
function component(file: string) {
  if (!components.has(file)) components.set(file, "Component" + components.size);
  return components.get(file)!;
}
const pages: string[] = [];
const views: string[] = [];
for (const { route, file, layouts } of discoverViews(files, sep)) {
  if (file && route !== "#not-found") {
    pages.push(route);
    const loader = posix.join(posix.dirname(file), "page.rs");
    const path = rustString(route);
    registrations.push(loaders.has(loader)
      ? `let app = { #[path = ${rustString("../app/" + loader)}] mod loader; app.page(${path}, loader::load) };`
      : `let app = app.file_page(${path});`);
  }
  let tree = file ? `createElement(${component(file)}, { ...props, key: pageKey })` : 'createElement("h1", null, "404")';
  for (const layout of layouts) tree = `createElement(${component(layout)}, null, ${tree})`;
  views.push(`case ${JSON.stringify(route)}: return ${tree};`);
}
const imports = [...components].map(([file, name]) =>
  `import ${name} from ${JSON.stringify("./app/" + file)};`).join("\n");
const shared = `import { createElement, Fragment } from "react";
${imports}
function view({view, props}, pageKey) {
  switch (view) { ${views.join("\n")} default: throw new Error("Unknown page " + view); }
}`;
const entries = {
  server: 'import {renderToString} from "react-dom/server"; globalThis.rustjxRender = input => renderToString(view(input));',
  client: `import {hydrateRoot} from "react-dom/client";
    import {flushSync} from "react-dom";
    import {startNavigation} from ${JSON.stringify(join(import.meta.dir, "navigation.ts"))};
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
    });`,
};
async function bundle(name: keyof typeof entries): Promise<string> {
  const result = await build({
    stdin: { contents: shared + "\n" + entries[name], resolveDir: resolve("."), sourcefile: name + ".js" },
    write: false, bundle: true, minify: true, format: "iife",
    platform: "browser", target: "es2020", jsx: "automatic",
    define: { "process.env.NODE_ENV": JSON.stringify("production") },
    alias: { "react-dom/server": join(reactDom, "cjs/react-dom-server-legacy.browser.production.js") },
  });
  return result.outputFiles[0].text;
}

function rustString(text: string) {
  return '"' + text.replace(/["\\\r\n\0]/g, c => {
    if (c === "\r") return "\\r";
    if (c === "\n") return "\\n";
    if (c === "\0") return "\\0";
    return "\\" + c;
  }) + '"';
}

const [server, client] = await Promise.all([bundle("server"), bundle("client")]);
// Publish these immutable files to a shared asset origin before a rolling deployment.
const styles = await readFile("app/style.css", "utf8");
// Cargo reads one immutable snapshot even if two builds publish concurrently.
const assets = `(${rustString(server)},${rustString(client)},${rustString(styles)},&[${pages.map(rustString).join(",")}])`;
const locales = config.supportedLocales.map(rustString).join(",");
const snapshot = `__rustjx_snapshot!(${assets}, |app| {\nlet app = app.with_build_address(${rustString(config.address)});\n${registrations.join("\n")}\napp\n}, ${rustString(config.defaultLocale)}, &[${locales}])\n`;
await publishBuild(client, styles, snapshot);
