use base64::{Engine, engine::general_purpose::STANDARD};
use ring::aead::{AES_256_GCM, Aad, LessSafeKey, Nonce, UnboundKey};
use sha2::{Digest, Sha256};

fn key(admin_secret: &str) -> Option<LessSafeKey> {
    let mut digest = Sha256::new();
    digest.update(b"refract/redeem-code/v1\0");
    digest.update(admin_secret.as_bytes());
    let key = UnboundKey::new(&AES_256_GCM, &digest.finalize()).ok()?;
    Some(LessSafeKey::new(key))
}

pub(crate) fn seal(code: &str, code_hash: &str, admin_secret: &str) -> Option<String> {
    let mut nonce = [0; 12];
    getrandom::getrandom(&mut nonce).ok()?;
    let mut ciphertext = code.as_bytes().to_vec();
    key(admin_secret)?
        .seal_in_place_append_tag(
            Nonce::assume_unique_for_key(nonce),
            Aad::from(code_hash.as_bytes()),
            &mut ciphertext,
        )
        .ok()?;
    let mut payload = nonce.to_vec();
    payload.extend(ciphertext);
    Some(STANDARD.encode(payload))
}

pub(crate) fn open(sealed: &str, code_hash: &str, admin_secret: &str) -> Option<String> {
    let mut payload = STANDARD.decode(sealed).ok()?;
    let (nonce, ciphertext) = payload.split_at_mut_checked(12)?;
    let plaintext = key(admin_secret)?
        .open_in_place(
            Nonce::try_assume_unique_for_key(nonce).ok()?,
            Aad::from(code_hash.as_bytes()),
            ciphertext,
        )
        .ok()?;
    String::from_utf8(plaintext.to_vec()).ok()
}
