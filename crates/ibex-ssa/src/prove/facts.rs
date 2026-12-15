//! @ref LLP 0032.001#2.1 — keep short fact lists in the dominator scope.

// Most guarded paths only establish a handful of facts of each kind.
// Three entries fit close to the size of an empty hash table. A short
// vector keeps copying sibling scopes cheap and avoids hashing medium
// lists. Cap linear searches so long blocks still have bounded cost.
use super::ValId;
use std::{collections::HashMap, hash::Hash};

#[derive(Clone)]
pub(super) enum Facts<K, V> {
    Inline([Option<(K, V)>; 3]),
    Short(Vec<(K, V)>),
    Large(HashMap<K, V>),
}

impl<K: Copy + Eq + Hash, V: Copy> Facts<K, V> {
    pub(super) fn new(inline: bool) -> Self {
        if inline {
            Self::Inline([None; 3])
        } else {
            Self::Large(HashMap::new())
        }
    }

    pub(super) fn clear(&mut self) {
        match self {
            Self::Inline(items) => *items = [None; 3],
            Self::Short(items) => items.clear(),
            Self::Large(table) => table.clear(),
        }
    }

    pub(super) fn retain(&mut self, mut keep: impl FnMut(&K, &mut V) -> bool) {
        match self {
            Self::Inline(items) => {
                for item in items {
                    if let Some((k, v)) = item
                        && !keep(k, v)
                    {
                        *item = None;
                    }
                }
            }
            Self::Short(items) => items.retain_mut(|(k, v)| keep(k, v)),
            Self::Large(table) => table.retain(keep),
        }
    }

    #[inline]
    pub(super) fn get(&self, key: &K) -> Option<&V> {
        match self {
            Self::Inline(items) => items.iter().flatten().find(|(k, _)| k == key).map(|p| &p.1),
            Self::Short(items) => items.iter().find(|(k, _)| k == key).map(|p| &p.1),
            Self::Large(table) => table.get(key),
        }
    }

    pub(super) fn contains_key(&self, key: &K) -> bool {
        self.get(key).is_some()
    }

    #[inline]
    pub(super) fn insert(&mut self, key: K, value: V) {
        match self {
            Self::Inline(items) => {
                // A store may have removed an alias. Search past any hole
                // before filling it so there is only one entry per key.
                let mut spare = None;
                for (i, item) in items.iter_mut().enumerate() {
                    if let Some((k, v)) = item {
                        if *k == key {
                            *v = value;
                            return;
                        }
                    } else {
                        spare = Some(i);
                    }
                }
                if let Some(i) = spare {
                    items[i] = Some((key, value));
                    return;
                }
                let mut data = Vec::with_capacity(8);
                data.extend(items.iter().flatten().copied());
                data.push((key, value));
                *self = Self::Short(data);
            }
            Self::Short(items) => {
                if let Some((_, v)) = items.iter_mut().find(|(k, _)| *k == key) {
                    *v = value;
                } else if items.len() < 24 {
                    items.push((key, value));
                } else {
                    let mut data = HashMap::with_capacity(items.len() + 1);
                    data.extend(items.iter().copied());
                    data.insert(key, value);
                    *self = Self::Large(data);
                }
            }
            Self::Large(table) => {
                table.insert(key, value);
            }
        }
    }
}

#[derive(Clone)]
pub(super) struct Set<K>(Facts<K, ()>);

impl<K: Copy + Eq + Hash> Set<K> {
    pub(super) fn insert(&mut self, k: K) {
        self.0.insert(k, ());
    }
    pub(super) fn contains(&self, k: &K) -> bool {
        self.0.contains_key(k)
    }
    pub(super) fn clear(&mut self) {
        self.0.clear();
    }
}

#[derive(Clone)]
pub(super) struct FactsScope {
    pub(super) global: Option<ValId>,
    pub(super) proto_epochs: Set<u32>,
    pub(super) ascii_strs: Facts<ValId, ValId>,
    pub(super) guarded_nums: Facts<ValId, ValId>,
    pub(super) guarded_indices: Facts<ValId, ValId>,
    pub(super) obj_shapes: Facts<(ValId, u32), (u16, ValId)>,
    pub(super) packed_arrs: Facts<ValId, ValId>,
    pub(super) packed_val_arrs: Facts<ValId, ValId>,
    pub(super) str_lens: Facts<ValId, ValId>,
    pub(super) single_units: Facts<ValId, ValId>,
    /// Proved `(idx, len)` pairs satisfying `0 <= idx < len` (unsigned `idx < len`).
    pub(super) proved_bounds: Set<(ValId, ValId)>,
    /// Proved non-negative `i32` values (`v >= 0`).
    pub(super) non_neg_i32: Set<ValId>,
    /// Cached `ArrOrTaLen(ta) -> ValId`, invalidated by `WRITE_ARR` / `MAY_GC`.
    pub(super) ta_lens: Facts<ValId, ValId>,
    /// Cached `LoadTaDataPtr(ta) -> ValId`, invalidated by `MAY_GC`.
    pub(super) ta_ptrs: Facts<ValId, ValId>,
    /// Cached `GuardTypedArray(val, kind) -> ValId` (replaces duplicate guards with the first guarded val!).
    pub(super) typed_arr_vals: Facts<(ValId, u8), ValId>,
    /// Cached pure `LoadObjSlot(obj, slot) -> ValId`, invalidated by any `WRITE_OBJ` / `CALL_ALL`.
    pub(super) obj_slots: Facts<(ValId, u16), ValId>,
    /// Guarded own data values indexed by receiver and module-local atom.
    pub(super) poly_reads: Facts<(ValId, u16), ValId>,
    /// Cached `LoadObjOverflowSlot(obj, ov_slot) -> ValId`, invalidated by `StoreObjOverflowSlot(ov_slot)` / `WRITE_OBJ`.
    pub(super) obj_ov_slots: Facts<(ValId, u16), ValId>,
    /// @ref LLP 0032.003#2.1 — two method slots can hold different closures of the same function
    pub(super) proto_method_upvals: Facts<(ValId, u32, u16, bool, u8), ValId>,
    /// Cached `GuardNativeFn(val, builtin_id)` — immutable `NativeFnCell`s never mutate!
    pub(super) native_fns: Set<(ValId, u32)>,
    /// Cached pure `F64Bin(op, a, b) -> ValId` and `I32Bin(op, a, b) -> ValId` GVN tables!
    pub(super) f64_bins: Facts<(crate::hir::NumBinOp, ValId, ValId), ValId>,
    pub(super) i32_bins: Facts<(crate::hir::IntBinOp, ValId, ValId), ValId>,
    /// Cached `BoxF64(v) -> ValId` GVN table!
    pub(super) box_f64s: Facts<ValId, ValId>,
    /// Cached pure `ConstF64`/`ConstI32` GVN table.
    pub(super) const_f64: Facts<u64, ValId>,
    pub(super) const_i32: Facts<i32, ValId>,
}

impl FactsScope {
    pub(super) fn new(inline: bool) -> Self {
        Self {
            global: None,
            proto_epochs: Set(Facts::new(inline)),
            ascii_strs: Facts::new(inline),
            guarded_nums: Facts::new(inline),
            guarded_indices: Facts::new(inline),
            obj_shapes: Facts::new(inline),
            packed_arrs: Facts::new(inline),
            packed_val_arrs: Facts::new(inline),
            str_lens: Facts::new(inline),
            single_units: Facts::new(inline),
            proved_bounds: Set(Facts::new(inline)),
            non_neg_i32: Set(Facts::new(inline)),
            ta_lens: Facts::new(inline),
            ta_ptrs: Facts::new(inline),
            typed_arr_vals: Facts::new(inline),
            obj_slots: Facts::new(inline),
            poly_reads: Facts::new(inline),
            obj_ov_slots: Facts::new(inline),
            proto_method_upvals: Facts::new(inline),
            native_fns: Set(Facts::new(inline)),
            f64_bins: Facts::new(inline),
            i32_bins: Facts::new(inline),
            box_f64s: Facts::new(inline),
            const_f64: Facts::new(inline),
            const_i32: Facts::new(inline),
        }
    }
}

#[test]
fn alias_invalidation_and_sibling_facts_survive_promotion() {
    for inline in [true, false] {
        let mut slots = Facts::new(inline);
        for i in 0..3 {
            slots.insert((ValId(i), 0), ValId(i + 1));
        }
        let mut sibling = slots.clone();
        slots.retain(|&(receiver, _), _| receiver != ValId(2));
        slots.insert((ValId(0), 0), ValId(9));
        slots.insert((ValId(3), 0), ValId(7));
        assert_eq!(matches!(slots, Facts::Inline(_)), inline);
        slots.insert((ValId(4), 1), ValId(5));
        assert_eq!(matches!(slots, Facts::Short(_)), inline);
        assert_eq!(slots.get(&(ValId(0), 0)), Some(&ValId(9)));
        assert_eq!(slots.get(&(ValId(2), 0)), None);
        slots.retain(|&(_, slot), _| slot != 0);
        assert_eq!(slots.get(&(ValId(3), 0)), None);
        assert_eq!(slots.get(&(ValId(4), 1)), Some(&ValId(5)));
        assert_eq!(sibling.get(&(ValId(0), 0)), Some(&ValId(1)));
        assert_eq!(sibling.get(&(ValId(2), 0)), Some(&ValId(3)));
        // The middle representation must update an existing key and
        // carry its final value through the transition to a hash table.
        for i in 5..28 {
            slots.insert((ValId(i), 1), ValId(i));
        }
        slots.insert((ValId(5), 1), ValId(99));
        assert_eq!(matches!(slots, Facts::Short(_)), inline);
        slots.insert((ValId(28), 1), ValId(28));
        assert!(matches!(slots, Facts::Large(_)));
        assert_eq!(slots.get(&(ValId(5), 1)), Some(&ValId(99)));
        assert_eq!(slots.get(&(ValId(27), 1)), Some(&ValId(27)));
        sibling.clear();
        assert_eq!(sibling.get(&(ValId(2), 0)), None);
    }
}
