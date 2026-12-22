//! Native `.text` symbol measurement and RFC 8259 JSON parser (split from `select.rs`).

use crate::select::MeasuredObjectText;
use crate::{CompileAotOptions, EmitOptions, compile_c_to_object, emit_c_module_with_options};
use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

/// Compile `ibc_bytes` with `emit_opts` to a temporary `.o` object file and extract exact
/// per-function `.text` symbol sizes via `nm -S --radix=d`, `llvm-nm`, or `objdump`.
pub fn measure_aot_object_text(
    ibc_bytes: &[u8],
    compile_opts: &CompileAotOptions,
    emit_opts: &EmitOptions,
) -> Result<MeasuredObjectText, String> {
    let (measured, _obj) = measure_aot_object_text_and_bytes(ibc_bytes, compile_opts, emit_opts)?;
    Ok(measured)
}

/// Like [`measure_aot_object_text`], also returning the compiled `.o` bytes so standalone builds
/// can link the final packed object directly without recompiling (`LLP 0026.000` §2.3).
/// Uses the hardened content-addressed cache (`TrustedCacheDir`) when `!compile_opts.no_cache` so
/// warm `--aot-select` builds skip redundant Clang invocations completely.
pub(crate) fn measure_aot_object_text_and_bytes(
    ibc_bytes: &[u8],
    compile_opts: &CompileAotOptions,
    emit_opts: &EmitOptions,
) -> Result<(MeasuredObjectText, Vec<u8>), String> {
    let c_src = emit_c_module_with_options(ibc_bytes, emit_opts)?;
    let cc = compile_opts.cc.as_deref().unwrap_or("clang");
    let flags = aot_object_cache_flags(compile_opts);
    let cache = if compile_opts.no_cache {
        None
    } else {
        crate::leaf_cache::TrustedCacheDir::open(false)
    };
    let key_opt = cache.as_ref().and_then(|_| {
        crate::leaf_cache::tier_b_object_key(cc, &flags, compile_opts.target_cpu.as_deref(), &c_src)
            .map(|k| (k, format!("m_{}.bin", crate::leaf_cache::hex_encode(&k))))
    });
    if let (Some(cdir), Some((key, entry_name))) = (&cache, &key_opt)
        && let Some(payload) = cdir.read_envelope(entry_name, key)
        && let Some((measured, obj_bytes)) = decode_measured_obj_payload(&payload)
    {
        return Ok((measured, obj_bytes));
    }

    let (obj_path, _guard) = compile_c_to_object(&c_src, crate::fnv1a64(ibc_bytes), compile_opts)?;
    let measured = measure_object_symbols(&obj_path, &emit_opts.symbol_prefix)?;
    let obj_bytes = std::fs::read(&obj_path)
        .map_err(|e| format!("failed to read compiled AOT object {}: {e}", obj_path.display()))?;
    if let (Some(cdir), Some((key, entry_name))) = (&cache, &key_opt) {
        let payload = encode_measured_obj_payload(&measured, &obj_bytes);
        cdir.write_envelope(entry_name, key, &payload);
    }
    Ok((measured, obj_bytes))
}

fn aot_object_cache_flags(opts: &CompileAotOptions) -> Vec<String> {
    let mut flags = vec![
        "aot-obj-v2".to_owned(),
        "-std=gnu11".to_owned(),
        if opts.ubsan {
            "-O0"
        } else if opts.optimize_size {
            "-Os"
        } else {
            "-O2"
        }
        .to_owned(),
    ];
    if opts.ubsan {
        flags.push("-fsanitize=undefined".to_owned());
    }
    if let Some(ref cpu) = opts.target_cpu {
        flags.push(format!("cpu={cpu}"));
    }
    flags
}

fn encode_measured_obj_payload(m: &MeasuredObjectText, obj_bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(24 + m.fn_sizes.len() * 12 + obj_bytes.len());
    out.extend_from_slice(&m.other_text_bytes.to_le_bytes());
    out.extend_from_slice(&m.total_text_bytes.to_le_bytes());
    out.extend_from_slice(&(m.fn_sizes.len() as u32).to_le_bytes());
    for (&fid, &sz) in &m.fn_sizes {
        out.extend_from_slice(&fid.to_le_bytes());
        out.extend_from_slice(&sz.to_le_bytes());
    }
    out.extend_from_slice(&(obj_bytes.len() as u32).to_le_bytes());
    out.extend_from_slice(obj_bytes);
    out
}

fn decode_measured_obj_payload(mut s: &[u8]) -> Option<(MeasuredObjectText, Vec<u8>)> {
    if s.len() < 20 {
        return None;
    }
    let other_text_bytes = u64::from_le_bytes(s[0..8].try_into().ok()?);
    let total_text_bytes = u64::from_le_bytes(s[8..16].try_into().ok()?);
    let count = u32::from_le_bytes(s[16..20].try_into().ok()?) as usize;
    s = &s[20..];
    if count > 131_072 || s.len() < count * 12 + 4 {
        return None;
    }
    let mut fn_sizes = BTreeMap::new();
    for _ in 0..count {
        let fid = u32::from_le_bytes(s[0..4].try_into().ok()?);
        let sz = u64::from_le_bytes(s[4..12].try_into().ok()?);
        fn_sizes.insert(fid, sz);
        s = &s[12..];
    }
    let obj_len = u32::from_le_bytes(s[0..4].try_into().ok()?) as usize;
    s = &s[4..];
    if s.len() != obj_len || obj_len == 0 {
        return None;
    }
    Some((
        MeasuredObjectText {
            fn_sizes,
            other_text_bytes,
            total_text_bytes,
        },
        s.to_vec(),
    ))
}

fn try_nm_sizes(cmd: &str, args: &[&str], obj_path: &Path) -> Result<String, String> {
    let out = Command::new(cmd)
        .args(args)
        .arg(obj_path)
        .output()
        .map_err(|e| format!("{cmd}: {e}"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        return Err(format!("{cmd} exited {}: {}", out.status, stderr.trim()));
    }
    Ok(String::from_utf8_lossy(&out.stdout).into_owned())
}

/// The function a text symbol belongs to: its runtime entry, register entry or body.
fn symbol_fn_id(name: &str, symbol_prefix: &str) -> Option<u32> {
    let id = name.strip_prefix(symbol_prefix)?.strip_prefix("_fn_")?;
    id.strip_suffix("_reg").or_else(|| id.strip_suffix("_run")).unwrap_or(id).parse().ok()
}

fn parse_nm_text_symbols(stdout: &str, symbol_prefix: &str) -> MeasuredObjectText {
    let mut fn_sizes = BTreeMap::new();
    let mut other_text_bytes = 0u64;
    let mut total_text_bytes = 0u64;

    for line in stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        // Format: <addr> <size_dec> <type> <name>
        if parts.len() < 4 {
            continue;
        }
        let sym_type = parts[2];
        if sym_type != "t" && sym_type != "T" {
            continue;
        }
        let Ok(size) = parts[1].parse::<u64>() else {
            continue;
        };
        let raw_name = parts[3];
        let name = raw_name.strip_prefix('_').unwrap_or(raw_name);
        total_text_bytes = total_text_bytes.saturating_add(size);
        if let Some(id) = symbol_fn_id(raw_name, symbol_prefix).or_else(|| symbol_fn_id(name, symbol_prefix)) {
            *fn_sizes.entry(id).or_insert(0) += size;
        } else {
            other_text_bytes = other_text_bytes.saturating_add(size);
        }
    }

    MeasuredObjectText {
        fn_sizes,
        other_text_bytes,
        total_text_bytes,
    }
}

fn parse_objdump_text_symbols(stdout: &str, symbol_prefix: &str) -> MeasuredObjectText {
    let mut fn_sizes = BTreeMap::new();
    let mut other_text_bytes = 0u64;
    let mut total_text_bytes = 0u64;

    for line in stdout.lines() {
        // GNU/LLVM `objdump -t`: `<addr> <flags...> <section> <hex_size> <name>`
        if !line.contains(".text") && !line.contains("__text") {
            continue;
        }
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 5 {
            continue;
        }
        let raw_name = parts[parts.len() - 1];
        let size_hex = parts[parts.len() - 2];
        let Ok(size) = u64::from_str_radix(size_hex, 16) else {
            continue;
        };
        if size == 0 {
            continue;
        }
        let name = raw_name.strip_prefix('_').unwrap_or(raw_name);
        total_text_bytes = total_text_bytes.saturating_add(size);
        if let Some(id) = symbol_fn_id(raw_name, symbol_prefix).or_else(|| symbol_fn_id(name, symbol_prefix)) {
            *fn_sizes.entry(id).or_insert(0) += size;
        } else {
            other_text_bytes = other_text_bytes.saturating_add(size);
        }
    }

    MeasuredObjectText {
        fn_sizes,
        other_text_bytes,
        total_text_bytes,
    }
}

fn parse_macho_text_section_bytes(size_stdout: &str) -> Option<u64> {
    for line in size_stdout.lines() {
        if line.contains("__text")
            && let Some((_, rhs)) = line.split_once(':')
            && let Some(tok) = rhs.split_whitespace().next()
            && let Ok(n) = tok.parse::<u64>()
        {
            return Some(n);
        }
    }
    None
}

fn parse_nm_macho_deltas(
    nm_stdout: &str,
    text_section_bytes: u64,
    symbol_prefix: &str,
) -> MeasuredObjectText {
    let mut syms: Vec<(u64, &str)> = Vec::new();
    for line in nm_stdout.lines() {
        let parts: Vec<&str> = line.split_whitespace().collect();
        if parts.len() < 3 {
            continue;
        }
        let kind = parts[1];
        if kind != "t" && kind != "T" {
            continue;
        }
        let raw_name = parts[2];
        if raw_name.starts_with("ltmp") || raw_name.starts_with("L") {
            continue;
        }
        let Ok(addr) = parts[0].parse::<u64>() else {
            continue;
        };
        if addr < text_section_bytes {
            syms.push((addr, raw_name));
        }
    }
    syms.sort_by_key(|(addr, _)| *addr);
    let mut fn_sizes = BTreeMap::new();
    let mut other_text_bytes = 0u64;
    let mut total_text_bytes = 0u64;
    for i in 0..syms.len() {
        let (addr, raw_name) = syms[i];
        let next_addr = syms
            .get(i + 1)
            .map(|(a, _)| *a)
            .unwrap_or(text_section_bytes);
        let size = next_addr.saturating_sub(addr);
        if size == 0 {
            continue;
        }
        let name = raw_name.strip_prefix('_').unwrap_or(raw_name);
        total_text_bytes = total_text_bytes.saturating_add(size);
        if let Some(id) = symbol_fn_id(raw_name, symbol_prefix).or_else(|| symbol_fn_id(name, symbol_prefix)) {
            *fn_sizes.entry(id).or_insert(0) += size;
        } else {
            other_text_bytes = other_text_bytes.saturating_add(size);
        }
    }
    MeasuredObjectText {
        fn_sizes,
        other_text_bytes,
        total_text_bytes,
    }
}

/// Parse `.text` symbol sizes from an already-compiled ELF/Mach-O object file.
/// Falls back cleanly across `nm`, `llvm-nm`, `xcrun llvm-nm`, Mach-O `nm -n` + `size -m`, and `objdump -t`.
pub(crate) fn measure_object_symbols(
    obj_path: &Path,
    symbol_prefix: &str,
) -> Result<MeasuredObjectText, String> {
    let mut errors = Vec::new();
    for (cmd, args) in [
        ("nm", &["-S", "--radix=d"][..]),
        ("llvm-nm", &["-S", "--radix=d"][..]),
        ("xcrun", &["llvm-nm", "-S", "--radix=d"][..]),
    ] {
        match try_nm_sizes(cmd, args, obj_path) {
            Ok(stdout) => {
                let measured = parse_nm_text_symbols(&stdout, symbol_prefix);
                if measured.total_text_bytes > 0 {
                    return Ok(measured);
                }
                errors.push(format!("{cmd} reported 0 text bytes (likely Mach-O)"));
            }
            Err(e) => errors.push(e),
        }
    }
    // Mach-O object files have no per-symbol size field; derive sizes from sorted symbol
    // addresses bounded by the `(__TEXT, __text)` section size from `size -m`.
    if let (Ok(nm_out), Ok(size_out)) = (
        try_nm_sizes("nm", &["-n", "--radix=d"], obj_path),
        try_nm_sizes("size", &["-m"], obj_path),
    ) && let Some(text_bytes) = parse_macho_text_section_bytes(&size_out)
    {
        let measured = parse_nm_macho_deltas(&nm_out, text_bytes, symbol_prefix);
        if measured.total_text_bytes > 0 {
            return Ok(measured);
        }
    }
    for (cmd, args) in [
        ("objdump", &["-t"][..]),
        ("llvm-objdump", &["-t"][..]),
    ] {
        match try_nm_sizes(cmd, args, obj_path) {
            Ok(stdout) => {
                let measured = parse_objdump_text_symbols(&stdout, symbol_prefix);
                if measured.total_text_bytes > 0 {
                    return Ok(measured);
                }
                errors.push(format!("{cmd} reported 0 text bytes"));
            }
            Err(e) => errors.push(e),
        }
    }
    Err(format!(
        "failed to measure .text symbols on {} (tried nm, llvm-nm, xcrun llvm-nm, size -m, objdump): {}",
        obj_path.display(),
        errors.join("; ")
    ))
}


// ============================================================================

#[derive(Clone, Debug)]
pub(crate) enum JsonVal {
    Null,
    Bool,
    Num(f64),
    Str(String),
    Array(Vec<JsonVal>),
    Object(BTreeMap<String, JsonVal>),
}

impl JsonVal {
    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Self::Str(s) => Some(s),
            _ => None,
        }
    }

    pub(crate) fn as_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) if n.is_finite() && *n >= 0.0 => Some(*n as u64),
            _ => None,
        }
    }

    pub(crate) fn as_exact_u64(&self) -> Option<u64> {
        match self {
            Self::Num(n) if n.is_finite() && *n >= 0.0 && n.fract() == 0.0 => Some(*n as u64),
            _ => None,
        }
    }

    pub(crate) fn as_exact_i64(&self) -> Option<i64> {
        match self {
            Self::Num(n) if n.is_finite() && n.fract() == 0.0 => Some(*n as i64),
            _ => None,
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

pub(crate) fn parse_json(src: &str) -> Result<JsonVal, String> {
    let mut p = JsonParser {
        bytes: src.as_bytes(),
        pos: 0,
    };
    let v = p.parse_value()?;
    p.skip_ws();
    if p.pos != p.bytes.len() {
        return Err(format!("unexpected trailing bytes at offset {}", p.pos));
    }
    Ok(v)
}

impl JsonParser<'_> {
    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() {
            match self.bytes[self.pos] {
                b' ' | b'\t' | b'\r' | b'\n' => self.pos += 1,
                _ => break,
            }
        }
    }

    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.pos).copied()
    }

    fn parse_value(&mut self) -> Result<JsonVal, String> {
        self.skip_ws();
        match self.peek() {
            Some(b'{') => self.parse_object(),
            Some(b'[') => self.parse_array(),
            Some(b'"') => self.parse_string().map(JsonVal::Str),
            Some(b't') => {
                self.expect_lit(b"true")?;
                Ok(JsonVal::Bool)
            }
            Some(b'f') => {
                self.expect_lit(b"false")?;
                Ok(JsonVal::Bool)
            }
            Some(b'n') => {
                self.expect_lit(b"null")?;
                Ok(JsonVal::Null)
            }
            Some(b'-' | b'0'..=b'9') => self.parse_number(),
            Some(b) => Err(format!("unexpected byte '{}' at offset {}", b as char, self.pos)),
            None => Err("unexpected end of JSON input".to_owned()),
        }
    }

    fn expect_lit(&mut self, lit: &[u8]) -> Result<(), String> {
        if self.bytes.get(self.pos..self.pos + lit.len()) == Some(lit) {
            self.pos += lit.len();
            Ok(())
        } else {
            Err(format!("expected literal at offset {}", self.pos))
        }
    }

    fn parse_object(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '{'
        let mut map = BTreeMap::new();
        self.skip_ws();
        if self.peek() == Some(b'}') {
            self.pos += 1;
            return Ok(JsonVal::Object(map));
        }
        loop {
            self.skip_ws();
            if self.peek() != Some(b'"') {
                return Err(format!("expected object key string at offset {}", self.pos));
            }
            let key = self.parse_string()?;
            self.skip_ws();
            if self.peek() != Some(b':') {
                return Err(format!("expected ':' at offset {}", self.pos));
            }
            self.pos += 1;
            let val = self.parse_value()?;
            map.insert(key, val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b'}') => {
                    self.pos += 1;
                    return Ok(JsonVal::Object(map));
                }
                _ => return Err(format!("expected ',' or '}}' at offset {}", self.pos)),
            }
        }
    }

    fn parse_array(&mut self) -> Result<JsonVal, String> {
        self.pos += 1; // '['
        let mut arr = Vec::new();
        self.skip_ws();
        if self.peek() == Some(b']') {
            self.pos += 1;
            return Ok(JsonVal::Array(arr));
        }
        loop {
            let val = self.parse_value()?;
            arr.push(val);
            self.skip_ws();
            match self.peek() {
                Some(b',') => self.pos += 1,
                Some(b']') => {
                    self.pos += 1;
                    return Ok(JsonVal::Array(arr));
                }
                _ => return Err(format!("expected ',' or ']' at offset {}", self.pos)),
            }
        }
    }

    fn parse_string(&mut self) -> Result<String, String> {
        self.pos += 1; // opening '"'
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            match b {
                b'"' => return Ok(out),
                b'\\' => {
                    let esc = *self
                        .bytes
                        .get(self.pos)
                        .ok_or("unterminated escape in JSON string")?;
                    self.pos += 1;
                    match esc {
                        b'"' => out.push('"'),
                        b'\\' => out.push('\\'),
                        b'/' => out.push('/'),
                        b'b' => out.push('\u{0008}'),
                        b'f' => out.push('\u{000c}'),
                        b'n' => out.push('\n'),
                        b'r' => out.push('\r'),
                        b't' => out.push('\t'),
                        b'u' => {
                            let hex = self
                                .bytes
                                .get(self.pos..self.pos + 4)
                                .ok_or("truncated \\u escape")?;
                            self.pos += 4;
                            let s = std::str::from_utf8(hex).map_err(|_| "invalid \\u hex")?;
                            let cp = u32::from_str_radix(s, 16)
                                .map_err(|_| "invalid \\u hex digit")?;
                            out.push(char::from_u32(cp).unwrap_or('\u{FFFD}'));
                        }
                        other => return Err(format!("invalid JSON escape '\\{}'", other as char)),
                    }
                }
                _ if b < 0x80 => out.push(b as char),
                _ => {
                    // Decode multi-byte UTF-8 sequence directly from slice.
                    let start = self.pos - 1;
                    let rest = std::str::from_utf8(&self.bytes[start..])
                        .map_err(|_| "invalid UTF-8 in JSON string")?;
                    let ch = rest.chars().next().ok_or("empty UTF-8 char")?;
                    out.push(ch);
                    self.pos = start + ch.len_utf8();
                }
            }
        }
        Err("unterminated JSON string".to_owned())
    }

    fn parse_number(&mut self) -> Result<JsonVal, String> {
        let start = self.pos;
        if self.peek() == Some(b'-') {
            self.pos += 1;
        }
        while matches!(self.peek(), Some(b'0'..=b'9')) {
            self.pos += 1;
        }
        if self.peek() == Some(b'.') {
            self.pos += 1;
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        if matches!(self.peek(), Some(b'e' | b'E')) {
            self.pos += 1;
            if matches!(self.peek(), Some(b'+' | b'-')) {
                self.pos += 1;
            }
            while matches!(self.peek(), Some(b'0'..=b'9')) {
                self.pos += 1;
            }
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos])
            .map_err(|_| "invalid number utf8")?;
        let n = s
            .parse::<f64>()
            .map_err(|_| format!("invalid JSON number '{s}'"))?;
        Ok(JsonVal::Num(n))
    }
}
