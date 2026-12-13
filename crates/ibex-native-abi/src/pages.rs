//! @ref LLP 0011.000#ownership — bounded, principal-scoped immutable page owners.

use crate::NativeModuleHost;
use crate::helpers::HostHandleCodec;
use crate::wire::DEFAULT_WIRE_MAX_BYTES;
use ibex_seam::{SharedBytes, TypedSlab, TypedSlabSchema, set_plain_prop};
use ibex_value::{HeapPtr32, Value};
use ibex_vm::{HostRoot, Vm, VmError, descriptor::freeze_object, object::alloc_object_with_proto};

const MAX_PAGES: usize = 64;
const MAX_PAGE_BYTES: usize = 32 * 1024 * 1024;

pub(crate) struct Page {
    principal: String,
    weak: HostRoot,
    layout: TypedSlabSchema,
    slab: TypedSlab,
}

impl Page {
    fn object(&self, vm: &Vm) -> Option<Value> {
        vm.read_host_root(&self.weak)
            .and_then(|wr| vm.deref_weak_ref(wr))
    }
}

pub(crate) fn shared_view(vm: &mut Vm, bytes: SharedBytes) -> Result<Value, Value> {
    if bytes.len() > DEFAULT_WIRE_MAX_BYTES {
        return Err(vm.make_range_error("shared byte limit exceeded"));
    }
    ibex_seam::direct::alloc_shared_uint8_array_from_arc(vm, bytes.into_arc())
        .map(|pair| pair.0)
        .map_err(|_| vm.make_range_error("shared byte allocation failed"))
}

impl NativeModuleHost {
    pub(crate) fn install_copy(
        &self,
        vm: &mut Vm,
        ns: usize,
        principal: &str,
    ) -> Result<(), VmError> {
        let (cap, slot) = vm.mint_host_cap(
            "copySharedBytes",
            Box::new(|vm, _, args| {
                let input = args.first().copied().unwrap_or(Value::UNDEFINED);
                let Some(ptr) = input.as_ptr().filter(|_| input.is_object()) else {
                    return Err(vm.make_type_error("expected Uint8Array"));
                };
                let hdr = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::CellHeader>() };
                if hdr.kind() != Some(ibex_heap::CellKind::TypedArray)
                    || hdr.aux() != ibex_heap::TypedArrayKind::Uint8 as u16
                {
                    return Err(vm.make_type_error("expected Uint8Array"));
                }
                let ta = unsafe { &*vm.heap.ptr_to_raw(ptr).cast::<ibex_heap::TypedArrayCell>() };
                if vm.heap.ept.is_shared_buffer(ta.ept_handle) {
                    return Err(vm.make_type_error("shared mutable storage cannot be published"));
                }
                if ibex_vm::typed_array::is_typed_array_detached(vm, ta) {
                    return Err(vm.make_type_error("detached or out-of-bounds Uint8Array"));
                }
                let Some(data) = ibex_seam::as_bytes(vm, input) else {
                    return Err(vm.make_type_error("invalid byte view"));
                };
                if data.len() > DEFAULT_WIRE_MAX_BYTES {
                    return Err(vm.make_range_error("shared byte limit exceeded"));
                }
                let copy = SharedBytes::from_slice(data);
                shared_view(vm, copy)
            }),
        )?;
        self.state
            .borrow_mut()
            .record_principal_cap(principal, slot);
        set_plain_prop(vm, vm.root_at(ns), "copySharedBytes", cap).map_err(|_| VmError::OutOfMemory)
    }

    fn page_proto(&self, vm: &mut Vm) -> Result<HeapPtr32, Value> {
        if let Some(proto) = self
            .state
            .borrow()
            .page_proto
            .as_ref()
            .and_then(|root| vm.read_host_root(root))
            .and_then(|v| v.as_ptr())
        {
            return Ok(proto);
        }
        let proto = alloc_object_with_proto(vm, HeapPtr32::NULL, 2)
            .map_err(|_| vm.make_range_error("page prototype allocation failed"))?;
        let root = vm.push_root(Value::from_object(proto));
        for name in ["rows", "dispose"] {
            let host = self.clone();
            let (method, slot) = vm
                .mint_host_method_cap(
                    name,
                    Box::new(move |vm, _, this, args| {
                        if name == "dispose" {
                            host.drop_pages(vm, |p, vm| p.object(vm) == Some(this));
                            return Ok(Value::UNDEFINED);
                        }
                        let (slab, layout) = {
                            let st = host.state.borrow();
                            let Some(page) = st.pages.iter().find(|p| p.object(vm) == Some(this))
                            else {
                                return Err(vm.make_type_error("invalid or disposed page"));
                            };
                            (page.slab.clone(), page.layout.clone())
                        };
                        let index = |i: usize| {
                            args.get(i)
                                .and_then(|v| v.as_f64())
                                .filter(|n| {
                                    n.fract() == 0.0 && *n >= 0.0 && *n <= slab.row_count() as f64
                                })
                                .map(|n| n as usize)
                        };
                        let (Some(start), Some(end)) = (index(0), index(1)) else {
                            return Err(vm.make_range_error("invalid page range"));
                        };
                        if start > end {
                            return Err(vm.make_range_error("reversed page range"));
                        }
                        layout
                            .register_in_vm(vm)
                            .and_then(|reg| slab.materialize_range_to_js(vm, &reg, start..end))
                            .map_err(|e| vm.make_range_error(&e.to_string()))
                    }),
                )
                .map_err(|_| {
                    vm.pop_roots(root);
                    vm.make_range_error("page method allocation failed")
                })?;
            self.state.borrow_mut().minted_caps.push(slot);
            set_plain_prop(vm, vm.root_at(root), name, method).map_err(|_| {
                vm.pop_roots(root);
                vm.make_range_error("page method installation failed")
            })?;
        }
        let proto = vm.root_at(root);
        freeze_object(vm, proto.as_ptr().unwrap());
        self.state.borrow_mut().page_proto = Some(vm.pin_host_root(proto, 0));
        vm.pop_roots(root);
        Ok(proto.as_ptr().unwrap())
    }

    fn drop_pages(&self, vm: &mut Vm, remove: impl Fn(&Page, &Vm) -> bool) -> usize {
        let mut st = self.state.borrow_mut();
        let before = st.pages.len();
        for i in (0..before).rev() {
            if remove(&st.pages[i], vm) {
                let page = st.pages.swap_remove(i);
                vm.unpin_host_root(page.weak);
                vm.heap.release_aux(page.slab.as_bytes().len());
                st.dec_resource(vm);
            }
        }
        before - st.pages.len()
    }

    pub(crate) fn sweep_pages(&self, vm: &mut Vm) -> usize {
        self.drop_pages(vm, |p, vm| p.object(vm).is_none())
    }

    pub(crate) fn revoke_pages(&self, vm: &mut Vm, principal: Option<&str>) {
        self.drop_pages(vm, |p, _| principal.is_none_or(|id| p.principal == id));
        if principal.is_none()
            && let Some(root) = self.state.borrow_mut().page_proto.take()
        {
            vm.unpin_host_root(root);
        }
    }

    /// Retained JS wrappers and charged backing bytes, counting aliases separately.
    pub fn live_pages(&self) -> (usize, usize) {
        let st = self.state.borrow();
        (
            st.pages.len(),
            st.pages.iter().map(|p| p.slab.as_bytes().len()).sum(),
        )
    }
}

impl HostHandleCodec<'_> {
    pub(crate) fn page_input(
        &self,
        vm: &mut Vm,
        value: Value,
        layout: &TypedSlabSchema,
    ) -> Result<TypedSlab, Value> {
        // Identity is the brand. No guest property access, including on proxies.
        self.host
            .state
            .borrow()
            .pages
            .iter()
            .find(|p| {
                p.principal == self.principal && &p.layout == layout && p.object(vm) == Some(value)
            })
            .map(|p| p.slab.clone())
            .ok_or_else(|| vm.make_type_error("invalid or disposed page"))
    }

    pub(crate) fn page_output(
        &self,
        vm: &mut Vm,
        slab: TypedSlab,
        layout: TypedSlabSchema,
    ) -> Result<Value, Value> {
        let n = slab.as_bytes().len();
        let (count, used) = self.host.live_pages();
        if count >= MAX_PAGES || n > DEFAULT_WIRE_MAX_BYTES || used + n > MAX_PAGE_BYTES {
            return Err(vm.make_range_error("native page limit exceeded"));
        }
        if slab.schema_id() != layout.schema_id
            || slab.row_stride() != layout.row_stride as usize
            || slab.flags() & !ibex_seam::SLAB_FLAG_ASCII_ONLY != 0
        {
            return Err(vm.make_type_error("native page layout mismatch"));
        }
        let proto = self.host.page_proto(vm)?;
        let ptr = alloc_object_with_proto(vm, proto, 1)
            .map_err(|_| vm.make_range_error("page allocation failed"))?;
        let root = vm.push_root(Value::from_object(ptr));
        set_plain_prop(
            vm,
            vm.root_at(root),
            "length",
            Value::from_f64(slab.row_count() as f64),
        )
        .map_err(|_| {
            vm.pop_roots(root);
            vm.make_range_error("page allocation failed")
        })?;
        freeze_object(vm, vm.root_at(root).as_ptr().unwrap());
        let wr = vm
            .alloc_weak_ref(vm.root_at(root))
            .inspect_err(|_| vm.pop_roots(root))?;
        vm.heap.charge_aux(n).map_err(|_| {
            vm.pop_roots(root);
            vm.make_range_error("page exceeds heap limit")
        })?;
        let weak = vm.pin_host_root(wr, 0);
        let mut st = self.host.state.borrow_mut();
        st.pages.push(Page {
            principal: self.principal.clone(),
            weak,
            layout,
            slab,
        });
        st.inc_resource(vm);
        let value = vm.root_at(root);
        vm.pop_roots(root);
        Ok(value)
    }
}
