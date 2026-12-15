//! @ref LLP 0019.003#32-binary-data — parse and validate keys in the
//! provider. The JS owner keeps ordinary bytes, never a native pointer.

use super::{
    GENERATE_KEY, IMPORT_KEY, VERIFY, extract_bytes, fill_os_random, run_or_submit, throw_io,
};
use crate::host::{alloc_str_val, alloc_u8_array, set_prop};
use ed25519_dalek as ed;
use ibex_value::{HeapPtr32, Value};
use ibex_vm::{Vm, coerce::to_string_val, object::alloc_object_with_proto};
use p256::{
    ecdsa::signature::{
        Signer,
        hazmat::{PrehashSigner, PrehashVerifier},
    },
    elliptic_curve::sec1::ToEncodedPoint,
    pkcs8::{
        DecodePrivateKey, DecodePublicKey, EncodePrivateKey, EncodePublicKey, ObjectIdentifier,
    },
};
use x509_cert::{
    Certificate,
    der::{Decode, Encode, pem},
};

const P256: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.2.840.10045.3.1.7");
const P384: ObjectIdentifier = ObjectIdentifier::new_unwrap("1.3.132.0.34");

struct Key {
    curve: &'static str,
    public: Vec<u8>,
    spki: Vec<u8>,
    secret: Option<Vec<u8>>,
    pkcs8: Option<Vec<u8>>,
    sec1: Option<Vec<u8>>,
}

impl Key {
    fn public(curve: &'static str, public: Vec<u8>, spki: impl EncodePublicKey) -> Option<Self> {
        Some(Self {
            curve,
            public,
            spki: spki.to_public_key_der().ok()?.into_vec(),
            secret: None,
            pkcs8: None,
            sec1: None,
        })
    }
    fn p256(pk: p256::PublicKey) -> Option<Self> {
        Self::public("P-256", pk.to_encoded_point(false).as_bytes().to_vec(), pk)
    }
    fn p384(pk: p384::PublicKey) -> Option<Self> {
        Self::public("P-384", pk.to_encoded_point(false).as_bytes().to_vec(), pk)
    }
    fn ed(pk: ed::VerifyingKey) -> Option<Self> {
        Self::public("Ed25519", pk.to_bytes().to_vec(), pk)
    }
    fn ec_private(
        mut self,
        oid: ObjectIdentifier,
        raw: &[u8],
        sk: impl EncodePrivateKey,
    ) -> Option<Self> {
        // SEC1 needs the curve identifier when exported on its own.
        let sec1 = sec1::EcPrivateKey {
            private_key: raw,
            parameters: Some(sec1::EcParameters::NamedCurve(oid)),
            public_key: Some(&self.public),
        };
        self.sec1 = Some(sec1.to_der().ok()?);
        self.pkcs8 = Some(sk.to_pkcs8_der().ok()?.as_bytes().to_vec());
        self.secret = Some(raw.to_vec());
        Some(self)
    }
    fn private256(sk: p256::SecretKey) -> Option<Self> {
        Self::p256(sk.public_key())?.ec_private(P256, &sk.to_bytes(), sk)
    }
    fn private384(sk: p384::SecretKey) -> Option<Self> {
        Self::p384(sk.public_key())?.ec_private(P384, &sk.to_bytes(), sk)
    }
    fn private_ed(sk: ed::SigningKey) -> Option<Self> {
        let mut key = Self::ed(sk.verifying_key())?;
        // Match Node's PKCS#8 v1 representation without an optional public key.
        let pair = ed::pkcs8::KeypairBytes {
            secret_key: sk.to_bytes(),
            public_key: None,
        };
        key.pkcs8 = Some(pair.to_pkcs8_der().ok()?.as_bytes().to_vec());
        key.secret = Some(sk.to_bytes().to_vec());
        Some(key)
    }

    fn decode(format: &str, bytes: &[u8]) -> Option<Self> {
        match format {
            "pem" => {
                let (label, der) = pem::decode_vec(bytes).ok()?;
                let kind = match label {
                    "PRIVATE KEY" => "pkcs8",
                    "PUBLIC KEY" => "spki",
                    "EC PRIVATE KEY" => "sec1",
                    "CERTIFICATE" => "certificate",
                    _ => return None,
                };
                Self::decode(kind, &der)
            }
            "certificate" => {
                let cert = Certificate::from_der(bytes).ok()?;
                Self::decode(
                    "spki",
                    &cert.tbs_certificate.subject_public_key_info.to_der().ok()?,
                )
            }
            "spki" => {
                if let Ok(pk) = p256::PublicKey::from_public_key_der(bytes) {
                    Self::p256(pk)
                } else if let Ok(pk) = p384::PublicKey::from_public_key_der(bytes) {
                    Self::p384(pk)
                } else {
                    Self::ed(ed::VerifyingKey::from_public_key_der(bytes).ok()?)
                }
            }
            "pkcs8" => {
                if let Ok(sk) = p256::SecretKey::from_pkcs8_der(bytes) {
                    Self::private256(sk)
                } else if let Ok(sk) = p384::SecretKey::from_pkcs8_der(bytes) {
                    Self::private384(sk)
                } else {
                    Self::private_ed(ed::SigningKey::from_pkcs8_der(bytes).ok()?)
                }
            }
            "sec1" => match sec1::EcPrivateKey::from_der(bytes)
                .ok()?
                .parameters?
                .named_curve()?
            {
                P256 => Self::private256(p256::SecretKey::from_sec1_der(bytes).ok()?),
                P384 => Self::private384(p384::SecretKey::from_sec1_der(bytes).ok()?),
                _ => None,
            },
            "P-256" => Self::p256(p256::PublicKey::from_sec1_bytes(bytes).ok()?),
            "P-384" => Self::p384(p384::PublicKey::from_sec1_bytes(bytes).ok()?),
            "Ed25519" => Self::ed(ed::VerifyingKey::from_bytes(bytes.try_into().ok()?).ok()?),
            "private-P-256" if bytes.len() == 32 => {
                Self::private256(p256::SecretKey::from_slice(bytes).ok()?)
            }
            "private-P-384" if bytes.len() == 48 => {
                Self::private384(p384::SecretKey::from_slice(bytes).ok()?)
            }
            "private-Ed25519" => Self::private_ed(ed::SigningKey::try_from(bytes).ok()?),
            _ => None,
        }
    }

    fn into_js(self, vm: &mut Vm) -> Result<Value, Value> {
        let obj = alloc_object_with_proto(vm, HeapPtr32::NULL, 6)
            .map_err(|_| throw_io(vm, "Cannot allocate key"))?;
        let root = vm.push_root(Value::from_object(obj));
        let result = (|| {
            let curve = alloc_str_val(vm, self.curve)?;
            set_prop(vm, root, "curve", curve)?;
            for (field, value) in [
                ("public", Some(self.public)),
                ("spki", Some(self.spki)),
                ("secret", self.secret),
                ("pkcs8", self.pkcs8),
                ("sec1", self.sec1),
            ] {
                if let Some(bytes) = value {
                    let view = alloc_u8_array(vm, bytes)?;
                    set_prop(vm, root, field, view)?;
                }
            }
            Ok(vm.root_at(root))
        })();
        vm.pop_roots(root);
        result
    }
}

type Bytes = Result<Vec<u8>, &'static str>;

fn generate(curve: &str) -> Bytes {
    let len = match curve {
        "P-256" | "Ed25519" => 32,
        "P-384" => 48,
        _ => return Err("Unsupported curve"),
    };
    let format = format!("private-{curve}");
    let mut seed = vec![0; len];
    // A uniform EC scalar must be in the provider's accepted range.
    for _ in 0..32 {
        fill_os_random(&mut seed).map_err(|_| "Cannot obtain random bytes")?;
        if let Some(bytes) = Key::decode(&format, &seed).and_then(|k| k.pkcs8) {
            return Ok(bytes);
        }
    }
    Err("Key generation failed")
}

fn sign(curve: &str, key: &[u8], data: &[u8], p1363: bool) -> Bytes {
    const BAD: &str = "Invalid signing key";
    const FAILED: &str = "Signature failed";
    match curve {
        "P-256" => {
            let sk = p256::ecdsa::SigningKey::from_slice(key).map_err(|_| BAD)?;
            let sig: p256::ecdsa::Signature = sk.sign_prehash(data).map_err(|_| FAILED)?;
            Ok(if p1363 {
                sig.to_vec()
            } else {
                sig.to_der().as_bytes().to_vec()
            })
        }
        "P-384" => {
            let sk = p384::ecdsa::SigningKey::from_slice(key).map_err(|_| BAD)?;
            let sig: p384::ecdsa::Signature = sk.sign_prehash(data).map_err(|_| FAILED)?;
            Ok(if p1363 {
                sig.to_vec()
            } else {
                sig.to_der().as_bytes().to_vec()
            })
        }
        "Ed25519" => {
            let sk = ed::SigningKey::try_from(key).map_err(|_| BAD)?;
            Ok(sk.sign(data).to_bytes().to_vec())
        }
        _ => Err(BAD),
    }
}

fn verify(curve: &str, key: &[u8], data: &[u8], signature: &[u8], p1363: bool) -> Option<()> {
    match curve {
        "P-256" => {
            use p256::ecdsa::{Signature, VerifyingKey};
            let pk = VerifyingKey::from_sec1_bytes(key).ok()?;
            let sig = if p1363 {
                Signature::from_slice(signature)
            } else {
                Signature::from_der(signature)
            }
            .ok()?;
            pk.verify_prehash(data, &sig).ok()
        }
        "P-384" => {
            use p384::ecdsa::{Signature, VerifyingKey};
            let pk = VerifyingKey::from_sec1_bytes(key).ok()?;
            let sig = if p1363 {
                Signature::from_slice(signature)
            } else {
                Signature::from_der(signature)
            }
            .ok()?;
            pk.verify_prehash(data, &sig).ok()
        }
        "Ed25519" => {
            let pk = ed::VerifyingKey::from_bytes(key.try_into().ok()?).ok()?;
            pk.verify_strict(data, &ed::Signature::from_slice(signature).ok()?)
                .ok()
        }
        _ => None,
    }
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    let arg = |index: usize| args.get(index).copied().unwrap_or(Value::UNDEFINED);
    let kind = to_string_val(vm, arg(0))?;
    if op == GENERATE_KEY {
        return run_or_submit(vm, args.get(1).copied(), move || generate(&kind));
    }
    let key = extract_bytes(vm, arg(1))?;
    if op == IMPORT_KEY {
        return match Key::decode(&kind, &key) {
            Some(key) => key.into_js(vm),
            None => Ok(Value::UNDEFINED),
        };
    }
    // A streaming operation has already consumed the message into a
    // digest. One-shot calls can hash on the worker. Ed25519 takes the
    // original message and has no external digest.
    let data = extract_bytes(vm, arg(2))?;
    let algorithm = to_string_val(vm, arg(3))?;
    let p1363 = arg(4).as_bool() == Some(true);
    let signature = if op == VERIFY {
        Some(extract_bytes(vm, arg(5))?)
    } else {
        None
    };
    let callback = args.get(if op == VERIFY { 6 } else { 5 }).copied();
    run_or_submit(vm, callback, move || {
        let digest;
        let message = if kind == "Ed25519" || algorithm.is_empty() {
            &data[..]
        } else {
            let alg = super::fixed_algorithm(&algorithm).ok_or("Invalid digest")?;
            let Some(super::Engine::Fixed(mut hash)) = (alg.start)(None) else {
                return Err("Invalid digest");
            };
            hash.update(&data);
            digest = hash.finalize();
            &digest[..]
        };
        match signature {
            Some(bytes) => Ok(vec![u8::from(
                verify(&kind, &key, message, &bytes, p1363).is_some(),
            )]),
            None => sign(&kind, &key, message, p1363),
        }
    })
}
