//! @ref LLP 0019.003#32-binary-data — decode one public certificate into
//! ordinary JS data. No native handle survives the constructor or a snapshot.

use crate::host::{
    alloc_str_array, alloc_str_val, alloc_u8_array, extract_bytes, set_prop, throw_io,
};
use ibex_value::{HeapPtr32, Value};
use ibex_vm::{Vm, object::alloc_object_with_proto};
use std::fmt::Write;
use x509_cert::{
    Certificate,
    der::{
        Decode, Encode, Reader,
        asn1::{AnyRef, UintRef},
        pem,
    },
    ext::pkix::{
        AuthorityInfoAccessSyntax, BasicConstraints, ExtendedKeyUsage, SubjectAltName,
        name::GeneralName,
    },
    name::Name,
    time::Time,
};

fn certificate_der(input: Vec<u8>) -> Option<Vec<u8>> {
    if input.first() == Some(&0x30) {
        return Some(input);
    }
    // PEM files often contain an entire chain. Parse the first leaf and
    // leave subsequent certificates out of its raw bytes and fingerprints.
    const END: &[u8] = b"-----END CERTIFICATE-----";
    let end = input.windows(END.len()).position(|w| w == END)? + END.len();
    let (label, bytes) = pem::decode_vec(&input[..end]).ok()?;
    (label == "CERTIFICATE").then_some(bytes)
}

fn distinguished_name(name: &Name) -> String {
    // The certificate's encoded order is the reverse of an RFC 4514 string.
    name.0
        .iter()
        .map(|rdn| {
            rdn.0
                .iter()
                .map(|attr| {
                    let rendered = attr.to_string();
                    if attr.oid.to_string() == "1.2.840.113549.1.9.1"
                        && let Some((_, email)) = rendered.split_once('=')
                    {
                        return format!("emailAddress={email}");
                    }
                    rendered
                })
                .collect::<Vec<_>>()
                .join(" + ")
        })
        .collect::<Vec<_>>()
        .join("\n")
}

// A comma inside a single alternative name must not look like an entry
// separator. Preserve Node's JSON-quoted spelling for special characters.
fn escaped(s: &str) -> String {
    if !s.contains([',', '"', '\\']) && !s.chars().any(char::is_control) {
        return s.to_owned();
    }
    let mut out = String::from("\"");
    for ch in s.chars() {
        match ch {
            '"' | '\\' => {
                out.push('\\');
                out.push(ch);
            }
            ',' | '\0'..='\x1f' | '\x7f' => {
                let _ = write!(out, "\\u{:04x}", ch as u32);
            }
            _ => out.push(ch),
        }
    }
    out.push('"');
    out
}

fn general_name(name: &GeneralName) -> String {
    match name {
        GeneralName::DnsName(s) => format!("DNS:{}", escaped(s.as_str())),
        GeneralName::Rfc822Name(s) => format!("email:{}", escaped(s.as_str())),
        GeneralName::UniformResourceIdentifier(s) => format!("URI:{}", escaped(s.as_str())),
        GeneralName::DirectoryName(dn) => format!("DirName:{}", escaped(&dn.to_string())),
        GeneralName::RegisteredId(oid) => format!("Registered ID:{oid}"),
        GeneralName::IpAddress(data) => {
            let addr = match data.as_bytes() {
                [a, b, c, d] => format!("{a}.{b}.{c}.{d}"),
                v6 if v6.len() == 16 => v6
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| format!("{:X}", u16::from_be_bytes(*p)))
                    .collect::<Vec<_>>()
                    .join(":"),
                bytes => format!("<invalid length={}>", bytes.len()),
            };
            format!("IP Address:{addr}")
        }
        GeneralName::OtherName(_) => "othername:<unsupported>".into(),
        GeneralName::EdiPartyName(_) => "EdiPartyName:<unsupported>".into(),
    }
}

fn date(time: Time) -> String {
    let t = time.to_date_time();
    let months = [
        "Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec",
    ];
    format!(
        "{} {:2} {:02}:{:02}:{:02} {} GMT",
        months[t.month() as usize - 1],
        t.day(),
        t.hour(),
        t.minutes(),
        t.seconds(),
        t.year()
    )
}

// Decode the two public integers without importing a signing key. A
// certificate can have valid metadata but an unsupported or invalid SPKI.
fn rsa_parts(key: &[u8]) -> Option<(&[u8], &[u8])> {
    AnyRef::from_der(key)
        .ok()?
        .sequence(|reader| {
            let modulus: UintRef<'_> = reader.decode()?;
            let exponent: UintRef<'_> = reader.decode()?;
            Ok((modulus.as_bytes(), exponent.as_bytes()))
        })
        .ok()
}

pub(super) fn parse(vm: &mut Vm, input: Value) -> Result<Value, Value> {
    let Some(raw) = certificate_der(extract_bytes(vm, input)?) else {
        return Ok(Value::UNDEFINED);
    };
    let Ok(cert) = Certificate::from_der(&raw) else {
        return Ok(Value::UNDEFINED);
    };
    let tbs = cert.tbs_certificate;
    let obj = alloc_object_with_proto(vm, HeapPtr32::NULL, 14)
        .map_err(|_| throw_io(vm, "Cannot allocate certificate"))?;
    let root = vm.push_root(Value::from_object(obj));
    let result = (|| {
        let mut text = |key: &str, value: String| {
            let string = alloc_str_val(vm, &value)?;
            set_prop(vm, root, key, string)
        };
        text("subject", distinguished_name(&tbs.subject))?;
        text("issuer", distinguished_name(&tbs.issuer))?;
        // DER adds a sign octet to positive integers with a high first bit.
        let serial = tbs.serial_number.to_string();
        text(
            "serialNumber",
            serial
                .strip_prefix("00:")
                .unwrap_or(&serial)
                .replace(':', ""),
        )?;
        text(
            "signatureAlgorithmOid",
            cert.signature_algorithm.oid.to_string(),
        )?;
        let from = tbs.validity.not_before;
        let to = tbs.validity.not_after;
        text("validFrom", date(from))?;
        text("validTo", date(to))?;
        if let Ok(Some((_, names))) = tbs.get::<SubjectAltName>() {
            text(
                "subjectAltName",
                names
                    .0
                    .iter()
                    .map(general_name)
                    .collect::<Vec<_>>()
                    .join(", "),
            )?;
        }
        if let Ok(Some((_, access))) = tbs.get::<AuthorityInfoAccessSyntax>() {
            let lines = access
                .0
                .iter()
                .map(|a| {
                    let oid = a.access_method.to_string();
                    let method = match oid.as_str() {
                        "1.3.6.1.5.5.7.48.1" => "OCSP",
                        "1.3.6.1.5.5.7.48.2" => "CA Issuers",
                        _ => &oid,
                    };
                    format!("{method} - {}", general_name(&a.access_location))
                })
                .collect::<Vec<_>>();
            text("infoAccess", lines.join("\n"))?;
        }
        for (name, time) in [("from", from), ("to", to)] {
            set_prop(
                vm,
                root,
                name,
                Value::from_f64(time.to_unix_duration().as_millis() as f64),
            )?;
        }
        let ca =
            matches!(tbs.get::<BasicConstraints>(), Ok(Some((_, constraints))) if constraints.ca);
        set_prop(vm, root, "ca", Value::from_bool(ca))?;
        if let Ok(Some((_, usage))) = tbs.get::<ExtendedKeyUsage>() {
            let oids = usage.0.iter().map(ToString::to_string).collect::<Vec<_>>();
            let list = alloc_str_array(vm, &oids)?;
            set_prop(vm, root, "keyUsage", list)?;
        }
        let key = &tbs.subject_public_key_info;
        let algorithm = key.algorithm.oid.to_string();
        if matches!(
            algorithm.as_str(),
            "1.2.840.113549.1.1.1" | "1.2.840.113549.1.1.10"
        ) {
            if let Some((modulus, exponent)) = key.subject_public_key.as_bytes().and_then(rsa_parts)
            {
                let n = alloc_u8_array(vm, modulus.to_vec())?;
                set_prop(vm, root, "modulus", n)?;
                let e = alloc_u8_array(vm, exponent.to_vec())?;
                set_prop(vm, root, "exponent", e)?;
            }
            if let Ok(spki) = key.to_der() {
                let public = alloc_u8_array(vm, spki)?;
                set_prop(vm, root, "pubkey", public)?;
            }
        } else if algorithm == "1.2.840.10045.2.1"
            && let Some(point) = key.subject_public_key.as_bytes()
        {
            let public = alloc_u8_array(vm, point.to_vec())?;
            set_prop(vm, root, "pubkey", public)?;
            if let Some(parameters) = &key.algorithm.parameters
                && let Ok(curve) = parameters.decode_as::<x509_cert::der::asn1::ObjectIdentifier>()
            {
                let name = alloc_str_val(vm, &curve.to_string())?;
                set_prop(vm, root, "curve", name)?;
            }
        }
        let bytes = alloc_u8_array(vm, raw)?;
        set_prop(vm, root, "bytes", bytes)?;
        Ok(vm.root_at(root))
    })();
    vm.pop_roots(root);
    result
}
