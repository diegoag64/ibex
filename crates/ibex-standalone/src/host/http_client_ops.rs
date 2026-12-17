//! @ref LLP 0019.003#52-http-client — parse wire headers without decoding body bytes.
use super::{alloc_str_array, alloc_str_val, extract_bytes, set_prop, throw_io};
use httparse::{Error, Header, Status};
use ibex_value::Value;
use ibex_vm::Vm;

pub(super) const PARSE_HEAD: u16 = 89;
const MAX_FIELDS: usize = 4096;

#[derive(Clone, Copy)]
pub struct HeaderLimits {
    pub(super) count: usize,
    pub(super) size: usize,
}

impl Default for HeaderLimits {
    fn default() -> Self {
        Self::new(1000, 16384)
    }
}

impl HeaderLimits {
    pub(super) fn new(count: usize, size: usize) -> Self {
        // A zero application limit still leaves a bound on parser storage.
        Self {
            count: if count == 0 {
                MAX_FIELDS
            } else {
                count.min(MAX_FIELDS)
            },
            size,
        }
    }
}

#[derive(Default)]
enum Part {
    #[default]
    Method,
    Target,
    Protocol,
    Status,
    LineEnd,
    Name,
    Leading,
    Value,
    End,
}

// @ref LLP 0019.003#5-http-server — Node charges the target or reason,
// names and values at token boundaries, including a partial token at
// the end of a read. The transport parser still owns framing.
#[derive(Default)]
pub(super) struct HeadBudget {
    part: Part,
    fields: usize,
    size: usize,
}

impl HeadBudget {
    pub(super) fn complete(&self) -> bool {
        matches!(self.part, Part::End)
    }

    pub(super) fn charge(&mut self, bytes: &[u8], limits: HeaderLimits) -> Option<usize> {
        use Part::*;
        for (i, &b) in bytes.iter().enumerate() {
            match self.part {
                Method if b == b' ' => self.part = Target,
                Target if b == b' ' => {
                    if self.size >= limits.size {
                        return Some(i);
                    }
                    if self.size != 0 {
                        self.part = LineEnd;
                    }
                }
                Protocol if b == b' ' => self.part = Status,
                Status if b == b' ' => self.part = Value,
                Status if b == b'\r' => self.part = LineEnd,
                LineEnd if b == b'\n' => self.part = Name,
                Name if b == b':' => {
                    self.fields += 1;
                    if self.fields > limits.count || self.size >= limits.size {
                        return Some(i + 1);
                    }
                    self.part = Leading;
                }
                Name if matches!(b, b'\r' | b'\n') => self.part = End,
                Leading if matches!(b, b' ' | b'\t') => {}
                Leading | Value if matches!(b, b'\r' | b'\n') => {
                    if self.size >= limits.size {
                        return Some(i + 1);
                    }
                    self.part = if b == b'\r' { LineEnd } else { Name };
                }
                Leading | Value => {
                    self.part = Value;
                    self.size += 1;
                }
                Target | Name => self.size += 1,
                End => break,
                Method | Protocol | Status | LineEnd => {}
            }
        }
        (self.size >= limits.size).then_some(bytes.len())
    }
}

fn parse_error(err: Error) -> &'static str {
    match err {
        Error::TooManyHeaders => "HPE_HEADER_OVERFLOW",
        Error::Status => "HPE_INVALID_STATUS",
        Error::Version => "HPE_INVALID_CONSTANT",
        Error::NewLine => "HPE_LF_EXPECTED",
        _ => "HPE_INVALID_HEADER_TOKEN",
    }
}

// Return consumed bytes, version, status/reason or method/target, then name/value pairs.
// Preserve case, ordering and duplicate fields for IncomingMessage.rawHeaders.
fn parse(
    input: &[u8],
    trailers: bool,
    limit: usize,
    request: bool,
) -> Result<Option<Vec<String>>, &'static str> {
    let partial = || {
        if input.len() >= limit {
            Err("HPE_HEADER_OVERFLOW")
        } else {
            Ok(None)
        }
    };
    let bytes = &input[..input.len().min(limit)];
    // @ref LLP 0019.003#52-http-client — Node accepts an explicit HTTP/0.9
    // status line. Parse its fields with the same limits and grammar as 1.0.
    // Only the version token changes, so the consumed byte count is exact.
    const LEGACY: &[u8] = b"HTTP/0.9 ";
    if !request && !trailers && bytes.len() < LEGACY.len() && LEGACY.starts_with(bytes) {
        return partial();
    }
    let legacy = !request && !trailers && bytes.starts_with(LEGACY);
    let mut normalized;
    let bytes = if legacy {
        normalized = bytes.to_vec();
        normalized[5..8].copy_from_slice(b"1.0");
        &normalized[..]
    } else {
        bytes
    };
    let mut slots = vec![httparse::EMPTY_HEADER; (bytes.len() / 4 + 1).min(MAX_FIELDS)];
    let (size, minor, code, reason, headers): (_, _, _, _, &[Header]) = if trailers {
        match httparse::parse_headers(bytes, &mut slots).map_err(parse_error)? {
            Status::Partial => return partial(),
            Status::Complete((size, headers)) => (size, 0, String::new(), "", headers),
        }
    } else if request {
        let mut req = httparse::Request::new(&mut slots);
        let Status::Complete(size) = req.parse(bytes).map_err(parse_error)? else {
            return partial();
        };
        (
            size,
            req.version.unwrap(),
            req.method.unwrap().to_owned(),
            req.path.unwrap(),
            req.headers,
        )
    } else {
        let mut res = httparse::Response::new(&mut slots);
        let Status::Complete(size) = res.parse(bytes).map_err(parse_error)? else {
            return partial();
        };
        (
            size,
            res.version.unwrap(),
            res.code.unwrap().to_string(),
            res.reason.unwrap_or(""),
            res.headers,
        )
    };
    // httparse also accepts bare line feeds. The default client requires CRLF.
    if bytes[..size]
        .iter()
        .enumerate()
        .any(|(i, &byte)| byte == b'\n' && (i == 0 || bytes[i - 1] != b'\r'))
    {
        return Err("HPE_CR_EXPECTED");
    }
    let mut fields = vec![
        size.to_string(),
        if legacy {
            "0.9".to_owned()
        } else {
            format!("1.{minor}")
        },
        code,
        reason.to_owned(),
    ];
    let mut length = false;
    let mut transfer = false;
    for field in headers {
        if field.name.eq_ignore_ascii_case("content-length") {
            if trailers || length || transfer {
                return Err("HPE_UNEXPECTED_CONTENT_LENGTH");
            }
            if field.value.is_empty() || !field.value.iter().all(u8::is_ascii_digit) {
                return Err("HPE_INVALID_CONTENT_LENGTH");
            }
            length = true;
        }
        if field.name.eq_ignore_ascii_case("transfer-encoding") {
            if trailers || length {
                return Err("HPE_UNEXPECTED_CONTENT_LENGTH");
            }
            transfer = true;
        }
        fields.push(field.name.to_owned());
        fields.push(field.value.iter().copied().map(char::from).collect());
    }
    Ok(Some(fields))
}

pub(super) fn parse_head(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    let bytes = extract_bytes(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
    let trailers = args.get(1).and_then(|v| v.as_bool()).unwrap_or(false);
    let limit = args
        .get(2)
        .and_then(|v| v.as_f64())
        .unwrap_or(16384.0)
        .clamp(1., 1048576.) as usize;
    let request = args.get(3).and_then(|v| v.as_bool()).unwrap_or(false);
    // @ref LLP 0019.003#52-http-client — delimiters consume buffer space
    // but never count against the application's limit. Bound both.
    let wire_limit = (limit + 32 * 1024).min(1048576);
    let count = args.get(4).and_then(|v| v.as_f64()).unwrap_or(0.0) as usize;
    let mut budget = HeadBudget {
        part: if trailers {
            Part::Name
        } else if request {
            Part::Method
        } else {
            Part::Protocol
        },
        ..Default::default()
    };
    let overflow = if bytes.len() >= limit || count != 0 {
        budget.charge(
            &bytes[..bytes.len().min(wire_limit)],
            HeaderLimits::new(count, limit),
        )
    } else {
        None
    };
    let result = if overflow.is_some() {
        Err("HPE_HEADER_OVERFLOW")
    } else {
        parse(&bytes, trailers, wire_limit, request)
    };
    match result {
        Ok(Some(fields)) => alloc_str_array(vm, &fields),
        Ok(None) => Ok(Value::NULL),
        Err(code) => {
            let reason = if code == "HPE_HEADER_OVERFLOW" {
                "Header overflow"
            } else {
                code
            };
            let err = throw_io(vm, &format!("Parse Error: {reason}"));
            let root = vm.push_root(err);
            if reason != code {
                let parsed = overflow.unwrap_or(bytes.len().min(wire_limit));
                let _ = set_prop(vm, root, "bytesParsed", Value::from_f64(parsed as f64));
                if let Ok(s) = alloc_str_val(vm, reason) {
                    let _ = set_prop(vm, root, "reason", s);
                }
            }
            if let Ok(s) = alloc_str_val(vm, code) {
                let _ = set_prop(vm, root, "code", s);
            }
            let out = vm.root_at(root);
            vm.pop_roots(root);
            Err(out)
        }
    }
}
