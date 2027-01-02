// Builds the server bundle the way react/build.ts does and writes the test cases.
// The expected HTML comes from Node's V8, one fresh context per input.
import { build } from "esbuild";
import { createRequire } from "node:module";
import { dirname, join, resolve } from "node:path";
import { readFileSync, writeFileSync } from "node:fs";
import vm from "node:vm";

const requireApp = createRequire(resolve("package.json"));
const reactDom = dirname(requireApp.resolve("react-dom/package.json"));
const shared = `import { createElement } from "react";
import Page from "./page.jsx";
function view({ view, props }) {
  switch (view) { case "/": return createElement(Page, props); default: throw new Error("Unknown page " + view); }
}`;
const server = 'import {renderToString} from "react-dom/server"; globalThis.rustjxRender = input => renderToString(view(input));';
const result = await build({
  stdin: { contents: shared + "\n" + server, resolveDir: resolve("."), sourcefile: "server.js" },
  write: false, bundle: true, minify: true, format: "iife",
  platform: "browser", target: "es2020", jsx: "automatic",
  define: { "process.env.NODE_ENV": JSON.stringify("production") },
  alias: {
    react: dirname(requireApp.resolve("react/package.json")),
    "react-dom/server": join(reactDom, "cjs/react-dom-server-legacy.browser.production.js"),
  },
});
const bundle = result.outputFiles[0].text;

const inputs = [
  { view: "/", props: { title: "Small page", rows: [
    { name: "<b>bold & \"quoted\"</b>", value: "it's 1 < 2 && 3 > 2" },
    { name: "plain", value: "42" } ] } },
  { view: "/", props: { title: "Other props: </h1><script>alert(1)</script>", rows: [
    { name: "ünïcödé ☃ 😀", value: "x" } ] } },
  { view: "/", props: { title: "Table of 100 rows",
    rows: Array.from({ length: 100 }, (_, i) => ({ name: "row " + i, value: String(i * i) })) } },
];
const cases = inputs.map((input) => {
  const context = vm.createContext({});
  vm.runInContext(bundle, context);
  context.input = input;
  return { input, expected: vm.runInContext("rustjxRender(input)", context) };
});
writeFileSync("server.js", bundle);
// A JavaScript array literal, so the Rust test needs no JSON parser.
writeFileSync("cases.js", JSON.stringify(cases));
console.log(`server.js ${bundle.length} bytes, ${cases.length} cases`);
