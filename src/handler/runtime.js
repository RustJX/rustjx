(() => {
  const context = globalThis.__context;
  delete globalThis.__context;
  class AsyncLocalStorage {
    getStore() { return context()?.get(this); }
    run(value, fn, ...args) {
      const previous = context();
      context(new Map(previous).set(this, value));
      try { return fn(...args); } finally { context(previous); }
    }
  }

  let sequence = 0, done;
  const jobs = [], cancelled = [], pending = new Map(), timers = new Set();
  function dispatch(op, data) {
    return new Promise((resolve, reject) => {
      const id = ++sequence;
      pending.set(id, {resolve, reject});
      jobs.push({id, op, data});
    });
  }
  function cancel(id) {
    if (pending.delete(id)) cancelled.push(id);
  }
  function clearTimeout(id) {
    if (timers.delete(id)) cancel(id);
  }
  function setTimeout(fn, delay, ...args) {
    const sleep = dispatch("sleep", Math.max(0, Math.trunc(Number(delay) || 0)));
    const id = sequence;
    timers.add(id);
    sleep.then(() => {
      if (timers.delete(id)) fn(...args);
    }).catch(() => { done ??= {failed:true}; });
    return id;
  }
  async function fetch(input, init) {
    const req = new Request(input, init);
    req.signal?.throwIfAborted();
    const body = [...await req.bytes()];
    req.signal?.throwIfAborted();
    const task = dispatch("fetch", {
      url:req.url, method:req.method, headers:[...req.headers], body
    });
    const id = sequence;
    let result, abort;
    try {
      result = req.signal ? await Promise.race([task, new Promise((_, reject) => {
        abort = () => { cancel(id); reject(req.signal.reason); };
        req.signal.addEventListener("abort", abort);
      })]) : await task;
    } finally { req.signal?.removeEventListener("abort", abort); }
    const empty = req.method === "HEAD" || [204,205,304].includes(result.status);
    return new Response(empty ? null : Uint8Array.from(result.body), result);
  }

  Object.assign(globalThis, {
    AsyncLocalStorage, setTimeout, clearTimeout, fetch,
    queueMicrotask:fn => Promise.resolve().then(fn),
    RustJX:{}, __dispatch:dispatch,
    __drain() { return JSON.stringify({jobs:jobs.splice(0), cancelled:cancelled.splice(0), done}); },
    __settle({id, ok, value}) {
      const task = pending.get(id);
      pending.delete(id);
      if (ok) task.resolve(value);
      else task.reject(new Error("Host operation failed"));
    },
    async __start({input, env}) {
      try {
        if (input.body != null) input.body = Uint8Array.from(input.body);
        const req = new Request(input.url, input);
        const fn = RustJXHandler[req.method] ?? RustJXHandler.default;
        const res = typeof fn === "function" ? await fn(req, Object.freeze(env)) :
          new Response(null, {status:405});
        if (!(res instanceof Response)) throw new TypeError("Expected Response");
        done = {value:{status:res.status, headers:[...res.headers], body:[...await res.bytes()]}};
      } catch {
        done = {failed:true};
      }
    }
  });
})();
