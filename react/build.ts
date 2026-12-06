// Run from the application's directory. Both targets compile the same route tree.
import { discoverViews } from "./routes";
import { createRequire } from "node:module";
import { mkdir, readdir, readFile, rename, rm, writeFile } from "node:fs/promises";
import { createHash, randomUUID } from "node:crypto";
import { hostname } from "node:os";
import { dirname, join, resolve, sep } from "node:path";

const requireApp = createRequire(resolve("package.json"));
const { build } = requireApp("esbuild");
const reactDom = dirname(requireApp.resolve("react-dom/package.json"));
const reactVersion = requireApp("react/package.json").version;
const domVersion = requireApp("react-dom/package.json").version;
if (!reactVersion.startsWith("19.") || domVersion !== reactVersion) {
  throw new Error(`RustJX requires matching React 19 and React DOM 19 versions (found ${reactVersion} and ${domVersion}).`);
}
const files = new Bun.Glob("**/*.tsx").scanSync({ cwd: "app" });
const components = new Map<string, string>();
function component(file: string) {
  if (!components.has(file)) components.set(file, "Component" + components.size);
  return components.get(file)!;
}
const pages: string[] = [];
const views: string[] = [];
for (const { route, file, layouts } of discoverViews(files, sep)) {
  if (route !== "#not-found") pages.push(route);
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
const publicAssets = join("dist", "public", "assets");
await mkdir(publicAssets, { recursive: true });
// Stage on the destination filesystem, outside the published asset directory.
const staging = join("dist", ".rustjx-stage");
await mkdir(staging, { recursive: true });
const host = createHash("sha256").update(hostname()).digest("hex");
for (const name of await readdir(staging)) {
  const match = /^([a-f0-9]{64})-([1-9][0-9]*)-([a-f0-9-]{36})$/.exec(name);
  if (!match || match[1] !== host) continue;
  try {
    process.kill(Number(match[2]), 0);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code === "ESRCH") {
      await rm(join(staging, name), { force: true });
    }
  }
}
for (const [body, extension] of [[client, "js"], [styles, "css"]]) {
  const digest = createHash("sha256").update(body).digest("hex");
  await publish(join(publicAssets, `rustjx-v1-${digest}.${extension}`), body);
}
// Cargo reads one immutable snapshot even if two builds publish concurrently.
const snapshot = `(${rustString(server)},${rustString(client)},${rustString(styles)},&[${pages.map(rustString).join(",")}])\n`;
await publish(join("dist", "assets.rs"), snapshot);

async function publish(destination: string, text: string) {
  const temporary = join(staging, host + "-" + process.pid + "-" + randomUUID());
  try {
    await writeFile(temporary, text, { flag: "wx" });
    await rename(temporary, destination);
  } finally {
    await rm(temporary, { force: true });
  }
}
