//! @ref LLP 0019.003#6-source-loader — optional standalone function text.
//! Keep the bytecode, verifier and AOT hash unchanged. Old runtimes reject
//! the envelope as non-IBC instead of silently dropping the requested text.

use ibex_vm::modules_rt::FunctionSourceFile;
#[cfg(feature = "builder")]
use std::borrow::Cow;

const MAGIC: &[u8; 4] = b"IFT1";
const INVALID: &str = "invalid packaged function text";

#[cfg(feature = "builder")]
pub fn pack<'a>(ibc: &'a [u8], files: &[FunctionSourceFile]) -> Result<Cow<'a, [u8]>, String> {
    if files.is_empty() {
        return Ok(Cow::Borrowed(ibc));
    }
    let module = ibex_bc::verify_module_header(ibc).map_err(|e| e.to_string())?;
    let count = module.header.num_functions as usize;
    let mut table = vec![0..0; count];
    let mut text = String::new();
    for file in files {
        // Local zero is the file initializer. Its span can cover the whole
        // input, including unrelated comments, config, and source maps.
        let mut spans: Vec<_> = file
            .ranges
            .iter()
            .enumerate()
            .skip(1)
            .filter(|(_, r)| !r.is_empty())
            .collect();
        spans.sort_unstable_by_key(|(_, r)| r.start);
        // Copy the union of the spans once, even for deeply nested closures.
        let mut end = 0;
        for (local, span) in spans {
            let tail = span.start.max(end)..span.end;
            if !tail.is_empty() {
                text.push_str(
                    file.text
                        .get(tail.start as usize..tail.end as usize)
                        .ok_or(INVALID)?,
                );
                end = span.end;
            }
            let pos = u32::try_from(text.len()).map_err(|_| "packaged function text too large")?;
            let start = pos.checked_sub(end - span.start).ok_or(INVALID)?;
            let id = usize::from(file.base) + local;
            *table.get_mut(id).ok_or(INVALID)? = start..start + (span.end - span.start);
        }
    }
    if text.is_empty() {
        return Ok(Cow::Borrowed(ibc));
    }
    let mut out = Vec::with_capacity(12 + count * 8 + text.len() + ibc.len());
    out.extend_from_slice(MAGIC);
    out.extend_from_slice(&(count as u32).to_le_bytes());
    out.extend_from_slice(&(text.len() as u32).to_le_bytes());
    for range in table {
        out.extend_from_slice(&range.start.to_le_bytes());
        out.extend_from_slice(&range.end.to_le_bytes());
    }
    out.extend_from_slice(text.as_bytes());
    out.extend_from_slice(ibc);
    Ok(Cow::Owned(out))
}

pub fn unpack(mut payload: Vec<u8>) -> Result<(Vec<u8>, Vec<FunctionSourceFile>), &'static str> {
    let Some(mut bytes) = payload.strip_prefix(MAGIC) else {
        return Ok((payload, Vec::new()));
    };
    let count = word(&mut bytes)?;
    let size = word(&mut bytes)? as usize;
    if !(1..=65536).contains(&count) {
        return Err(INVALID);
    }
    let (mut table, rest) = bytes.split_at_checked(count as usize * 8).ok_or(INVALID)?;
    let (text, ibc) = rest.split_at_checked(size).ok_or(INVALID)?;
    let text = std::str::from_utf8(text).map_err(|_| INVALID)?;
    let module = ibex_bc::verify_module_header(ibc).map_err(|_| INVALID)?;
    if count != module.header.num_functions {
        return Err(INVALID);
    }
    let mut ranges = Vec::with_capacity(count as usize);
    while !table.is_empty() {
        let span = word(&mut table)?..word(&mut table)?;
        text.get(span.start as usize..span.end as usize)
            .ok_or(INVALID)?;
        ranges.push(span);
    }
    let file = FunctionSourceFile {
        base: 0,
        text: text.to_owned(),
        ranges,
        source_map: None,
        sloppy: Vec::new(),
    };
    let length = ibc.len();
    let offset = payload.len() - length;
    payload.copy_within(offset.., 0);
    payload.truncate(length);
    Ok((payload, vec![file]))
}

fn word(bytes: &mut &[u8]) -> Result<u32, &'static str> {
    let (word, rest) = bytes.split_first_chunk::<4>().ok_or(INVALID)?;
    *bytes = rest;
    Ok(u32::from_le_bytes(*word))
}
