use super::*;
    // @ref LLP 0005.001#tier-2--heap-reclaimable-native-callback-captures —
    // a full collection after failed promotion must see original indices.
    #[test]
    fn minor_callback_capture_oom_keeps_ids_for_major_gc() {
        struct Roots {
            owner: HeapPtr32,
            capture: HeapPtr32,
            promoted: bool,
            traced: bool,
        }
        impl RootVisitor for Roots {
            fn visit_native_cursors(&mut self, _f: &mut dyn FnMut(&mut HeapPtr32, &mut u32)) {}
            fn for_each_active_cursor_col(&self, _f: &mut dyn FnMut(HeapPtr32)) {}
            fn visit_roots(&mut self, v: &mut dyn SlotVisitor) {
                v.visit_ptr(&mut self.owner);
            }
            fn on_promoted_native_fn(&mut self, _: u32, id: u32, v: &mut dyn SlotVisitor) -> bool {
                assert_eq!(id, 37);
                self.promoted = true;
                v.visit_ptr(&mut self.capture);
                true
            }
            fn finish_minor_gc(&mut self) -> (usize, Vec<u32>) {
                panic!("aborted evacuation must not publish the remap");
            }
            fn on_live_native_fn(&mut self, _: u32, id: &mut u32, v: &mut dyn SlotVisitor) {
                assert_eq!(*id, 37);
                self.traced = true;
                *id = 5;
                v.visit_ptr(&mut self.capture);
            }
        }
        let mut heap = Heap::new(8 * 1024 * 1024).unwrap();
        heap.gc_stress = false;
        let mut empty = VecRoots(Vec::new());
        let owner = heap.alloc_gc(core::mem::size_of::<NativeFnCell>(), &mut empty).unwrap();
        let capture = heap.alloc_gc(16, &mut empty).unwrap();
        unsafe {
            *heap.ptr_to_raw(owner).cast::<NativeFnCell>() = NativeFnCell {
                header: CellHeader::new(CellKind::NativeFn, 0, 0, 160),
                proto: HeapPtr32::NULL,
                bound_cap: 37,
                props: HeapPtr32::NULL,
                name_str: HeapPtr32::NULL,
            };
            *heap.ptr_to_raw(capture).cast::<BoxedDoubleCell>() = BoxedDoubleCell {
                header: CellHeader::new(CellKind::BoxedDouble, 0, 0, 0),
                value: 42.5,
            };
        }
        let mut roots = Roots { owner, capture, promoted: false, traced: false };
        heap.evac_fault = Some(gc::EvacFault::OnceAfter(1));
        heap.collect_minor(&mut roots).unwrap();
        assert!(roots.promoted && roots.traced);
        assert_eq!(heap.major_gcs, 1);
        unsafe {
            assert_eq!((*heap.ptr_to_raw(roots.owner).cast::<NativeFnCell>()).bound_cap, 5);
            assert_eq!((*heap.ptr_to_raw(roots.capture).cast::<BoxedDoubleCell>()).value, 42.5);
        }
    }
