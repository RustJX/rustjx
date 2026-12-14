// Private length-prefixed protocol. Application logging must never enter it.
const { Console } = require("node:console");
const { once } = require("node:events");
const { join } = require("node:path");
const { createRequire } = require("node:module");
const send = process.stdout.write.bind(process.stdout);
process.stdout.write = process.stderr.write.bind(process.stderr);
globalThis.console = new Console(process.stderr);
const limit = 1024 * 1024;
let endpoint;
let stage;

async function execute({source, input, env}) {
  if (source !== undefined) {
    stage = "initialization";
    const file = join(process.cwd(), "__rustjx_entry.cjs");
    const entry = { exports: {} };
    const load = new Function("module", "exports", "require", "__filename", "__dirname", source);
    load(entry, entry.exports, createRequire(file), file, process.cwd());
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
      length += chunk.byteLength;
      if (length > limit) throw Error("Body limit");
      chunks.push(Buffer.from(chunk));
    }
  }
  return {status:response.status, headers, body:[...Buffer.concat(chunks)]};
}

async function serve() {
  const size = Buffer.alloc(4);
  let frame = size, used = 0;
  for await (const chunk of process.stdin) {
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
      if (!send(Buffer.concat([size,bytes]))) await once(process.stdout,"drain");
      if (result.workerError) return;
      frame = size;
    }
  }
}
serve().catch(() => process.exit(1));
