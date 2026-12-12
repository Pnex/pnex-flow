// Licensed under the Apache License, Version 2.0

//! Decrypt the TLS identities that Node.js reads with a `passphrase`: a PKCS#12 (`pfx`) file, a
//! PKCS#8 `ENCRYPTED PRIVATE KEY`, and an OpenSSL `Proc-Type: 4,ENCRYPTED` PEM key.
//!
//! Ciphers: PBES2 with PBKDF2 and AES-CBC or 3DES-CBC (OpenSSL 3 default), and the PKCS#12
//! `pbeWithSHAAnd3-KeyTripleDES-CBC` scheme (OpenSSL 1.x default for keys). RC2 and RC4 are
//! refused, as Node.js 18 and later refuse them (OpenSSL 3 without its legacy provider).

use std::num::NonZeroU32;

use aws_lc_rs::cipher::{
    AES_128, AES_192, AES_256, Algorithm, DecryptionContext, PaddedBlockDecryptingKey, UnboundCipherKey,
};
use aws_lc_rs::{digest, hmac, iv::FixedLength, pbkdf2};
use base64::Engine;
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer};

use super::tls_client::der::tlv;

const OID_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x01];
const OID_ENCRYPTED_DATA: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x07, 0x06];
const OID_KEY_BAG: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x0a, 0x01, 0x01];
const OID_SHROUDED_KEY_BAG: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x0a, 0x01, 0x02];
const OID_CERT_BAG: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x0a, 0x01, 0x03];
const OID_X509_CERT: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09, 0x16, 0x01];
const OID_LOCAL_KEY_ID: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x09, 0x15];
const OID_PBES2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x05, 0x0d];
const OID_PBKDF2: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x05, 0x0c];
const OID_PBE_SHA1_3DES: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x01, 0x0c, 0x01, 0x03];
const OID_HMAC_SHA1: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x07];
const OID_HMAC_SHA256: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x09];
const OID_HMAC_SHA384: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x0a];
const OID_HMAC_SHA512: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x02, 0x0b];
const OID_AES128_CBC: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x01, 0x02];
const OID_AES192_CBC: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x01, 0x16];
const OID_AES256_CBC: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x01, 0x2a];
const OID_DES_EDE3_CBC: &[u8] = &[0x2a, 0x86, 0x48, 0x86, 0xf7, 0x0d, 0x03, 0x07];
const OID_SHA1: &[u8] = &[0x2b, 0x0e, 0x03, 0x02, 0x1a];
const OID_SHA256: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01];
const OID_SHA384: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x02];
const OID_SHA512: &[u8] = &[0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x03];

const SEQUENCE: u8 = 0x30;
const SET: u8 = 0x31;
const OID: u8 = 0x06;
const OCTET_STRING: u8 = 0x04;
const INTEGER: u8 = 0x02;
const CONTEXT_0: u8 = 0xa0;

/// A TLS client identity: the certificate chain (leaf first), its key, and the other certificates.
pub(crate) struct Identity {
    pub chain: Vec<CertificateDer<'static>>,
    pub key: PrivateKeyDer<'static>,
    /// Node.js adds the other certificates of a `pfx` to its trusted CAs.
    pub ca: Vec<CertificateDer<'static>>,
}

fn invalid(what: &str) -> anyhow::Error {
    crate::PnexFlowError::invalid_operation(what)
}

fn unsupported(what: &str) -> anyhow::Error {
    crate::PnexFlowError::NotSupported(what.to_owned()).into()
}

/// The OpenSSL error that Node.js reports for a wrong passphrase.
fn bad_decrypt() -> anyhow::Error {
    invalid("bad decrypt")
}

/// One DER element of the expected tag; returns its content and the rest.
fn expect(input: &[u8], tag: u8) -> crate::Result<(&[u8], &[u8])> {
    match tlv(input) {
        Some((t, value, rest)) if t == tag => Ok((value, rest)),
        _ => Err(invalid("Unsupported PKCS12 PFX data")),
    }
}

/// All the DER elements of a SEQUENCE or SET content, as (tag, value).
fn elements(mut input: &[u8]) -> crate::Result<Vec<(u8, &[u8])>> {
    let mut out = Vec::new();
    while !input.is_empty() {
        let (tag, value, rest) = tlv(input).ok_or_else(|| invalid("Unsupported PKCS12 PFX data"))?;
        out.push((tag, value));
        input = rest;
    }
    Ok(out)
}

fn integer(value: &[u8]) -> crate::Result<u32> {
    if value.is_empty() || value.len() > 4 {
        return Err(invalid("Unsupported PKCS12 PFX data"));
    }
    Ok(value.iter().fold(0u32, |acc, b| (acc << 8) | *b as u32))
}

fn iterations(value: &[u8]) -> crate::Result<NonZeroU32> {
    NonZeroU32::new(integer(value)?).ok_or_else(|| invalid("Unsupported PKCS12 PFX data"))
}

/// CBC decryption with PKCS#7 padding. A wrong key gives a bad padding: "bad decrypt".
fn cbc_decrypt(algorithm: &'static Algorithm, key: &[u8], iv: &[u8], data: &[u8]) -> crate::Result<Vec<u8>> {
    let key = UnboundCipherKey::new(algorithm, key).map_err(|_| bad_decrypt())?;
    let key = PaddedBlockDecryptingKey::cbc_pkcs7(key).map_err(|_| bad_decrypt())?;
    let context = match iv.len() {
        16 => DecryptionContext::Iv128(FixedLength::from(<[u8; 16]>::try_from(iv).map_err(|_| bad_decrypt())?)),
        _ => return Err(invalid("Unsupported PKCS12 PFX data")),
    };
    let mut buffer = data.to_vec();
    let plain = key.decrypt(&mut buffer, context).map_err(|_| bad_decrypt())?;
    Ok(plain.to_vec())
}

/// 3DES (EDE, three keys) CBC decryption with PKCS#7 padding. A wrong key gives a bad padding.
fn des3_cbc_decrypt(key: &[u8], iv: &[u8], data: &[u8]) -> crate::Result<Vec<u8>> {
    use des::cipher::{BlockCipherDecrypt, KeyInit};
    let cipher = des::TdesEde3::new_from_slice(key).map_err(|_| bad_decrypt())?;
    let mut previous: [u8; 8] = iv.try_into().map_err(|_| invalid("Unsupported PKCS12 PFX data"))?;
    if data.is_empty() || !data.len().is_multiple_of(8) {
        return Err(bad_decrypt());
    }
    let mut out = Vec::with_capacity(data.len());
    for chunk in data.as_chunks::<8>().0 {
        let mut block = des::cipher::Block::<des::TdesEde3>::from(*chunk);
        cipher.decrypt_block(&mut block);
        out.extend(block.iter().zip(previous).map(|(b, p)| b ^ p));
        previous = *chunk;
    }
    let pad = *out.last().unwrap_or(&0) as usize;
    if !(1..=8).contains(&pad) || !out[out.len() - pad..].iter().all(|b| *b as usize == pad) {
        return Err(bad_decrypt());
    }
    out.truncate(out.len() - pad);
    Ok(out)
}

/// Decrypt `data` with an `AlgorithmIdentifier` of a password-based scheme (PKCS#5 PBES2, or the
/// PKCS#12 3DES scheme).
fn pbe_decrypt(algorithm_id: &[u8], password: &[u8], data: &[u8]) -> crate::Result<Vec<u8>> {
    let (oid, params) = expect(algorithm_id, OID)?;
    if oid == OID_PBES2 {
        let (params, _) = expect(params, SEQUENCE)?;
        let (kdf, rest) = expect(params, SEQUENCE)?;
        let (scheme, _) = expect(rest, SEQUENCE)?;
        let (kdf_oid, kdf_params) = expect(kdf, OID)?;
        if kdf_oid != OID_PBKDF2 {
            return Err(unsupported("this PBES2 key derivation function is not supported (only PBKDF2)"));
        }
        let (kdf_params, _) = expect(kdf_params, SEQUENCE)?;
        let fields = elements(kdf_params)?;
        let (salt, count) = match fields.as_slice() {
            [(OCTET_STRING, salt), (INTEGER, count), ..] => (*salt, iterations(count)?),
            _ => return Err(invalid("Unsupported PKCS12 PFX data")),
        };
        let mut prf = pbkdf2::PBKDF2_HMAC_SHA1;
        for (tag, value) in &fields[2..] {
            if *tag == SEQUENCE {
                let (prf_oid, _) = expect(value, OID)?;
                prf = match prf_oid {
                    OID_HMAC_SHA1 => pbkdf2::PBKDF2_HMAC_SHA1,
                    OID_HMAC_SHA256 => pbkdf2::PBKDF2_HMAC_SHA256,
                    OID_HMAC_SHA384 => pbkdf2::PBKDF2_HMAC_SHA384,
                    OID_HMAC_SHA512 => pbkdf2::PBKDF2_HMAC_SHA512,
                    _ => return Err(unsupported("this PBKDF2 pseudo-random function is not supported")),
                };
            }
        }
        let (cipher_oid, iv) = expect(scheme, OID)?;
        let (iv, _) = expect(iv, OCTET_STRING)?;
        let (algorithm, key_len) = match cipher_oid {
            OID_AES128_CBC => (Some(&AES_128), 16),
            OID_AES192_CBC => (Some(&AES_192), 24),
            OID_AES256_CBC => (Some(&AES_256), 32),
            OID_DES_EDE3_CBC => (None, 24),
            _ => return Err(unsupported("this PBES2 cipher is not supported (AES-CBC and 3DES-CBC only)")),
        };
        let mut key = vec![0u8; key_len];
        pbkdf2::derive(prf, count, salt, password, &mut key);
        return match algorithm {
            Some(algorithm) => cbc_decrypt(algorithm, &key, iv, data),
            None => des3_cbc_decrypt(&key, iv, data),
        };
    }
    if oid == OID_PBE_SHA1_3DES {
        let (params, _) = expect(params, SEQUENCE)?;
        let (salt, rest) = expect(params, OCTET_STRING)?;
        let (count, _) = expect(rest, INTEGER)?;
        let count = integer(count)?;
        let sha1 = &digest::SHA1_FOR_LEGACY_USE_ONLY;
        // OpenSSL tries an empty password as both `""` and no password, as for the MAC.
        let mut candidates = vec![bmp_password(password)];
        if password.is_empty() {
            candidates.push(Vec::new());
        }
        let mut result = Err(bad_decrypt());
        for candidate in candidates {
            let key = pkcs12_kdf(sha1, &candidate, salt, 1, count, 24);
            let iv = pkcs12_kdf(sha1, &candidate, salt, 2, count, 8);
            result = des3_cbc_decrypt(&key, &iv, data);
            if result.is_ok() {
                break;
            }
        }
        return result;
    }
    // RC2 and RC4 (the PKCS#12 default of OpenSSL 1.x for certificates).
    Err(unsupported(
        "this PKCS#12 cipher is not supported: re-export the file with AES (OpenSSL 3 default), as Node.js 18 and later also refuse RC2 and RC4",
    ))
}

/// The PKCS#12 password: a NUL-terminated big-endian UTF-16 string (RFC 7292 B.1).
fn bmp_password(password: &[u8]) -> Vec<u8> {
    let text = String::from_utf8_lossy(password);
    let mut out: Vec<u8> = text.encode_utf16().flat_map(|unit| unit.to_be_bytes()).collect();
    out.extend_from_slice(&[0, 0]);
    out
}

/// The PKCS#12 key derivation function (RFC 7292 appendix B.2).
fn pkcs12_kdf(
    algorithm: &'static digest::Algorithm,
    password: &[u8],
    salt: &[u8],
    id: u8,
    iterations: u32,
    len: usize,
) -> Vec<u8> {
    let u = algorithm.output_len();
    let v = algorithm.block_len();
    let fill = |input: &[u8]| -> Vec<u8> {
        if input.is_empty() {
            return Vec::new();
        }
        let size = v * input.len().div_ceil(v);
        input.iter().cycle().take(size).copied().collect()
    };
    let mut i = fill(salt);
    i.extend(fill(password));
    let mut out = Vec::with_capacity(len);
    while out.len() < len {
        let mut context = digest::Context::new(algorithm);
        context.update(&vec![id; v]);
        context.update(&i);
        let mut a = context.finish().as_ref().to_vec();
        for _ in 1..iterations.max(1) {
            a = digest::digest(algorithm, &a).as_ref().to_vec();
        }
        out.extend_from_slice(&a[..u.min(len - out.len())]);
        if out.len() >= len {
            break;
        }
        let b: Vec<u8> = a.iter().cycle().take(v).copied().collect();
        for block in i.chunks_mut(v) {
            // block = (block + b + 1) mod 2^(8v)
            let mut carry = 1u16;
            for (x, y) in block.iter_mut().zip(&b).rev() {
                let sum = *x as u16 + *y as u16 + carry;
                *x = sum as u8;
                carry = sum >> 8;
            }
        }
    }
    out
}

/// Check the integrity MAC of a PFX. OpenSSL tries an empty password as both `""` and no password.
fn verify_mac(mac_data: &[u8], auth_safe: &[u8], password: &[u8]) -> crate::Result<()> {
    let (digest_info, rest) = expect(mac_data, SEQUENCE)?;
    let (algorithm_id, rest_info) = expect(digest_info, SEQUENCE)?;
    let (expected, _) = expect(rest_info, OCTET_STRING)?;
    let (digest_oid, _) = expect(algorithm_id, OID)?;
    let (salt, rest) = expect(rest, OCTET_STRING)?;
    let count = match tlv(rest) {
        Some((INTEGER, value, _)) => integer(value)?,
        _ => 1,
    };
    let (digest_algorithm, hmac_algorithm) = match digest_oid {
        OID_SHA1 => (&digest::SHA1_FOR_LEGACY_USE_ONLY, hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY),
        OID_SHA256 => (&digest::SHA256, hmac::HMAC_SHA256),
        OID_SHA384 => (&digest::SHA384, hmac::HMAC_SHA384),
        OID_SHA512 => (&digest::SHA512, hmac::HMAC_SHA512),
        _ => return Err(unsupported("this PKCS#12 MAC digest is not supported")),
    };
    let mut candidates = vec![bmp_password(password)];
    if password.is_empty() {
        candidates.push(Vec::new());
    }
    for candidate in candidates {
        let key = pkcs12_kdf(digest_algorithm, &candidate, salt, 3, count, digest_algorithm.output_len());
        if hmac::verify(&hmac::Key::new(hmac_algorithm, &key), auth_safe, expected).is_ok() {
            return Ok(());
        }
    }
    Err(invalid("mac verify failure"))
}

/// `EncryptedPrivateKeyInfo` (PKCS#8) to the plain `PrivateKeyInfo`.
fn decrypt_private_key_info(der: &[u8], password: &[u8]) -> crate::Result<Vec<u8>> {
    let (info, _) = expect(der, SEQUENCE)?;
    let (algorithm_id, rest) = expect(info, SEQUENCE)?;
    let (data, _) = expect(rest, OCTET_STRING)?;
    pbe_decrypt(algorithm_id, password, data)
}

/// Read a PKCS#12 file, as `tls.createSecureContext({pfx, passphrase})`.
pub(crate) fn parse_pfx(pfx: &[u8], passphrase: Option<&str>) -> crate::Result<Identity> {
    let password = passphrase.unwrap_or("").as_bytes();
    let (pfx, _) = expect(pfx, SEQUENCE)?;
    let (_version, rest) = expect(pfx, INTEGER)?;
    let (auth_safe, rest) = expect(rest, SEQUENCE)?;
    let (content_type, content) = expect(auth_safe, OID)?;
    if content_type != OID_DATA {
        return Err(unsupported("PKCS#12 files signed with a public key are not supported"));
    }
    let (content, _) = expect(content, CONTEXT_0)?;
    // shortcut: DER only. A BER file (constructed OCTET STRING) is refused; Windows exports are DER.
    let (auth_safe_data, _) = expect(content, OCTET_STRING)?;
    if let Some((SEQUENCE, mac_data, _)) = tlv(rest) {
        verify_mac(mac_data, auth_safe_data, password)?;
    }

    let mut keys: Vec<(Option<Vec<u8>>, Vec<u8>)> = Vec::new();
    let mut certs: Vec<(Option<Vec<u8>>, Vec<u8>)> = Vec::new();
    let (contents, _) = expect(auth_safe_data, SEQUENCE)?;
    for (tag, content_info) in elements(contents)? {
        if tag != SEQUENCE {
            return Err(invalid("Unsupported PKCS12 PFX data"));
        }
        let (content_type, content) = expect(content_info, OID)?;
        let (content, _) = expect(content, CONTEXT_0)?;
        let safe_contents = if content_type == OID_DATA {
            expect(content, OCTET_STRING)?.0.to_vec()
        } else if content_type == OID_ENCRYPTED_DATA {
            let (encrypted_data, _) = expect(content, SEQUENCE)?;
            let (_version, rest) = expect(encrypted_data, INTEGER)?;
            let (info, _) = expect(rest, SEQUENCE)?;
            let (_type, rest) = expect(info, OID)?;
            let (algorithm_id, rest) = expect(rest, SEQUENCE)?;
            let (data, _) = expect(rest, 0x80)?;
            pbe_decrypt(algorithm_id, password, data)?
        } else {
            return Err(unsupported("PKCS#12 enveloped data is not supported"));
        };
        let (bags, _) = expect(&safe_contents, SEQUENCE)?;
        for (tag, bag) in elements(bags)? {
            if tag != SEQUENCE {
                return Err(invalid("Unsupported PKCS12 PFX data"));
            }
            let (bag_id, rest) = expect(bag, OID)?;
            let (value, rest) = expect(rest, CONTEXT_0)?;
            let local_key_id = local_key_id(rest);
            if bag_id == OID_KEY_BAG {
                keys.push((local_key_id, expect(value, SEQUENCE).map(|_| value.to_vec())?));
            } else if bag_id == OID_SHROUDED_KEY_BAG {
                keys.push((local_key_id, decrypt_private_key_info(value, password)?));
            } else if bag_id == OID_CERT_BAG {
                let (cert_bag, _) = expect(value, SEQUENCE)?;
                let (cert_type, rest) = expect(cert_bag, OID)?;
                if cert_type == OID_X509_CERT {
                    let (wrapped, _) = expect(rest, CONTEXT_0)?;
                    certs.push((local_key_id, expect(wrapped, OCTET_STRING)?.0.to_vec()));
                }
            }
        }
    }

    let (key_id, key) = keys.into_iter().next().ok_or_else(|| invalid("Unsupported PKCS12 PFX data"))?;
    // The leaf has the localKeyId of the key, as OpenSSL `PKCS12_parse` decides.
    let leaf = certs
        .iter()
        .position(|(id, _)| key_id.is_some() && *id == key_id)
        .or(if certs.is_empty() { None } else { Some(0) })
        .ok_or_else(|| invalid("Unsupported PKCS12 PFX data"))?;
    let (_, leaf_der) = certs.remove(leaf);
    let ca: Vec<CertificateDer<'static>> = certs.into_iter().map(|(_, der)| CertificateDer::from(der)).collect();
    let mut chain = vec![CertificateDer::from(leaf_der)];
    chain.extend(ca.iter().cloned());
    Ok(Identity { chain, key: PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)), ca })
}

fn local_key_id(attributes: &[u8]) -> Option<Vec<u8>> {
    let (set, _) = expect(attributes, SET).ok()?;
    for (tag, attribute) in elements(set).ok()? {
        if tag != SEQUENCE {
            continue;
        }
        let (oid, rest) = expect(attribute, OID).ok()?;
        if oid == OID_LOCAL_KEY_ID {
            let (values, _) = expect(rest, SET).ok()?;
            return Some(expect(values, OCTET_STRING).ok()?.0.to_vec());
        }
    }
    None
}

/// Decrypt a PEM private key that `is_encrypted_pem` detects, as OpenSSL with a `passphrase`.
pub(crate) fn decrypt_pem_key(pem: &[u8], passphrase: Option<&str>) -> crate::Result<PrivateKeyDer<'static>> {
    let text = String::from_utf8_lossy(pem);
    let password = passphrase.unwrap_or("").as_bytes();
    let block = |label: &str| -> Option<String> {
        let begin = format!("-----BEGIN {label}-----");
        let start = text.find(&begin)? + begin.len();
        let end = text[start..].find(&format!("-----END {label}-----"))? + start;
        Some(text[start..end].to_owned())
    };
    let base64 = |body: &str| -> crate::Result<Vec<u8>> {
        let compact: String = body.chars().filter(|c| !c.is_whitespace()).collect();
        base64::engine::general_purpose::STANDARD.decode(compact).map_err(|_| invalid("Invalid private key"))
    };
    if let Some(body) = block("ENCRYPTED PRIVATE KEY") {
        let key = decrypt_private_key_info(&base64(&body)?, password)?;
        return Ok(PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(key)));
    }
    for (label, kind) in [("RSA PRIVATE KEY", 1), ("EC PRIVATE KEY", 2), ("PRIVATE KEY", 8)] {
        let Some(body) = block(label) else { continue };
        let (headers, data) = body.split_once("\n\n").or_else(|| body.split_once("\r\n\r\n")).unwrap_or(("", &body));
        let dek = headers
            .lines()
            .find_map(|line| line.trim().strip_prefix("DEK-Info:"))
            .ok_or_else(|| invalid("Invalid private key"))?;
        let (cipher, iv_hex) = dek.trim().split_once(',').ok_or_else(|| invalid("Invalid private key"))?;
        let iv = (0..iv_hex.trim().len())
            .step_by(2)
            .map(|i| u8::from_str_radix(iv_hex.trim().get(i..i + 2).unwrap_or("zz"), 16))
            .collect::<Result<Vec<u8>, _>>()
            .map_err(|_| invalid("Invalid private key"))?;
        let (algorithm, key_len) = match cipher.trim() {
            "AES-128-CBC" => (Some(&AES_128), 16),
            "AES-192-CBC" => (Some(&AES_192), 24),
            "AES-256-CBC" => (Some(&AES_256), 32),
            "DES-EDE3-CBC" => (None, 24),
            other => return Err(unsupported(&format!("PEM keys encrypted with {other} are not supported"))),
        };
        let salt = iv.get(..8).ok_or_else(|| invalid("Invalid private key"))?;
        let key = evp_bytes_to_key(password, salt, key_len);
        let der = match algorithm {
            Some(algorithm) => cbc_decrypt(algorithm, &key, &iv, &base64(data)?)?,
            None => des3_cbc_decrypt(&key, &iv, &base64(data)?)?,
        };
        return Ok(match kind {
            1 => PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(der)),
            2 => PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(der)),
            _ => PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der)),
        });
    }
    Err(invalid("Invalid private key"))
}

/// OpenSSL `EVP_BytesToKey` with MD5 and one iteration: the key of a `Proc-Type: 4,ENCRYPTED` PEM.
fn evp_bytes_to_key(password: &[u8], salt: &[u8], len: usize) -> Vec<u8> {
    use md5::Digest;
    let mut out = Vec::with_capacity(len);
    let mut previous: Vec<u8> = Vec::new();
    while out.len() < len {
        let mut hasher = md5::Md5::new();
        hasher.update(&previous);
        hasher.update(password);
        hasher.update(salt);
        previous = hasher.finalize().to_vec();
        out.extend_from_slice(&previous);
    }
    out.truncate(len);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::pem::PemObject;

    const UPSTREAM_PFX: &[u8] = include_bytes!("../../../../../../3rd-party/node-red/test/resources/ssl/test.pfx");

    #[test]
    fn reads_the_upstream_pfx_with_its_empty_passphrase() {
        let identity = parse_pfx(UPSTREAM_PFX, None).unwrap();
        assert_eq!(identity.chain.len(), 1);
        assert!(matches!(identity.key, PrivateKeyDer::Pkcs8(_)));
    }

    #[test]
    fn a_wrong_passphrase_fails_the_mac() {
        let error = parse_pfx(UPSTREAM_PFX, Some("wrong")).err().unwrap();
        assert!(error.to_string().contains("mac verify failure"), "{error}");
    }

    const TLS: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../tests/resources/tls/");

    fn fixture(name: &str) -> Vec<u8> {
        std::fs::read(format!("{TLS}{name}")).unwrap()
    }

    fn plain_key() -> Vec<u8> {
        PrivateKeyDer::from_pem_slice(&fixture("client.key")).unwrap().secret_der().to_vec()
    }

    #[test]
    fn reads_an_openssl_3_pfx_with_its_ca() {
        let identity = parse_pfx(&fixture("client-secret.pfx"), Some("secret")).unwrap();
        assert_eq!(identity.key.secret_der(), plain_key());
        assert_eq!(identity.chain.len(), 2);
        assert_eq!(identity.ca.len(), 1);
        let leaf = CertificateDer::from_pem_slice(&fixture("client.crt")).unwrap();
        assert_eq!(identity.chain[0], leaf);
    }

    #[test]
    fn decrypts_an_encrypted_pkcs8_key() {
        let key = decrypt_pem_key(&fixture("client-pkcs8-secret.key"), Some("secret")).unwrap();
        assert_eq!(key.secret_der(), plain_key());
    }

    #[test]
    fn decrypts_a_traditional_openssl_aes_key() {
        let key = decrypt_pem_key(&fixture("client-legacy-secret.key"), Some("secret")).unwrap();
        assert!(matches!(key, PrivateKeyDer::Pkcs1(_)));
        rustls::crypto::aws_lc_rs::default_provider().key_provider.load_private_key(key).unwrap();
    }

    #[test]
    fn a_wrong_passphrase_is_a_bad_decrypt() {
        for name in ["client-pkcs8-secret.key", "client-legacy-secret.key"] {
            let error = decrypt_pem_key(&fixture(name), Some("wrong")).err().unwrap();
            assert!(error.to_string().contains("bad decrypt"), "{name}: {error}");
        }
    }

    #[test]
    fn decrypts_3des_keys_and_pfx() {
        let key = decrypt_pem_key(&fixture("client-3des-secret.key"), Some("secret")).unwrap();
        rustls::crypto::aws_lc_rs::default_provider().key_provider.load_private_key(key).unwrap();
        let key = decrypt_pem_key(&fixture("client-pkcs8-3des-secret.key"), Some("secret")).unwrap();
        assert_eq!(key.secret_der(), plain_key());
        let identity = parse_pfx(&fixture("client-3des-secret.pfx"), Some("secret")).unwrap();
        assert_eq!(identity.key.secret_der(), plain_key());
        assert_eq!(identity.ca.len(), 1);
        for name in ["client-3des-secret.key", "client-pkcs8-3des-secret.key"] {
            let error = decrypt_pem_key(&fixture(name), Some("wrong")).err().unwrap();
            assert!(error.to_string().contains("bad decrypt"), "{name}: {error}");
        }
    }

    #[test]
    fn pkcs12_kdf_matches_the_rfc_7292_vector() {
        // OpenSSL test vector (test/pkcs12_format_test / BouncyCastle): "smeg", ID 1, 1 iteration, SHA-1.
        let key = pkcs12_kdf(
            &digest::SHA1_FOR_LEGACY_USE_ONLY,
            &bmp_password(b"smeg"),
            &[0x0a, 0x58, 0xcf, 0x64, 0x53, 0x0d, 0x82, 0x3f],
            1,
            1,
            24,
        );
        assert_eq!(
            key,
            [
                0x8a, 0xaa, 0xe6, 0x29, 0x7b, 0x6c, 0xb0, 0x46, 0x42, 0xab, 0x5b, 0x07, 0x78, 0x51, 0x28, 0x4e, 0xb7,
                0x12, 0x8f, 0x1a, 0x2a, 0x7f, 0xbc, 0xa3
            ]
        );
    }
}
