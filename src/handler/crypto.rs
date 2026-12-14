use ring::{
    aead, digest, hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};

// V8 private properties are not JS properties. Each permitted algorithm /
// operation points at the same host-owned copy, collected with its CryptoKey.
fn key_slot<'s>(
    scope: &v8::PinScope<'s, '_>,
    alg: &str,
    usage: &str,
) -> Option<v8::Local<'s, v8::Private>> {
    match (alg, usage) {
        ("SHA-256" | "SHA-384" | "SHA-512", "sign" | "verify")
        | ("AES-GCM", "encrypt" | "decrypt") => {}
        _ => return None,
    }
    let name = v8::String::new(scope, &format!("rustjx.crypto.{alg}.{usage}"))?;
    Some(v8::Private::for_api(scope, Some(name)))
}

fn copy_bytes(view: v8::Local<v8::Uint8Array>) -> Option<Vec<u8>> {
    let mut raw = vec![0; view.byte_length()];
    (view.copy_contents(&mut raw) == raw.len()).then_some(raw)
}

pub(super) fn import_key<'s>(
    scope: &mut v8::PinScope<'s, '_>,
    args: &v8::FunctionCallbackArguments,
) -> Option<v8::Local<'s, v8::Object>> {
    let raw = copy_bytes(v8::Local::try_from(args.get(1)).ok()?)?;
    let alg = args.get(2).to_rust_string_lossy(scope);
    let usages = args.get(3).to_rust_string_lossy(scope);
    let len = raw.len();
    if len == 0 || (alg == "AES-GCM" && !matches!(len, 16 | 32)) {
        return None;
    }
    let store = v8::ArrayBuffer::new_backing_store_from_vec(raw).make_shared();
    let buffer = v8::ArrayBuffer::with_backing_store(scope, &store);
    let bytes = v8::Uint8Array::new(scope, buffer, 0, len)?;
    let key = v8::Object::new(scope);
    for usage in usages.split(',') {
        let slot = key_slot(scope, &alg, usage)?;
        if !key.set_private(scope, slot, bytes.into())? {
            return None;
        }
    }
    Some(key)
}

pub(super) fn apply(
    scope: &mut v8::PinScope,
    args: &v8::FunctionCallbackArguments,
    input: Value,
) -> Option<Value> {
    let bytes = |field: &str| serde_json::from_value::<Vec<u8>>(input.get(field)?.clone()).ok();
    let hash = || input.get("hash")?.as_str();
    let operation = args.get(2).to_rust_string_lossy(scope);
    let op = operation.as_str();
    let key_bytes = |alg: &str| {
        let key = v8::Local::<v8::Object>::try_from(args.get(3)).ok()?;
        let slot = key_slot(scope, alg, op)?;
        let view = key.get_private(scope, slot)?;
        copy_bytes(v8::Local::try_from(view).ok()?)
    };
    match op {
        "random" => {
            let len = input["length"].as_u64()?;
            if len > 65536 {
                return None;
            }
            let mut data = vec![0; len as usize];
            SystemRandom::new().fill(&mut data).ok()?;
            Some(json!(data))
        }
        "digest" => {
            let alg = match hash()? {
                "SHA-256" => &digest::SHA256,
                "SHA-384" => &digest::SHA384,
                "SHA-512" => &digest::SHA512,
                _ => return None,
            };
            Some(json!(digest::digest(alg, &bytes("data")?).as_ref()))
        }
        "sign" | "verify" => {
            let alg = match hash()? {
                "SHA-256" => hmac::HMAC_SHA256,
                "SHA-384" => hmac::HMAC_SHA384,
                "SHA-512" => hmac::HMAC_SHA512,
                _ => return None,
            };
            let key = hmac::Key::new(alg, &key_bytes(hash()?)?);
            let data = bytes("data")?;
            if op == "sign" {
                Some(json!(hmac::sign(&key, &data).as_ref()))
            } else {
                Some(json!(
                    hmac::verify(&key, &data, &bytes("signature")?).is_ok()
                ))
            }
        }
        "encrypt" | "decrypt" => {
            let raw = key_bytes("AES-GCM")?;
            let alg = match raw.len() {
                16 => &aead::AES_128_GCM,
                32 => &aead::AES_256_GCM,
                _ => return None,
            };
            let key = aead::LessSafeKey::new(aead::UnboundKey::new(alg, &raw).ok()?);
            // Web Crypto delegates IV uniqueness to the caller.
            let nonce = aead::Nonce::try_assume_unique_for_key(&bytes("iv")?).ok()?;
            let aad = aead::Aad::from(bytes("aad")?);
            let mut data = bytes("data")?;
            if op == "encrypt" {
                key.seal_in_place_append_tag(nonce, aad, &mut data).ok()?;
                Some(json!(data))
            } else {
                Some(json!(key.open_in_place(nonce, aad, &mut data).ok()?))
            }
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::handler::Handler;
    #[tokio::test]
    async fn raw_import_snapshots_the_view_before_algorithm_getters() {
        let h = Handler::new(
            r#"const RustJXHandler={default:async()=>{
            const s=crypto.subtle;
            const source=new Uint8Array(20).fill(13);
            const view=new DataView(source.buffer,2,16);
            const alg={get name(){source.fill(0); return "HMAC"}, hash:"SHA-256"};
            const actual=await s.importKey("raw",view,alg,false,["sign"]);
            const expected=await s.importKey("raw",new Uint8Array(16).fill(13),
                {name:"HMAC",hash:"SHA-256"},false,["verify"]);
            const msg=new Uint8Array([9]);
            const mac=await s.sign("HMAC",actual,msg);
            // AES raw import derives length from the bytes, not a generation option.
            const aes=await s.importKey("raw",view,{name:"AES-GCM",length:256},false,["encrypt"]);
            return Response.json([await s.verify("HMAC",expected,mac,msg),aes.algorithm.length]);
        }}"#,
            json!({}),
        )
        .unwrap();
        let out = h.run(json!({"url":"https://example.org"})).await.unwrap();
        assert_eq!(out["body"], json!(b"[true,128]"));
    }

    #[tokio::test]
    async fn opaque_keys_stay_out_of_serialized_arguments() {
        let h = Handler::new(r#"const RustJXHandler={default:async()=>{
            const s=crypto.subtle, original=JSON.stringify, calls=[];
            JSON.stringify = function(value,...rest) {
                const text=original(value,...rest);
                calls.push(text);
                return text;
            };
            const input=new Uint8Array(16).fill(73);
            const hmac=await s.importKey("raw",input,{name:"HMAC",hash:"SHA-256"},false,["sign","verify"]);
            const aes=await s.importKey("raw",input,"AES-GCM",false,["encrypt","decrypt"]);
            const alg={name:"AES-GCM",iv:new Uint8Array(12)};
            const msg=new Uint8Array([9]);
            const mac=await s.sign("HMAC",hmac,msg);
            input.fill(0);
            if (!await s.verify("HMAC",hmac,mac,msg)) throw Error("key changed");
            const cipher=await s.encrypt(alg,aes,msg);
            await s.decrypt(alg,aes,cipher);
            JSON.stringify=original;
            if (calls.some(text=>text.includes("73,73,73,73") || text.includes('"key":')))
                throw Error("key serialized");
            const fake=Object.assign(Object.create(CryptoKey.prototype),hmac);
            try { await s.sign("HMAC",fake,msg); } catch { return new Response("ok"); }
            throw Error("forged key");
        }}"#, json!({})).unwrap();
        let out = h.run(json!({"url":"https://example.org"})).await.unwrap();
        assert_eq!(out["body"], json!(b"ok"));
    }

    #[tokio::test]
    async fn known_answers_and_rejections() {
        let h=Handler::new(r#"const RustJXHandler={default:async()=>{
            const s=crypto.subtle;
            const hex=b=>new Uint8Array(b).toHex();
            const enc=x=>new TextEncoder().encode(x);
            const key=await s.importKey("raw",new Uint8Array(20).fill(11),{name:"HMAC",hash:"SHA-256"},false,["sign","verify"]);
            const msg=enc("Hi There");
            const mac=await s.sign("HMAC",key,msg);
            const aes=await s.importKey("raw",new Uint8Array(16),"AES-GCM",false,["encrypt","decrypt"]);
            const algorithm={name:"AES-GCM",iv:new Uint8Array(12)};
            const encrypted=await s.encrypt(algorithm,aes,new Uint8Array(16));
            const decrypted=await s.decrypt(algorithm,aes,encrypted);
            const ciphertext=hex(encrypted);
            new Uint8Array(encrypted)[0]^=1;
            const verifyOnly=await s.importKey("raw",msg,{name:"HMAC",hash:"SHA-256"},false,["verify"]);
            const hidden = {buffer:{value:new ArrayBuffer(0)},byteOffset:{value:0},byteLength:{value:1}};
            const abc = Object.defineProperties(enc("_abc").subarray(1),hidden);
            const view = Object.defineProperties(new DataView(enc("_abc").buffer,1),hidden);
            if (hex(await s.digest("SHA-256",view)) !== hex(await s.digest("SHA-256",abc))) throw Error("view");
            const random = Object.defineProperties(new Uint8Array(32),hidden);
            if (crypto.getRandomValues(random) !== random) throw Error("random");
            Object.setPrototypeOf(view, null);
            if (hex(await s.digest("SHA-256",view)) !== hex(await s.digest("SHA-256",abc))) throw Error("DataView");
            Object.setPrototypeOf(random, null);
            if (crypto.getRandomValues(random) !== random) throw Error("integer view");
            const fake = Object.setPrototypeOf(new Float64Array(1),Uint8Array.prototype);
            const raw = Object.setPrototypeOf(enc("abc").buffer,null);
            if (hex(await s.digest("SHA-256",raw)) !== hex(await s.digest("SHA-256",abc))) throw Error("raw buffer");
            const impostor = Object.assign(Object.create(ArrayBuffer.prototype), {length:1,0:42});
            let reads=0;
            const changing = {get name(){return ++reads === 1 ? "HMAC" : "AES-GCM"}};
            if (hex(await s.sign(changing,key,msg)) !== hex(mac) || reads !== 1) throw Error("algorithm");
            let errors=0;
            for(const bad of [
                ()=>s.digest("SHA-256",impostor),
                ()=>s.decrypt(algorithm,aes,encrypted),
                ()=>s.encrypt({...algorithm,tagLength:null},aes,msg),
                ()=>crypto.getRandomValues(fake),
                ()=>s.sign("HMAC",aes,msg),
                ()=>s.sign("HMAC",verifyOnly,msg),
                ()=>crypto.getRandomValues(new Uint8Array(65537)),
                ()=>crypto.getRandomValues(new Float64Array(1)),
                ()=>s.digest("MD5",msg),
            ]){try{await bad()}catch{errors++}}
            return Response.json([
                hex(await s.digest("SHA-256",abc)),hex(mac),
                await s.verify("HMAC",key,mac,msg),await s.verify("HMAC",key,mac,enc("bad")),
                ciphertext,hex(decrypted),errors,/^.{14}4.{3}-[89ab].{16}$/.test(crypto.randomUUID())
            ]);
        }}"#,json!({})).unwrap();
        let out = h.run(json!({"url":"https://example.org"})).await.unwrap();
        let bytes: Vec<u8> = serde_json::from_value(out["body"].clone()).unwrap();
        assert_eq!(
            serde_json::from_slice::<Value>(&bytes).unwrap(),
            json!([
                "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad",
                "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7",
                true,
                false,
                "0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf",
                "00000000000000000000000000000000",
                9,
                true
            ])
        );
    }
}
