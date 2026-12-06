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
