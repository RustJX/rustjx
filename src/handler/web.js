// Deliberately buffered subset. No system handles are exposed to the bundle.
(() => {
  const clone = globalThis.structuredClone;
  globalThis.structuredClone = function structuredClone(value, options = undefined) {
    if (!arguments.length) throw new TypeError("Expected a value");
    if (options != null && typeof options !== "object" && typeof options !== "function")
      throw new TypeError("Expected clone options");
    const transfer = options?.transfer;
    if (transfer !== undefined) {
      if (transfer == null || typeof transfer === "string" || typeof transfer[Symbol.iterator] !== "function")
        throw new TypeError("Expected a transfer list");
      for (const _ of transfer) throw new TypeError("Transfers are unavailable");
    }
    return clone(value);
  };
  const convert = globalThis.__rjxConvert;
  delete globalThis.__rjxConvert;
  function native(op, value) {
    const out = convert(op, JSON.stringify(value));
    if (out === undefined) throw new TypeError("Invalid " + op);
    return JSON.parse(out);
  }
  const bytes = x => ArrayBuffer.isView(x)
    ? new Uint8Array(x.buffer, x.byteOffset, x.byteLength) : new Uint8Array(x);
  class TextEncoder {
    get encoding() { return "utf-8"; }
    encode(value = "") { return Uint8Array.from(native("encode", String(value).toWellFormed())); }
  }
  class TextDecoder {
    #fatal;
    #ignoreBOM;
    get fatal() { return this.#fatal; }
    get ignoreBOM() { return this.#ignoreBOM; }
    constructor(label = "utf-8", options = {}) {
      if (!/^utf-?8$/i.test(label)) throw new RangeError("Expected UTF-8");
      this.#fatal = !!options.fatal;
      this.#ignoreBOM = !!options.ignoreBOM;
    }
    decode(value, options = {}) {
      if (options.stream) throw new TypeError("Streaming is unavailable");
      const text = native(this.#fatal ? "strictDecode" : "decode", [...bytes(value)]);
      return this.#ignoreBOM ? text : text.replace(/^\uFEFF/, "");
    }
  }
  function pairs(value) {
    return Array.from(value[Symbol.iterator] ? value : Object.entries(value), pair => {
      if (typeof pair === "string" || pair.length !== 2) throw new TypeError("Expected a pair");
      return [String(pair[0]), String(pair[1])];
    });
  }
  let refreshParams;
  class URLSearchParams {
    static {
      refreshParams = (params, search) => {
        params.#pairs = native("params", search.slice(1));
      };
    }
    #pairs;
    #change;
    constructor(init = "", change) {
      this.#pairs = typeof init === "string" ? native("params", init.replace(/^\?/,"")) : pairs(init);
      this.#change = change;
    }
    get size() { return this.#pairs.length; }
    append(k,v) { this.#pairs.push([String(k), String(v)]); this.#change?.(); }
    get(k) { return this.#pairs.find(([n]) => n === String(k))?.[1] ?? null; }
    getAll(k) { return this.#pairs.filter(([n]) => n === String(k)).map(p => p[1]); }
    has(k,v) {
      k = String(k);
      if (v !== undefined) v = String(v);
      return this.#pairs.some(([key,value]) => key === k && (v === undefined || value === v));
    }
    delete(k,v) {
      k = String(k);
      if (v !== undefined) v = String(v);
      this.#pairs = this.#pairs.filter(([key,value]) => key !== k || (v !== undefined && value !== v));
      this.#change?.();
    }
    set(k,v) {
      k = String(k);
      v = String(v);
      const i = this.#pairs.findIndex(([n]) => n === k);
      this.#pairs = this.#pairs.filter(([n]) => n !== k);
      this.#pairs.splice(i < 0 ? this.size : i,0,[k,v]);
      this.#change?.();
    }
    *entries() { for (let i = 0; i < this.size; i++) yield [...this.#pairs[i]]; }
    *keys() { for (const [k] of this) yield k; }
    *values() { for (const [,v] of this) yield v; }
    [Symbol.iterator]() { return this.entries(); }
    forEach(fn, ctx) { for (const [k,v] of this) fn.call(ctx,v,k,this); }
    toString() { return native("query",this.#pairs); }
  }
  class URL {
    constructor(input,base) { this._set([String(input),base === undefined ? null : String(base)]); }
    _set(args) {
      this._url = native("url",args);
      if (this.searchParams) refreshParams(this.searchParams, this.search);
      else Object.defineProperty(this, "searchParams", {
        value: new URLSearchParams(this.search, () => {
          this._url = native("url",[this.href,null,"search",this.searchParams.toString()]);
        })
      });
    }
    static canParse(...args) { try { new URL(...args); return true; } catch { return false; } }
    static parse(...args) { try { return new URL(...args); } catch { return null; } }
    toString() { return this.href; }
    toJSON() { return this.href; }
  }
  for (const k of ["href","pathname","search","hash","protocol","host","hostname","port","origin","username","password"]) {
    Object.defineProperty(URL.prototype,k,{
      get() { return this._url[k]; },
      set: k === "origin" ? undefined : function(value) { this._set(k === "href" ? [String(value)] : [this.href,null,k,String(value)]); }
    });
  }
  const token = /^[!#$%&'*+.^_|~\x60A-Za-z0-9-]+$/;
  function name(key) {
    const n = String(key);
    if (!token.test(n)) throw new TypeError("Invalid header name");
    return n.toLowerCase();
  }
  function headerValue(value) {
    const v = String(value);
    if (/[^\t\x20-\x7e\x80-\xff]/.test(v)) throw new TypeError("Invalid header value");
    return v.replace(/^[ \t]+|[ \t]+$/g, "");
  }
  class Headers {
    #map = new Map();
    constructor(init = []) {
      for (const [k,v] of pairs(init)) this.append(k,v);
    }
    append(k,v) {
      k = name(k); v = headerValue(v);
      if (!this.#map.has(k)) this.#map.set(k,[]);
      this.#map.get(k).push(v);
    }
    set(k,v) { this.#map.set(name(k), [headerValue(v)]); }
    get(k) {
      k = name(k);
      return this.#map.get(k)?.join(k === "cookie" ? "; " : ", ") ?? null;
    }
    getSetCookie() { return [...(this.#map.get("set-cookie") ?? [])]; }
    delete(k) { this.#map.delete(name(k)); }
    has(k) { return this.#map.has(name(k)); }
    *entries() {
      for (const key of [...this.#map.keys()].sort()) {
        if (key === "set-cookie") for (const cookie of this.getSetCookie()) yield [key,cookie];
        else yield [key,this.get(key)];
      }
    }
    *keys() { for (const [k] of this) yield k; }
    *values() { for (const [,v] of this) yield v; }
    [Symbol.iterator]() { return this.entries(); }
    forEach(fn, ctx) { for (const [k,v] of this) fn.call(ctx,v,k,this); }
  }
  // Type checks used by Fetch clients. Streaming and multipart writes fail explicitly.
  class ReadableStream {
    constructor() { throw new TypeError("Streams are unavailable"); }
  }
  class FormData extends URLSearchParams {}
  class Blob {
    constructor(parts = [], {type = ""} = {}) {
      if (parts == null || typeof parts[Symbol.iterator] !== "function" || typeof parts === "string")
        throw new TypeError("Expected iterable Blob parts");
      const chunks = Array.from(parts, p => p instanceof Blob ? p._bytes :
        ArrayBuffer.isView(p) ? new Uint8Array(p.buffer, p.byteOffset, p.byteLength) :
        p instanceof ArrayBuffer ? new Uint8Array(p) : new TextEncoder().encode(p));
      this.size = chunks.reduce((n, c) => n + c.length, 0);
      const mime = String(type);
      this.type = /[^\x20-\x7e]/.test(mime) ? "" : mime.toLowerCase();
      this._bytes = new Uint8Array(this.size);
      let offset = 0;
      for (const chunk of chunks) {
        this._bytes.set(chunk, offset);
        offset += chunk.length;
      }
    }
    async arrayBuffer() { return this._bytes.slice().buffer; }
    async text() { return new TextDecoder().decode(this._bytes); }
  }
  class File extends Blob {
    constructor(parts, name, options) {
      super(parts, options);
      this.name = String(name);
    }
  }
  class DOMException extends Error {
    constructor(message = "", name = "Error") {
      super(message);
      this.name = String(name);
    }
    get code() { return this.name === "AbortError" ? 20 : 0; }
    get [Symbol.toStringTag]() { return "DOMException"; }
  }
  class AbortSignal {
    #listeners = new Set();
    aborted = false;
    addEventListener(name, fn) { if (name === "abort") this.#listeners.add(fn); }
    removeEventListener(name, fn) { if (name === "abort") this.#listeners.delete(fn); }
    throwIfAborted() { if (this.aborted) throw this.reason; }
    _abort(reason) {
      if (this.aborted) return;
      this.aborted = true;
      this.reason = reason;
      for (const fn of [...this.#listeners]) {
        if (!this.#listeners.has(fn)) continue;
        // A listener failure must not block cancellation of other operations.
        try { fn.call(this, {type:"abort"}); } catch {}
      }
      this.#listeners.clear();
    }
  }
  class AbortController {
    signal = new AbortSignal();
    abort(reason = new DOMException("This operation was aborted", "AbortError")) { this.signal._abort(reason); }
  }
  Object.assign(globalThis, {DOMException, AbortController, AbortSignal, ReadableStream, Blob, File, FormData});
  class Body {
    constructor(body,headers,limit = Infinity) {
      this.headers = new Headers(headers);
      this.bodyUsed = false;
      this.body = null;
      if (body == null) return;
      if (body instanceof FormData) throw new TypeError("Multipart is unavailable");
      if (body instanceof Blob) {
        if (body.type && !this.headers.has("content-type")) this.headers.set("content-type", body.type);
        body = body._bytes;
      }
      if (ArrayBuffer.isView(body) || body instanceof ArrayBuffer) {
        const view = bytes(body);
        if (view.length > limit) throw new RangeError("Body limit");
        this.body = view.slice();
      } else {
        const text = String(body);
        if (limit !== Infinity) {
          let length = 0;
          for (const ch of text) {
            const n = ch.codePointAt(0);
            length += n < 128 ? 1 : n < 2048 ? 2 : n < 65536 ? 3 : 4;
            if (length > limit) throw new RangeError("Body limit");
          }
        }
        this.body = new TextEncoder().encode(text);
        if (!this.headers.has("content-type")) this.headers.set("content-type",
          body instanceof URLSearchParams ? "application/x-www-form-urlencoded;charset=UTF-8" : "text/plain;charset=UTF-8");
      }
    }
    _copy() {
      if (this.bodyUsed) throw new TypeError("Body already used");
      return this.body?.slice() ?? null;
    }
    async bytes() { const b = this._copy(); this.bodyUsed = b !== null; return b ?? new Uint8Array(); }
    async arrayBuffer() { return (await this.bytes()).buffer; }
    async text() { return new TextDecoder().decode(await this.bytes()); }
    async json() { return JSON.parse(await this.text()); }
    async blob() { return new Blob([await this.bytes()], {type:this.headers.get("content-type") ?? ""}); }
    async formData() {
      const type = this.headers.get("content-type")?.split(";",1)[0].trim().toLowerCase();
      if (type !== "application/x-www-form-urlencoded")
        throw new TypeError("Only URL encoded forms are supported");
      return new FormData(native("form", [...await this.bytes()]));
    }
  }
  class Request extends Body {
    constructor(input, init = {}, limit = Infinity) {
      const src = input instanceof Request ? input : undefined;
      const replacement = init.body;
      if (replacement == null && src?.bodyUsed) throw new TypeError("Body already used");
      super(replacement ?? src?.body,init.headers ?? src?.headers,limit);
      const url = new URL(src?.url ?? input);
      if (url.username || url.password) throw new TypeError("Credentials in URL");
      this.url = url.href;
      const method = String(init.method ?? src?.method ?? "GET");
      if (!token.test(method)) throw new TypeError("Invalid HTTP method");
      const upper = method.toUpperCase();
      if (["CONNECT","TRACE","TRACK"].includes(upper)) throw new TypeError("Forbidden HTTP method");
      this.method = ["DELETE","GET","HEAD","OPTIONS","POST","PUT"].includes(upper) ? upper : method;
      if (this.body && ["GET","HEAD"].includes(this.method)) throw new TypeError("Unexpected body");
      const {signal = src?.signal} = init;
      if (signal != null && !(signal instanceof AbortSignal)) throw new TypeError("Invalid signal");
      this.signal = signal ?? new AbortSignal();
      // Transfer only after all constructor checks and option reads succeed.
      if (replacement == null && src?.body != null) src.bodyUsed = true;
    }
    clone() {
      if (this.bodyUsed) throw new TypeError("Body already used");
      return new Request(this, {body:this.body});
    }
  }
  class Response extends Body {
    constructor(body = null, init = {}) {
      super(body, init.headers);
      this.status = init.status ?? 200;
      if (!Number.isInteger(this.status) || this.status < 200 || this.status > 599 ||
          (body != null && [204,205,304].includes(this.status))) throw new RangeError("Invalid response");
      this.statusText = init.statusText ?? "";
      this.ok = this.status < 300;
      this.url = init.url ?? "";
    }
    clone() { return new Response(this._copy(),this); }
    static json(value,init) {
      const headers = new Headers(init?.headers);
      if (!headers.has("content-type")) headers.set("content-type","application/json");
      const body = JSON.stringify(value);
      if (body === undefined) throw new TypeError("Expected a JSON value");
      return new Response(body,{...init,headers});
    }
    static redirect(url,status = 302) {
      if (![301,302,303,307,308].includes(status)) throw new RangeError("Invalid redirect");
      return new Response(null,{status,headers:{location:new URL(url).href}});
    }
  }
  function btoa(text) { return native("btoa",Array.from(String(text),c=>c.codePointAt(0))); }
  function atob(text) {
    let value = String(text).replace(/[\t\n\f\r ]/g,"");
    if (!value.includes("=")) value += "=".repeat((4-value.length%4)%4);
    return native("atob",value).map(c=>String.fromCharCode(c)).join("");
  }
  Object.assign(globalThis,{TextEncoder,TextDecoder,URL,URLSearchParams,Headers,Request,Response,btoa,atob});
})();
