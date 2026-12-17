//! `IBS0` validation of retired `Map`/`Set` entries arrays (tombstones).
//!
//! @ref LLP 0036#23-snapshot-format — a tombstone forwards, acyclically, to a strong entries array

use super::*;

/// Validate the tombstone `cell` at `addr`. `tombstones_ok` holds every tombstone already known
/// to reach a live entries array, so all chains together cost one visit per cell.
pub(super) fn validate_tombstone(
    cells: &SnapshotCells,
    tpl: &[u8],
    old_bytes: &[u8],
    addr: u32,
    cell: &ValidCell,
    tombstones_ok: &mut HashSet<u32>,
    chain_path: &mut HashSet<u32>,
) -> Result<(), VmError> {
    let buf = if cell.in_old { old_bytes } else { tpl };
    let off = cell.slice_off;
    let len = rd_u32_le(buf, off + 8) as usize;
    let cap = cell.extra as usize;
    if (cell.flags & FLAG_WEAK_ENTRIES) != 0 {
        return Err(verr(
            "IBS0 SmallValueArray has both FLAG_WEAK_ENTRIES and FLAG_ENTRIES_TOMBSTONE",
        ));
    }
    let pad = rd_u32_le(buf, off + 12);
    if pad > ibex_heap::TOMBSTONE_KIND_CLEAR || len < 1 || len > cap {
        return Err(verr("IBS0 tombstone SmallValueArray invalid kind or len"));
    }
    let fwd_sv = SmallValue(rd_u32_le(buf, off + 16));
    if fwd_sv.tag() != STAG_CELL {
        return Err(verr("IBS0 tombstone SmallValueArray slot 0 not STAG_CELL"));
    }
    let fwd_ptr = HeapPtr32::new(fwd_sv.0 & !7);
    validate_ptr_kind(
        cells,
        fwd_ptr,
        false,
        |k| k == CellKind::SmallValueArray,
        "Tombstone.next",
    )?;
    if (cells.try_get(fwd_ptr.raw(), "Tombstone.next")?.flags & FLAG_WEAK_ENTRIES) != 0 {
        return Err(verr("IBS0 tombstone forwards to FLAG_WEAK_ENTRIES"));
    }
    // Reject cycles; each hop joins `tombstones_ok` once its walk ends at a live entries array.
    let mut path: Vec<u32> = Vec::new();
    let mut cur = addr;
    while !tombstones_ok.contains(&cur) {
        let nc = cells.try_get(cur, "Tombstone.chain")?;
        if nc.kind != CellKind::SmallValueArray
            || (nc.flags & ibex_heap::FLAG_ENTRIES_TOMBSTONE) == 0
        {
            break;
        }
        if !chain_path.insert(cur) {
            return Err(verr("IBS0 tombstone chain contains cycle"));
        }
        path.push(cur);
        let nbuf = if nc.in_old { old_bytes } else { tpl };
        if rd_u32_le(nbuf, nc.slice_off + 8) < 1 || nc.extra < 1 {
            return Err(verr("IBS0 tombstone chain hop has len < 1"));
        }
        let nsv = SmallValue(rd_u32_le(nbuf, nc.slice_off + 16));
        if nsv.tag() != STAG_CELL {
            return Err(verr("IBS0 tombstone chain hop slot 0 not STAG_CELL"));
        }
        let np = HeapPtr32::new(nsv.0 & !7);
        validate_ptr_kind(
            cells,
            np,
            false,
            |k| k == CellKind::SmallValueArray,
            "Tombstone.chain_next",
        )?;
        cur = np.raw();
    }
    for hop in path {
        chain_path.remove(&hop);
        tombstones_ok.insert(hop);
    }
    for i in 1..len {
        let wsv = SmallValue(rd_u32_le(buf, off + 16 + i * 4));
        if wsv.tag() != STAG_SMI {
            return Err(verr("IBS0 tombstone bitmap slot not SMI"));
        }
    }
    for i in len..cap {
        if SmallValue(rd_u32_le(buf, off + 16 + i * 4)) != SmallValue::EMPTY {
            return Err(verr("IBS0 tombstone has non-EMPTY slack slot"));
        }
    }
    Ok(())
}
