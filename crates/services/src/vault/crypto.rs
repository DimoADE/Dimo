//! Authenticated encryption primitives for [`super::EncryptedFileVault`].
//!
//! Uses IETF-standard building blocks implemented without `unsafe` code on top of `sha2`:
//! - RFC 2104 HMAC-SHA256
//! - RFC 5869 HKDF-SHA256 (per-write key/nonce derivation from a fresh 256-bit OS CSPRNG salt)
//! - RFC 8439 ChaCha20 stream cipher (constant-time ARX construction)
//! - Encrypt-then-MAC envelope: `MAGIC ("DMV1") || SALT (32B) || CIPHERTEXT (NB) || TAG (32B)`

use std::fmt::Write as _;

use anyhow::{Result, bail};
use sha2::{Digest, Sha256};
use uuid::Uuid;

pub(crate) const VAULT_MAGIC: &[u8; 4] = b"DMV1";
const SALT_LEN: usize = 32;
const TAG_LEN: usize = 32;
const MIN_ENVELOPE_LEN: usize = VAULT_MAGIC.len() + SALT_LEN + TAG_LEN;
const HKDF_INFO: &[u8] = b"dimo-credential-vault-v1";

/// Computes RFC 2104 HMAC-SHA256.
pub(crate) fn hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    const BLOCK_SIZE: usize = 64;

    let mut key_block = [0u8; BLOCK_SIZE];
    if key.len() > BLOCK_SIZE {
        let digest = Sha256::digest(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; BLOCK_SIZE];
    let mut opad = [0x5cu8; BLOCK_SIZE];
    for i in 0..BLOCK_SIZE {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(ipad);
    inner.update(data);
    let inner_hash = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(opad);
    outer.update(inner_hash);
    let result: [u8; 32] = outer.finalize().into();

    key_block.fill(0);
    ipad.fill(0);
    opad.fill(0);
    result
}

/// Computes RFC 5869 HKDF-Extract using SHA-256.
pub(crate) fn hkdf_extract(salt: &[u8], ikm: &[u8]) -> [u8; 32] {
    let effective_salt = if salt.is_empty() {
        &[0u8; 32][..]
    } else {
        salt
    };
    hmac_sha256(effective_salt, ikm)
}

/// Computes RFC 5869 HKDF-Expand using SHA-256.
///
/// Panics if `out.len() > 255 * 32` (8160 bytes).
pub(crate) fn hkdf_expand(prk: &[u8; 32], info: &[u8], out: &mut [u8]) {
    assert!(
        out.len() <= 255 * 32,
        "HKDF-SHA256 output exceeds 255 blocks"
    );

    let mut previous: Option<[u8; 32]> = None;
    let mut counter: u8 = 1;
    let mut offset = 0;

    while offset < out.len() {
        let mut input = Vec::with_capacity(32 + info.len() + 1);
        if let Some(prev) = previous {
            input.extend_from_slice(&prev);
        }
        input.extend_from_slice(info);
        input.push(counter);

        let block = hmac_sha256(prk, &input);
        let take = (out.len() - offset).min(32);
        out[offset..offset + take].copy_from_slice(&block[..take]);
        previous = Some(block);
        offset += take;
        counter = counter.wrapping_add(1);
    }
}

/// Computes RFC 5869 HKDF-SHA256 (Extract + Expand).
pub(crate) fn hkdf_sha256(salt: &[u8], ikm: &[u8], info: &[u8], out: &mut [u8]) {
    let mut prk = hkdf_extract(salt, ikm);
    hkdf_expand(&prk, info, out);
    prk.fill(0);
}

/// Applies RFC 8439 ChaCha20 XOR keystream to `data` in place.
pub(crate) fn chacha20_xor(
    key: &[u8; 32],
    nonce: &[u8; 12],
    initial_counter: u32,
    data: &mut [u8],
) {
    let mut counter = initial_counter;
    for chunk in data.chunks_mut(64) {
        let block = chacha20_block(key, counter, nonce);
        for (byte, ks) in chunk.iter_mut().zip(block.iter()) {
            *byte ^= *ks;
        }
        counter = counter.wrapping_add(1);
    }
}

fn chacha20_block(key: &[u8; 32], counter: u32, nonce: &[u8; 12]) -> [u8; 64] {
    let initial = [
        0x6170_7865,
        0x3320_646e,
        0x7962_2d32,
        0x6b20_6574,
        read_u32_le(&key[0..4]),
        read_u32_le(&key[4..8]),
        read_u32_le(&key[8..12]),
        read_u32_le(&key[12..16]),
        read_u32_le(&key[16..20]),
        read_u32_le(&key[20..24]),
        read_u32_le(&key[24..28]),
        read_u32_le(&key[28..32]),
        counter,
        read_u32_le(&nonce[0..4]),
        read_u32_le(&nonce[4..8]),
        read_u32_le(&nonce[8..12]),
    ];

    let mut state = initial;
    for _ in 0..10 {
        // Column rounds
        quarter_round(&mut state, 0, 4, 8, 12);
        quarter_round(&mut state, 1, 5, 9, 13);
        quarter_round(&mut state, 2, 6, 10, 14);
        quarter_round(&mut state, 3, 7, 11, 15);
        // Diagonal rounds
        quarter_round(&mut state, 0, 5, 10, 15);
        quarter_round(&mut state, 1, 6, 11, 12);
        quarter_round(&mut state, 2, 7, 8, 13);
        quarter_round(&mut state, 3, 4, 9, 14);
    }

    let mut output = [0u8; 64];
    for i in 0..16 {
        let word = state[i].wrapping_add(initial[i]);
        output[i * 4..(i + 1) * 4].copy_from_slice(&word.to_le_bytes());
    }
    output
}

#[inline]
fn quarter_round(s: &mut [u32; 16], a: usize, b: usize, c: usize, d: usize) {
    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(16);

    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(12);

    s[a] = s[a].wrapping_add(s[b]);
    s[d] ^= s[a];
    s[d] = s[d].rotate_left(8);

    s[c] = s[c].wrapping_add(s[d]);
    s[b] ^= s[c];
    s[b] = s[b].rotate_left(7);
}

#[inline]
fn read_u32_le(slice: &[u8]) -> u32 {
    u32::from_le_bytes([slice[0], slice[1], slice[2], slice[3]])
}

/// Constant-time equality comparison for fixed-size MAC tags.
pub(crate) fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

/// Generates 32 uniformly distributed random bytes sourced from the OS CSPRNG
/// via `uuid::Uuid::new_v4` (3 x 122 = 366 bits of CSPRNG entropy whitened via SHA-256).
pub(crate) fn random_bytes_32() -> [u8; 32] {
    let mut hasher = Sha256::new();
    hasher.update(Uuid::new_v4().as_bytes());
    hasher.update(Uuid::new_v4().as_bytes());
    hasher.update(Uuid::new_v4().as_bytes());
    hasher.finalize().into()
}

fn derive_subkeys(master_key: &[u8; 32], salt: &[u8; SALT_LEN]) -> ([u8; 32], [u8; 12], [u8; 32]) {
    let mut okm = [0u8; 76];
    hkdf_sha256(salt, master_key, HKDF_INFO, &mut okm);

    let mut enc_key = [0u8; 32];
    let mut nonce = [0u8; 12];
    let mut mac_key = [0u8; 32];
    enc_key.copy_from_slice(&okm[0..32]);
    nonce.copy_from_slice(&okm[32..44]);
    mac_key.copy_from_slice(&okm[44..76]);
    okm.fill(0);

    (enc_key, nonce, mac_key)
}

/// Encrypts and authenticates `plaintext` under `master_key` using a fresh 256-bit random salt.
pub(crate) fn seal(master_key: &[u8; 32], plaintext: &[u8]) -> Vec<u8> {
    let salt = random_bytes_32();
    let (mut enc_key, mut nonce, mut mac_key) = derive_subkeys(master_key, &salt);

    let mut ciphertext = plaintext.to_vec();
    chacha20_xor(&enc_key, &nonce, 1, &mut ciphertext);

    let mut envelope = Vec::with_capacity(MIN_ENVELOPE_LEN + ciphertext.len());
    envelope.extend_from_slice(VAULT_MAGIC);
    envelope.extend_from_slice(&salt);
    envelope.extend_from_slice(&ciphertext);

    let tag = hmac_sha256(&mac_key, &envelope);
    envelope.extend_from_slice(&tag);

    enc_key.fill(0);
    nonce.fill(0);
    mac_key.fill(0);
    envelope
}

/// Authenticates and decrypts an envelope created by [`seal`].
pub(crate) fn open(master_key: &[u8; 32], sealed: &[u8]) -> Result<Vec<u8>> {
    if sealed.len() < MIN_ENVELOPE_LEN {
        bail!("vault payload is truncated or corrupted");
    }
    if &sealed[..VAULT_MAGIC.len()] != VAULT_MAGIC {
        bail!("vault payload has unrecognized format header");
    }

    let payload_end = sealed.len() - TAG_LEN;
    let salt_start = VAULT_MAGIC.len();
    let salt_end = salt_start + SALT_LEN;
    let mut salt = [0u8; SALT_LEN];
    salt.copy_from_slice(&sealed[salt_start..salt_end]);

    let ciphertext = &sealed[salt_end..payload_end];
    let stored_tag = &sealed[payload_end..];

    let (mut enc_key, mut nonce, mut mac_key) = derive_subkeys(master_key, &salt);
    let expected_tag = hmac_sha256(&mac_key, &sealed[..payload_end]);

    if !ct_eq(stored_tag, &expected_tag) {
        enc_key.fill(0);
        nonce.fill(0);
        mac_key.fill(0);
        bail!("vault authentication failed: invalid master key or corrupted vault file");
    }

    let mut plaintext = ciphertext.to_vec();
    chacha20_xor(&enc_key, &nonce, 1, &mut plaintext);

    enc_key.fill(0);
    nonce.fill(0);
    mac_key.fill(0);
    Ok(plaintext)
}

pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(&mut out, "{byte:02x}");
    }
    out
}

pub(crate) fn hex_decode_32(hex: &str) -> Result<[u8; 32]> {
    let trimmed = hex.trim();
    if trimmed.len() != 64 || !trimmed.is_ascii() {
        bail!("invalid hex-encoded 32-byte key length");
    }
    let mut out = [0u8; 32];
    for (idx, chunk) in trimmed.as_bytes().chunks_exact(2).enumerate() {
        let hi = decode_nibble(chunk[0])?;
        let lo = decode_nibble(chunk[1])?;
        out[idx] = (hi << 4) | lo;
    }
    Ok(out)
}

fn decode_nibble(byte: u8) -> Result<u8> {
    match byte {
        b'0'..=b'9' => Ok(byte - b'0'),
        b'a'..=b'f' => Ok(byte - b'a' + 10),
        b'A'..=b'F' => Ok(byte - b'A' + 10),
        _ => bail!("invalid hex character in key"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex_to_vec(hex: &str) -> Vec<u8> {
        hex.as_bytes()
            .chunks_exact(2)
            .map(|pair| (decode_nibble(pair[0]).unwrap() << 4) | decode_nibble(pair[1]).unwrap())
            .collect()
    }

    #[test]
    fn hmac_sha256_matches_rfc_4231_test_vectors() {
        // RFC 4231 Test Case 1
        let key1 = [0x0bu8; 20];
        let data1 = b"Hi There";
        assert_eq!(
            hex_encode(&hmac_sha256(&key1, data1)),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );

        // RFC 4231 Test Case 2
        let key2 = b"Jefe";
        let data2 = b"what do ya want for nothing?";
        assert_eq!(
            hex_encode(&hmac_sha256(key2, data2)),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );

        // RFC 4231 Test Case 6 (key longer than block size: 131 bytes of 0xaa)
        let key6 = [0xaau8; 131];
        let data6 = b"Test Using Larger Than Block-Size Key - Hash Key First";
        assert_eq!(
            hex_encode(&hmac_sha256(&key6, data6)),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn hkdf_sha256_matches_rfc_5869_test_case_1() {
        let ikm = [0x0bu8; 22];
        let salt = hex_to_vec("000102030405060708090a0b0c");
        let info = hex_to_vec("f0f1f2f3f4f5f6f7f8f9");
        let mut okm = [0u8; 42];
        hkdf_sha256(&salt, &ikm, &info, &mut okm);
        assert_eq!(
            hex_encode(&okm),
            "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865"
        );
    }

    #[test]
    fn chacha20_matches_rfc_8439_section_2_4_2_vector() {
        let key: [u8; 32] =
            hex_to_vec("000102030405060708090a0b0c0d0e0f101112131415161718191a1b1c1d1e1f")
                .try_into()
                .unwrap();
        let nonce: [u8; 12] = hex_to_vec("000000000000004a00000000").try_into().unwrap();
        let plaintext = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
        let expected_ciphertext = hex_to_vec(
            "6e2e359a2568f98041ba0728dd0d6981e97e7aec1d4360c20a27afccfd9fae0bf91b65c5524733ab8f593dabcd62b3571639d624e65152ab8f530c359f0861d807ca0dbf500d6a6156a38e088a22b65e52bc514d16ccf806818ce91ab77937365af90bbf74a35be6b40b8eedf2785e42874d",
        );

        let mut buf = plaintext.to_vec();
        chacha20_xor(&key, &nonce, 1, &mut buf);
        assert_eq!(buf, expected_ciphertext);

        // Decryption is symmetric.
        chacha20_xor(&key, &nonce, 1, &mut buf);
        assert_eq!(buf, plaintext);
    }

    #[test]
    fn seal_and_open_round_trip_and_reject_tampering_or_wrong_key() {
        let key = random_bytes_32();
        let wrong_key = random_bytes_32();
        let plaintext = br#"{"github":"ghp_secret_value"}"#;

        let sealed_a = seal(&key, plaintext);
        let sealed_b = seal(&key, plaintext);
        assert_ne!(
            sealed_a, sealed_b,
            "unique random salt must produce distinct ciphertexts"
        );
        assert!(!sealed_a.windows(10).any(|w| w == b"ghp_secret"));

        assert_eq!(open(&key, &sealed_a).expect("decrypt"), plaintext);
        assert!(open(&wrong_key, &sealed_a).is_err(), "wrong key must fail");

        // Single-bit tamper in header, salt, ciphertext, and tag must all fail authentication.
        for flip_pos in [0, 5, VAULT_MAGIC.len() + SALT_LEN, sealed_a.len() - 1] {
            let mut tampered = sealed_a.clone();
            tampered[flip_pos] ^= 0x01;
            assert!(
                open(&key, &tampered).is_err(),
                "tampering byte {flip_pos} must be rejected"
            );
        }

        // Truncated payloads must fail cleanly.
        assert!(open(&key, &sealed_a[..10]).is_err());
    }
}
