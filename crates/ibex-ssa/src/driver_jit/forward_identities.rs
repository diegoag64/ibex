//! @ref LLP 0032.002#2.4 — bind an existing weak row to the complete wrapper identity.
use std::cell::RefCell;

#[derive(Clone, Copy, PartialEq)]
struct Descriptor {
    layout: u64,
    module: u32,
    wrapper: u32,
    keys: u32,
}

#[derive(Default)]
struct Entries {
    recent: Vec<(Descriptor, u64)>,
    issued: u64,
}

/// The JIT engine and its RX entries belong to this VM for their entire lifetime.
/// Only compilation uses this table. It holds no heap, code or module pointers.
#[derive(Default)]
pub(crate) struct Catalog(RefCell<Entries>);

impl Catalog {
    #[cfg(test)]
    pub(crate) fn issued(&self) -> u64 {
        self.0.borrow().issued
    }

    pub(crate) fn intern(&self, layout: u64, module: u32, wrapper: u32, keys: u32) -> Option<u64> {
        const WAYS: usize = 32;
        let descriptor = Descriptor {
            layout,
            module,
            wrapper,
            keys,
        };
        let mut state = self.0.try_borrow_mut().ok()?;
        if let Some((_, token)) = state.recent.iter().find(|(value, _)| *value == descriptor) {
            return Some(*token);
        }
        // Never reuse a retired token, including on arithmetic overflow. The low
        // 16 zero bits distinguish these tokens from normal compact shape keys.
        // Bit 16 remains set so publishing the low word marks the VM table used.
        if state.issued == u64::MAX >> 17 {
            return None;
        }
        let token = (state.issued << 17) | (1 << 16);
        let slot = (state.issued % WAYS as u64) as usize;
        if state.recent.len() < WAYS {
            state.recent.try_reserve(1).ok()?;
            state.recent.push((descriptor, token));
        } else {
            state.recent[slot] = (descriptor, token);
        }
        state.issued += 1;
        Some(token)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn forward_proof_tickets_preserve_every_dependency_and_survive_eviction() {
        let a = Catalog::default();
        let b = Catalog::default();
        let first = a.intern(1, 2, 3, 4).unwrap();
        assert_eq!(a.intern(1, 2, 3, 4), Some(first));
        for (l, m, w, k) in [(0, 2, 3, 4), (1, 0, 3, 4), (1, 2, 0, 4), (1, 2, 3, 0)] {
            assert_ne!(a.intern(l, m, w, k), Some(first));
        }
        for i in 0..80 {
            let token = a.intern(u64::MAX, i, i, i).unwrap();
            assert_ne!(first, token);
            assert_ne!(token as u32, 0);
            assert_eq!(token & 0xffff, 0);
        }
        assert_ne!(a.intern(1, 2, 3, 4), Some(first));
        assert_eq!(a.0.borrow().recent.len(), 32);
        // Another VM can use the same local numeric token for an unrelated
        // descriptor. Generated code can probe only its own VM's weak rows.
        assert_eq!(b.intern(0, 0, 0, 0), Some(first));
        a.0.borrow_mut().issued = (u64::MAX >> 17) - 1;
        let last = a.intern(9, 8, 7, 6).unwrap();
        assert_ne!(last, first);
        assert_eq!(a.intern(0, 255, 255, 255), None);
        assert_eq!(a.intern(9, 8, 7, 6), Some(last));
        assert!(b.intern(0, 255, 255, 255).is_some());
    }
}
