// Run from the application's directory. Both targets compile the same route tree.
import { createRequire } from "node:module";
import { mkdir, writeFile } from "node:fs/promises";
import { dirname, join, resolve } from "node:path";

const requireApp = createRequire(resolve("package.json"));
const { build } = requireApp("esbuild");
const reactDom = dirname(requireApp.resolve("react-dom/package.json"));
const files = Array.from(new Bun.Glob("**/*.tsx").scanSync({ cwd: "app" })).sort();
const components = new Map<string, string>();
function component(file: string) {
  if (!components.has(file)) components.set(file, "Component" + components.size);
  return components.get(file)!;
}
function routeFor(dir: string) {
  if (dir === ".") return "/";
  return "/" + dir.split("/").map(segment => {
    if (segment.startsWith("[") && segment.endsWith("]")) {
      const parameter = segment.slice(1, -1);
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(parameter)) throw new Error("Invalid route parameter: " + segment);
      return "{" + parameter + "}";
    }
    return segment;
  }).join("/");
}
const pages: string[] = [];
const views: string[] = [];
for (const file of files.filter(f => f === "page.tsx" || f.endsWith("/page.tsx") || f === "not-found.tsx")) {
  let dir = dirname(file);
  const route = file === "not-found.tsx" ? "#not-found" : routeFor(dir);
  if (route !== "#not-found") pages.push(route);
  let tree = `createElement(${component(file)}, { ...props, key: pageKey })`;
  while (true) {
    const layout = join(dir, "layout.tsx");
    if (files.includes(layout)) tree = `createElement(${component(layout)}, null, ${tree})`;
    if (dir === ".") break;
    dir = dirname(dir);
  }
  views.push(`case ${JSON.stringify(route)}: return ${tree};`);
}
if (!files.includes("not-found.tsx")) {
  let missing = 'createElement("h1", null, "404")';
  if (files.includes("layout.tsx")) missing = `createElement(${component("layout.tsx")}, null, ${missing})`;
  views.push(`case "#not-found": return ${missing};`);
}
const imports = [...components].map(([file, name]) =>
  `import ${name} from ${JSON.stringify("./app/" + file)};`).join("\n");
const shared = `import { createElement } from "react";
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
    const root = hydrateRoot(document.getElementById("root"), view(input, window.location.pathname));
    startNavigation(input, (page, path) => {
      const tree = view(page, path);
      flushSync(() => root.render(tree));
    });`,
};
await mkdir("dist", { recursive: true });
await Promise.all(Object.entries(entries).map(([name, entry]) => build({
  stdin: { contents: shared + "\n" + entry, resolveDir: resolve("."), sourcefile: name + ".js" },
  outfile: `dist/${name}.js`, bundle: true, minify: true, format: "iife",
  platform: "browser", target: "es2020", jsx: "automatic",
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  alias: { "react-dom/server": join(reactDom, "cjs/react-dom-server-legacy.browser.production.js") },
})));
await writeFile("dist/pages.rs", "&" + JSON.stringify(pages) + "\n");
