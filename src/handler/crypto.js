(() => {
  const convert = globalThis.__rjxConvert;
  const KeyBytes = Uint8Array;
  function apply(op, args, key) {
    // The host receives the opaque key separately from the serializable data.
    const out = convert("crypto", JSON.stringify(args), op, key);
    if (out === undefined) throw new TypeError("Crypto operation failed");
    const result = JSON.parse(out);
    return typeof result === "boolean" ? result : Uint8Array.from(result).buffer;
  }
  // Use the view's internal slots even if callers shadow its public properties.
  function accessors(proto) {
    const get = name => Object.getOwnPropertyDescriptor(proto, name).get;
    const buffer = get("buffer"), offset = get("byteOffset"), length = get("byteLength");
    return view => new Uint8Array(buffer.call(view), offset.call(view), length.call(view));
  }
  const typedArray = Object.getPrototypeOf(Uint8Array.prototype);
  const typedKind = Object.getOwnPropertyDescriptor(typedArray, Symbol.toStringTag).get;
  const typedBytes = accessors(typedArray);
  const dataBytes = accessors(DataView.prototype);
  const bufferLength = Object.getOwnPropertyDescriptor(ArrayBuffer.prototype, "byteLength").get;
  function byteView(x) {
    if (ArrayBuffer.isView(x)) return typedKind.call(x) === undefined ? dataBytes(x) : typedBytes(x);
    // Validate the internal slot before Uint8Array can treat x as array-like.
    bufferLength.call(x);
    return new Uint8Array(x);
  }
  const bytes = x => [...byteView(x)];
  const name = alg => String(alg?.name ?? alg).toUpperCase();
  class CryptoKey {
    constructor() { throw new TypeError("Illegal constructor"); }
    get [Symbol.toStringTag]() { return "CryptoKey"; }
  }
  function operation(op, alg, key, data, signature) {
    if (!(key instanceof CryptoKey) || !key.usages.includes(op) || name(alg) !== key.algorithm.name)
      throw new TypeError("Invalid key or usage");
    if (key.algorithm.name === "HMAC") {
      return apply(op, {hash:key.algorithm.hash.name, data:bytes(data),
        signature:op === "verify" ? bytes(signature) : undefined}, key);
    }
    const {tagLength = 128} = alg;
    if (tagLength !== 128) throw new TypeError("Expected 128-bit tag");
    return apply(op, {data:bytes(data), iv:bytes(alg.iv),
      aad:alg.additionalData === undefined ? [] : bytes(alg.additionalData)}, key);
  }
  const subtle = {
    async digest(alg, data) { return apply("digest", {hash:name(alg),data:bytes(data)}); },
    async importKey(format, data, alg, extractable, usages) {
      // Snapshot just the input range before an algorithm getter can mutate it.
      const raw = new KeyBytes(byteView(data));
      const algorithm = {name:name(alg), length:raw.length * 8};
      let allowed;
      if (algorithm.name === "HMAC") {
        const hash = name(alg.hash);
        if (!["SHA-256","SHA-384","SHA-512"].includes(hash) || !raw.length ||
            (alg.length !== undefined && alg.length !== algorithm.length))
          throw new TypeError("Unsupported HMAC key");
        algorithm.hash = Object.freeze({name:hash});
        allowed = ["sign","verify"];
      } else if (algorithm.name === "AES-GCM" && [16,32].includes(raw.length)) {
        allowed = ["encrypt","decrypt"];
      } else throw new TypeError("Unsupported algorithm");
      const use = Array.from(usages);
      if (format !== "raw" || extractable || !use.length || use.some(u => !allowed.includes(u)))
        throw new TypeError("Expected raw, non-extractable secret key");
      const key = convert("importKey", raw, algorithm.hash?.name ?? algorithm.name, use.join(","));
      if (!key) throw new TypeError("Invalid key");
      Object.setPrototypeOf(key, CryptoKey.prototype);
      return Object.freeze(Object.assign(key, {
        type:"secret", extractable:false, algorithm:Object.freeze(algorithm), usages:Object.freeze(use)
      }));
    },
    async sign(alg,key,data) { return operation("sign",alg,key,data); },
    async verify(alg,key,sig,data) { return operation("verify",alg,key,data,sig); },
    async encrypt(alg,key,data) { return operation("encrypt",alg,key,data); },
    async decrypt(alg,key,data) { return operation("decrypt",alg,key,data); }
  };
  function getRandomValues(view) {
    if (!["Int8Array","Uint8Array","Uint8ClampedArray","Int16Array","Uint16Array","Int32Array",
          "Uint32Array","BigInt64Array","BigUint64Array"].includes(typedKind.call(view)))
      throw new TypeError("Expected integer typed array");
    const target = typedBytes(view);
    if (target.length > 65536) throw new RangeError("Random byte quota exceeded");
    target.set(new Uint8Array(apply("random",{length:target.length})));
    return view;
  }
  function randomUUID() {
    const b = getRandomValues(new Uint8Array(16));
    b[6] = (b[6] & 15) | 64;
    b[8] = (b[8] & 63) | 128;
    const h = b.toHex();
    return [h.slice(0,8),h.slice(8,12),h.slice(12,16),h.slice(16,20),h.slice(20)].join("-");
  }
  Object.assign(globalThis, {CryptoKey,crypto:{subtle,getRandomValues,randomUUID}});
})();
