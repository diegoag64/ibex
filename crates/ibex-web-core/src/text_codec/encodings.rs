//! @ref LLP 0019.003#32-binary-data — standalone text encodings.
//! Keep the canonical name and continuation in the JS heap. No native
//! decoder outlives a call, even across GC, cancellation or a snapshot.
use super::{
    TD_BOM_SEEN_KEY, TD_PENDING_KEY, borrow_buffer_source_bytes, codec_error, get_prop_by_atom,
    malformed, put_own_prop_unchecked, require_text_decoder,
};
use encoding_rs::{CoderResult, DecoderResult, Encoding, ISO_2022_JP, UTF_16BE, UTF_16LE};
use ibex_value::Value;
use ibex_vm::Vm;

// Only ISO-2022-JP has a persistent shift mode. Replay the selector and,
// when data followed it, one complete character to clear the decoder's
// consecutive-escape flag. Discard all output from this prelude.
const MODES: [&[u8]; 5] = [b"", b"\x1b(Ba", b"\x1b(Ja", b"\x1b(I!", b"\x1b$B!!"];

fn shift_mode(prior: u8, bytes: &[u8]) -> u8 {
    for (i, unit) in bytes.windows(3).enumerate().rev() {
        let mode = match unit {
            b"\x1b(B" => 1,
            b"\x1b(J" => 2,
            b"\x1b(I" => 3,
            b"\x1b$B" | b"\x1b$@" => 4,
            _ => continue,
        };
        return mode | if i + 3 == bytes.len() { 8 } else { 0 };
    }
    if bytes.is_empty() { prior } else { prior & 7 }
}

// A high surrogate and the first byte of its partner, or an unfinished
// legacy multibyte character, need at most three bytes. The low byte
// stores the count and the ISO-2022-JP mode.
fn convert(
    encoding: &'static Encoding,
    raw: &[u8],
    state: u32,
    fatal: bool,
    stream: bool,
) -> Result<(String, u32), ()> {
    let mut decoder = encoding.new_decoder_without_bom_handling();
    let mode = (state as u8) >> 2;
    if mode != 0 {
        let prelude = MODES[(mode & 7) as usize];
        let prefix = if mode & 8 == 0 {
            prelude
        } else {
            &prelude[..3]
        };
        let _ = decoder.decode_to_utf8_without_replacement(prefix, &mut [0; 16], false);
    }
    let pending = (state & 3) as usize;
    let mut combined;
    let bytes = if pending == 0 {
        raw
    } else {
        combined = Vec::with_capacity(raw.len() + pending);
        combined.extend_from_slice(&state.to_le_bytes()[1..=pending]);
        combined.extend_from_slice(raw);
        &combined
    };
    let size = decoder.max_utf8_buffer_length(bytes.len()).ok_or(())?;
    let mut text = String::with_capacity(size);
    let (status, _, errors) = decoder.decode_to_string(bytes, &mut text, !stream);
    if status != CoderResult::InputEmpty || (fatal && errors) {
        return Err(());
    }
    if !stream || encoding.is_single_byte() {
        return Ok((text, 0));
    }

    // Probe EOF without appending the replacement to this chunk. The
    // decoder reports how many source bytes it was holding back.
    let (flush, _, _) = decoder.decode_to_utf8_without_replacement(&[], &mut [0; 32], true);
    let count = match flush {
        DecoderResult::InputEmpty => 0,
        DecoderResult::Malformed(n, after) if n + after <= 3 => (n + after) as usize,
        _ => return Err(()),
    };
    let (complete, tail) = bytes.split_at(bytes.len().checked_sub(count).ok_or(())?);
    let mut saved = [0; 4];
    saved[0] = count as u8;
    if encoding == ISO_2022_JP {
        saved[0] |= shift_mode(mode, complete) << 2;
    }
    saved[1..1 + count].copy_from_slice(tail);
    Ok((text, u32::from_le_bytes(saved)))
}

pub(super) fn decode(
    vm: &mut Vm,
    root: usize,
    name: Value,
    input: Value,
    stream: bool,
) -> Result<Value, Value> {
    let this = vm.root_at(root);
    let (fatal, ignore_bom) = require_text_decoder(vm, this)?;
    let pending = vm.roots.atoms.intern_internal(TD_PENDING_KEY);
    let seen = vm.roots.atoms.intern_internal(TD_BOM_SEEN_KEY);
    let state = get_prop_by_atom(vm, this, pending).as_f64().unwrap_or(0.) as u32;
    let bom_seen = get_prop_by_atom(vm, this, seen).as_bool().unwrap_or(false);
    let label = ibex_vm::coerce::to_string_val(vm, name)?;
    let encoding = Encoding::for_label_no_replacement(label.as_bytes())
        .ok_or_else(|| vm.make_range_error("Invalid decoder encoding"))?;
    let raw = match borrow_buffer_source_bytes(vm, input) {
        Ok(bytes) => bytes,
        Err(msg) => return Err(codec_error(vm, msg, "ERR_INVALID_ARG_TYPE")),
    };
    let result = convert(encoding, raw, state, fatal, stream);
    let (text, next) = result.as_ref().map_or(("", 0), |(s, n)| (s.as_str(), *n));
    if stream || state != 0 || bom_seen {
        let ptr = vm.root_at(root).as_ptr().unwrap();
        put_own_prop_unchecked(vm, ptr, pending, Value::from_f64(next as f64))
            .map_err(|_| vm.make_range_error("Out of memory"))?;
        let keep = stream && result.is_ok() && (bom_seen || !text.is_empty());
        let ptr = vm.root_at(root).as_ptr().unwrap();
        put_own_prop_unchecked(vm, ptr, seen, Value::from_bool(keep))
            .map_err(|_| vm.make_range_error("Out of memory"))?;
    }
    if result.is_err() {
        return Err(malformed(vm, &label));
    }
    let text = if !bom_seen && !ignore_bom && (encoding == UTF_16LE || encoding == UTF_16BE) {
        text.strip_prefix('\u{feff}').unwrap_or(text)
    } else {
        text
    };
    vm.alloc_str(text)
        .map(Value::from_string)
        .map_err(|_| vm.make_range_error("Out of memory"))
}
