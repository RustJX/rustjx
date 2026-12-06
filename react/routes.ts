import { posix } from "node:path";

// Routes use URL path segments, while imports retain the original filenames.
export function fileRoute(path: string) {
  if (path === ".") return "/";
  return "/" + path.split("/").map(segment => {
    if (segment.startsWith("[") && segment.endsWith("]")) {
      const name = segment.slice(1, -1);
      if (!/^[A-Za-z_][A-Za-z0-9_]*$/.test(name)) throw new Error("Invalid route parameter: " + segment);
      return "{" + name + "}";
    }
    const url = new URL("https://example.invalid/");
    url.pathname = "/" + segment.replace(/[%\\\t\r\n]/g, encodeURIComponent);
    return url.pathname.slice(1);
  }).join("/");
}

export function registerView(sources: Map<string, string>, route: string, file: string) {
  // Literal braces are percent-encoded by fileRoute. Only captures remain here.
  const shape = route.replace(/\{[A-Za-z_][A-Za-z0-9_]*\}/g, "{}");
  const previous = sources.get(shape);
  if (previous) throw new Error(`Conflicting route ${route}: app/${previous} and app/${file}`);
  sources.set(shape, file);
}

// Route and import keys use POSIX separators on every build host.
export function discoverViews(scanned: Iterable<string>, separator: string) {
  const files = new Set(Array.from(scanned, file => file.split(separator).join("/")).sort());
  const sources = new Map<string, string>();
  const views: { route: string; file?: string; layouts: string[] }[] = [];
  for (const file of files) {
    if (file !== "page.tsx" && !file.endsWith("/page.tsx") && file !== "not-found.tsx") continue;
    let dir = posix.dirname(file);
    const route = file === "not-found.tsx" ? "#not-found" : fileRoute(dir);
    registerView(sources, route, file);
    const layouts: string[] = [];
    while (true) {
      const layout = posix.join(dir, "layout.tsx");
      if (files.has(layout)) layouts.push(layout);
      if (dir === ".") break;
      dir = posix.dirname(dir);
    }
    views.push({ route, file, layouts });
  }
  if (!files.has("not-found.tsx")) {
    views.push({ route: "#not-found", layouts: files.has("layout.tsx") ? ["layout.tsx"] : [] });
  }
  return views;
}
