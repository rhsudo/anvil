//! A message for one browser: encrypted so that only it can read it (RFC 8291, over RFC 8188's `aes128gcm`), and
//! signed so that its push service knows it comes from this Anvil (RFC 8292).

use aws_lc_rs::aead::{AES_128_GCM, Aad, LessSafeKey, NONCE_LEN, Nonce, UnboundKey};
use aws_lc_rs::agreement::{ECDH_P256, PrivateKey, UnparsedPublicKey, agree};
use aws_lc_rs::error::Unspecified;
use aws_lc_rs::hkdf::{HKDF_SHA256, KeyType, Salt};
use aws_lc_rs::rand::SystemRandom;
use aws_lc_rs::signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair};
use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD as BASE64;
use serde_json::json;

/// The one record's size: services take at least 4096 bytes (RFC 8030, 7.2), and a message is far shorter.
const RECORD: u32 = 4096;
/// What fits one record beside its padding byte, its tag and the header.
const LONGEST: usize = 3900;
/// How long a signature is good for; at most 24 hours (RFC 8292, 2).
const SIGNED_FOR_S: i64 = 12 * 60 * 60;
/// Who sends, which RFC 8292 asks for and Apple requires. Nobody's address: a push service has no need of the reader's.
const SENDER: &str = "https://anvil.invalid";

/// A browser's keys, as it made them. No `Debug`: whoever has them can write to it.
#[derive(Clone)]
pub struct Keys {
    pub p256dh: Vec<u8>,
    pub auth: Vec<u8>,
}

impl Keys {
    /// A point on the curve, uncompressed, and a 16-byte secret.
    pub fn valid(&self) -> bool {
        let point = UnparsedPublicKey::new(&ECDH_P256, &self.p256dh);
        self.p256dh.len() == 65
            && self.auth.len() == 16
            && PrivateKey::generate(&ECDH_P256)
                .is_ok_and(|mine| agree(&mine, point, Unspecified, |_| Ok(())).is_ok())
    }
}

struct Len(usize);

impl KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

fn derive(salt: &[u8], secret: &[u8], info: &[&[u8]], out: &mut [u8]) -> Result<(), Unspecified> {
    Salt::new(HKDF_SHA256, salt)
        .extract(secret)
        .expand(info, Len(out.len()))?
        .fill(out)
}

/// `text` for the browser with these keys. `mine` and `salt` are new for every message.
pub fn encrypt(
    to: &Keys,
    text: &[u8],
    mine: &PrivateKey,
    salt: [u8; 16],
) -> Result<Vec<u8>, Unspecified> {
    if text.len() > LONGEST {
        return Err(Unspecified);
    }
    let my_public = mine.compute_public_key()?;
    let my_public = my_public.as_ref();
    let theirs = UnparsedPublicKey::new(&ECDH_P256, &to.p256dh);
    let mut secret = [0; 32];
    agree(mine, theirs, Unspecified, |shared| {
        let info: [&[u8]; 3] = [b"WebPush: info\0", &to.p256dh, my_public];
        derive(&to.auth, shared, &info, &mut secret)
    })?;
    let (mut key, mut nonce) = ([0; 16], [0; NONCE_LEN]);
    derive(
        &salt,
        &secret,
        &[b"Content-Encoding: aes128gcm\0"],
        &mut key,
    )?;
    derive(&salt, &secret, &[b"Content-Encoding: nonce\0"], &mut nonce)?;
    // 2 ends the last record.
    let mut sealed = [text, &[2]].concat();
    LessSafeKey::new(UnboundKey::new(&AES_128_GCM, &key)?).seal_in_place_append_tag(
        Nonce::assume_unique_for_key(nonce),
        Aad::empty(),
        &mut sealed,
    )?;
    let size = RECORD.to_be_bytes();
    Ok([
        &salt[..],
        &size,
        &[my_public.len() as u8],
        my_public,
        &sealed,
    ]
    .concat())
}

/// A new signing key, as PKCS #8.
pub fn new_key() -> Result<Vec<u8>, Unspecified> {
    let made =
        EcdsaKeyPair::generate_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, &SystemRandom::new())?;
    Ok(made.as_ref().to_vec())
}

/// The public half, as a browser's `subscribe` takes it.
pub fn public_key(pkcs8: &[u8]) -> Result<Vec<u8>, Unspecified> {
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8);
    Ok(key.map_err(|_| Unspecified)?.public_key().as_ref().to_vec())
}

/// The `Authorization` header for a message to a push service (`https://host`), at `now_s` (Unix seconds).
pub fn authorization(pkcs8: &[u8], service: &str, now_s: i64) -> Result<String, Unspecified> {
    let key = EcdsaKeyPair::from_pkcs8(&ECDSA_P256_SHA256_FIXED_SIGNING, pkcs8)
        .map_err(|_| Unspecified)?;
    let part = |v: serde_json::Value| BASE64.encode(v.to_string());
    let head = part(json!({ "typ": "JWT", "alg": "ES256" }));
    let claims = json!({ "aud": service, "exp": now_s + SIGNED_FOR_S, "sub": SENDER });
    let signed = format!("{head}.{}", part(claims));
    let signature = key.sign(&SystemRandom::new(), signed.as_bytes())?;
    Ok(format!(
        "vapid t={signed}.{}, k={}",
        BASE64.encode(signature),
        BASE64.encode(key.public_key())
    ))
}
