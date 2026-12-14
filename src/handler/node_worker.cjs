// Private length-prefixed protocol. Application logging must never enter it.
const { createConnection } = require("node:net");
const { once } = require("node:events");
const { join } = require("node:path");
const { createRequire } = require("node:module");
const { isUint8Array } = require("node:util").types;
const byteLength = Object.getOwnPropertyDescriptor(
  Object.getPrototypeOf(Uint8Array.prototype), "byteLength"
).get;
const limit = 1024 * 1024;
let endpoint;
let stage;

async function execute({source, input, env}) {
  if (source !== undefined) {
    stage = "initialization";
    const file = join(process.cwd(), "__rustjx_entry.cjs");
    const entry = { exports: {} };
    const load = new Function("module", "exports", "require", "__filename", "__dirname", source);
    Reflect.apply(load, entry.exports, [entry, entry.exports, createRequire(file), file, process.cwd()]);
    endpoint = entry.exports;
  }
  stage = "request";
  let request;
  try {
    request = new Request(input.url, {
      method: input.method ?? "GET",
      headers: input.headers,
      body: input.body == null ? null : Uint8Array.from(input.body)
    });
  } catch (error) {
    // Invalid Fetch input (including TRACE) is local to this exchange.
    if (!(error instanceof TypeError)) throw error;
    return {status:400, headers:[], body:[]};
  }
  stage = "handler";
  const response = await dispatchRequest(endpoint, request, env);
  stage = "response";
  if (!(response instanceof Response)) throw Error("Expected Response");
  const headers = [];
  for (const [k,v] of response.headers) {
    if (k !== "set-cookie") headers.push([k,v]);
  }
  for (const cookie of response.headers.getSetCookie()) headers.push(["set-cookie",cookie]);
  const chunks = [];
  let length = 0;
  if (response.body) {
    for await (const chunk of response.body) {
      if (!isUint8Array(chunk)) throw new TypeError("Expected response bytes");
      // Check the view's real size before allocating, even if byteLength is shadowed.
      const size = byteLength.call(chunk);
      if (size > limit - length) throw Error("Body limit");
      if (!size) continue;
      const copy = Buffer.alloc(size);
      copy.set(chunk);
      chunks.push(copy);
      length += size;
    }
  }
  return {status:response.status, headers, body:[...Buffer.concat(chunks)]};
}

async function serve() {
  const bootstrap = [];
  for await (const chunk of process.stdin) bootstrap.push(chunk);
  const [path, token] = JSON.parse(Buffer.concat(bootstrap).toString("utf8"));
  const channel = createConnection({path});
  await once(channel, "connect");
  channel.write(Buffer.from(token));
  const size = Buffer.alloc(4);
  let frame = size, used = 0;
  for await (const chunk of channel) {
    let offset = 0;
    while (offset < chunk.length) {
      const n = chunk.copy(frame, used, offset);
      used += n;
      offset += n;
      if (used !== frame.length) continue;
      used = 0;
      if (frame === size) {
        const len = size.readUInt32BE();
        if (!len || len > 32 * limit) throw Error("Frame limit");
        frame = Buffer.allocUnsafe(len);
        continue;
      }
      const message = JSON.parse(frame.toString("utf8"));
      // Never include exception text, configuration or request data.
      const result = await execute(message).catch(() => ({workerError:stage}));
      const bytes = Buffer.from(JSON.stringify(result));
      size.writeUInt32BE(bytes.length);
      if (!channel.write(Buffer.concat([size,bytes]))) await once(channel,"drain");
      if (result.workerError) return;
      frame = size;
    }
  }
}
serve().catch(() => process.exit(1));
