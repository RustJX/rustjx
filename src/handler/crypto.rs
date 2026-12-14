use ring::{
    aead, digest, hmac,
    rand::{SecureRandom, SystemRandom},
};
use serde_json::{Value, json};

pub(super) fn apply(input: Value) -> Option<Value> {
    let bytes = |field: &str| serde_json::from_value::<Vec<u8>>(input.get(field)?.clone()).ok();
    let hash = || input.get("hash")?.as_str();
    let op = input["op"].as_str()?;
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
            let key = hmac::Key::new(alg, &bytes("key")?);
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
            let raw = bytes("key")?;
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
