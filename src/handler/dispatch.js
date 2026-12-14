// Shared by the native runtime and the Node worker.
function dispatchRequest(endpoint, request, env) {
  const own = name => Object.hasOwn(endpoint, name) ? endpoint[name] : undefined;
  const method = own(request.method);
  const fn = typeof method === "function" ? method : own("default");
  if (typeof fn === "function") return Reflect.apply(fn, endpoint, [request, Object.freeze(env)]);

  // Advertise only callable exports reachable through this runtime's Request.
  const allowed = Object.getOwnPropertyNames(endpoint).filter(name => {
    if (name === "default" || !/^[!#$%&'*+.^_|\x60A-Za-z0-9~-]+$/.test(name) ||
        typeof endpoint[name] !== "function") return false;
    try {
      return new Request(request.url, {method:name}).method === name;
    } catch {
      return false;
    }
  });
  return new Response(null, {status:405, headers:{allow:allowed.join(", ")}});
}
