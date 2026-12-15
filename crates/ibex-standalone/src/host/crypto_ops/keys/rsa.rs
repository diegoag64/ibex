//! @ref LLP 0019.003#32-binary-data — keep the provider on the standalone
//! side. The key store holds the same DER integers for PEM, JWK and signing.

use super::{Bytes, Key};
use crate::host::{alloc_u8_array, set_prop, throw_io};
use aws_lc_rs::{
    digest,
    encoding::{AsDer, Pkcs8V1Der, PublicKeyX509Der},
    rsa::{self, KeySize, RsaParameters, RsaPssSaltLength, RsaSignaturePadding},
    signature::{KeyPair as _, RsaSignatureEncoding, VerificationAlgorithm},
};
use ibex_value::Value;
use ibex_vm::Vm;
use p256::pkcs8::{PrivateKeyInfo, SubjectPublicKeyInfoRef};
use pkcs1::{RsaPrivateKey, RsaPublicKey, UintRef};
use x509_cert::der::{Decode, Encode};

fn public(key: &rsa::PublicKey) -> Option<Key> {
    let spki: PublicKeyX509Der = key.as_der().ok()?;
    Some(Key {
        curve: "RSA",
        public: key.as_ref().to_vec(),
        spki: spki.as_ref().to_vec(),
        secret: None,
        pkcs8: None,
        sec1: None,
    })
}

pub(super) fn from_spki(bytes: &[u8]) -> Option<Key> {
    // A restricted RSA-PSS key must never become a general-purpose RSA key.
    let info = SubjectPublicKeyInfoRef::from_der(bytes).ok()?;
    if info.algorithm.oid != pkcs1::ALGORITHM_OID {
        return None;
    }
    from_public(info.subject_public_key.as_bytes()?)
}

pub(super) fn from_public(bytes: &[u8]) -> Option<Key> {
    RsaPublicKey::from_der(bytes).ok()?;
    public(&rsa::PublicKey::from_der(bytes).ok()?)
}

pub(super) fn from_pkcs8(bytes: &[u8]) -> Option<Key> {
    let info = PrivateKeyInfo::from_der(bytes).ok()?;
    if info.algorithm.oid != pkcs1::ALGORITHM_OID {
        return None;
    }
    from_private(info.private_key)
}

pub(super) fn from_private(bytes: &[u8]) -> Option<Key> {
    // A two-prime JWK cannot encode additional primes.
    if RsaPrivateKey::from_der(bytes)
        .ok()?
        .other_prime_infos
        .is_some()
    {
        return None;
    }
    let pair = rsa::KeyPair::from_der(bytes).ok()?;
    let mut key = public(pair.public_key())?;
    let pkcs8: Pkcs8V1Der = pair.as_der().ok()?;
    key.pkcs8 = Some(pkcs8.as_ref().to_vec());
    key.secret = Some(bytes.to_vec());
    Some(key)
}

pub(super) fn from_jwk(parts: &[Vec<u8>]) -> Option<Key> {
    let field = |index: usize| UintRef::new(parts.get(index)?).ok();
    let modulus = field(0)?;
    let public_exponent = field(1)?;
    if parts.len() == 2 {
        return from_public(
            &RsaPublicKey {
                modulus,
                public_exponent,
            }
            .to_der()
            .ok()?,
        );
    }
    let key = RsaPrivateKey {
        modulus,
        public_exponent,
        private_exponent: field(2)?,
        prime1: field(3)?,
        prime2: field(4)?,
        exponent1: field(5)?,
        exponent2: field(6)?,
        coefficient: field(7)?,
        other_prime_infos: None,
    };
    from_private(&key.to_der().ok()?)
}

pub(super) fn components(vm: &mut Vm, root: usize, key: &Key) -> Result<(), Value> {
    let pk =
        RsaPublicKey::from_der(&key.public).map_err(|_| throw_io(vm, "Invalid RSA public key"))?;
    let private = key
        .secret
        .as_deref()
        .map(RsaPrivateKey::from_der)
        .transpose()
        .map_err(|_| throw_io(vm, "Invalid RSA private key"))?;
    let mut add = |name, part: UintRef<'_>| {
        let v = alloc_u8_array(vm, part.as_bytes().to_vec())?;
        set_prop(vm, root, name, v)
    };
    add("n", pk.modulus)?;
    add("e", pk.public_exponent)?;
    if let Some(sk) = private {
        add("d", sk.private_exponent)?;
        add("p", sk.prime1)?;
        add("q", sk.prime2)?;
        add("dp", sk.exponent1)?;
        add("dq", sk.exponent2)?;
        add("qi", sk.coefficient)?;
    }
    Ok(())
}

pub(super) fn generate(size: &str) -> Bytes {
    let size = match size {
        "2048" => KeySize::Rsa2048,
        "3072" => KeySize::Rsa3072,
        "4096" => KeySize::Rsa4096,
        "8192" => KeySize::Rsa8192,
        _ => return Err("Unsupported RSA modulus length"),
    };
    let key = rsa::KeyPair::generate(size).map_err(|_| "RSA generation failed")?;
    let der: Pkcs8V1Der = key.as_der().map_err(|_| "RSA encoding failed")?;
    Ok(der.as_ref().to_vec())
}

pub(super) fn signature(
    key: &[u8],
    data: &[u8],
    algorithm: &str,
    salt: Option<i32>,
    signature: Option<&[u8]>,
) -> Bytes {
    let hash = match algorithm {
        "sha224" => &digest::SHA224,
        "sha256" => &digest::SHA256,
        "sha384" => &digest::SHA384,
        "sha512" => &digest::SHA512,
        "sha512-256" => &digest::SHA512_256,
        "sha3-256" => &digest::SHA3_256,
        "sha3-384" => &digest::SHA3_384,
        "sha3-512" => &digest::SHA3_512,
        _ => return Err("Unsupported RSA signature hash"),
    };
    let padding = if salt.is_some() {
        RsaSignaturePadding::PSS
    } else {
        RsaSignaturePadding::PKCS1
    };
    let length = match salt {
        None | Some(-1) => RsaPssSaltLength::Digest,
        Some(-2) => RsaPssSaltLength::Max,
        Some(n) => RsaPssSaltLength::Custom(n.try_into().map_err(|_| "Invalid PSS salt length")?),
    };
    // Both streaming and one-shot requests arrive with an Ibex-computed digest.
    let sum = digest::Digest::import_less_safe(data, hash).map_err(|_| "Invalid RSA digest")?;
    if let Some(sig) = signature {
        let params = RsaParameters::get(padding, hash, KeySize::Rsa2048)
            .ok_or("Unsupported RSA verification parameters")?;
        let valid = |len| {
            params
                .copy_with_pss_salt_length(len)
                .verify_digest_sig(key, &sum, sig)
                .is_ok()
        };
        // Node defaults to maximum salt on sign. JOSE uses digest-length salt.
        let matches = valid(length) || (salt == Some(-2) && valid(RsaPssSaltLength::Digest));
        return Ok(vec![u8::from(matches)]);
    }
    let pair = rsa::KeyPair::from_der(key).map_err(|_| "Invalid RSA key")?;
    let encoding = RsaSignatureEncoding::get(padding, hash)
        .ok_or("Unsupported RSA signature parameters")?
        .copy_with_pss_salt_length(length);
    let mut output = vec![0; pair.public_modulus_len()];
    pair.sign_digest(&encoding, &sum, &mut output)
        .map_err(|_| "RSA signing failed")?;
    Ok(output)
}

fn oaep(hash: &str) -> Result<&'static rsa::OaepAlgorithm, &'static str> {
    match hash {
        "sha1" => Ok(&rsa::OAEP_SHA1_MGF1SHA1),
        "sha256" => Ok(&rsa::OAEP_SHA256_MGF1SHA256),
        "sha384" => Ok(&rsa::OAEP_SHA384_MGF1SHA384),
        "sha512" => Ok(&rsa::OAEP_SHA512_MGF1SHA512),
        _ => Err("Unsupported OAEP hash"),
    }
}

pub(super) fn encrypt(key: &[u8], data: &[u8], hash: &str, label: &[u8]) -> Bytes {
    const ERROR: &str = "RSA encryption failed";
    let key = rsa::PublicEncryptingKey::from_der(key).map_err(|_| ERROR)?;
    let mut output = vec![0; key.key_size_bytes()];
    if hash.is_empty() {
        let pk = rsa::Pkcs1PublicEncryptingKey::new(key).map_err(|_| ERROR)?;
        pk.encrypt(data, &mut output).map_err(|_| ERROR)?;
    } else {
        let pk = rsa::OaepPublicEncryptingKey::new(key).map_err(|_| ERROR)?;
        pk.encrypt(oaep(hash)?, data, &mut output, Some(label))
            .map_err(|_| ERROR)?;
    }
    Ok(output)
}

pub(super) fn decrypt(key: &[u8], data: &[u8], hash: &str, label: &[u8]) -> Bytes {
    const ERROR: &str = "RSA decryption failed";
    let key = rsa::PrivateDecryptingKey::from_pkcs8(key).map_err(|_| ERROR)?;
    let sk = rsa::OaepPrivateDecryptingKey::new(key).map_err(|_| ERROR)?;
    let mut output = vec![0; sk.min_output_size()];
    let len = sk
        .decrypt(oaep(hash)?, data, &mut output, Some(label))
        .map_err(|_| ERROR)?
        .len();
    output.truncate(len);
    Ok(output)
}
