//! @ref LLP 0019.003#61-native-addons — native BigInt and Date conversions.
use super::*;
use ibex_vm::{
    bigint::{BigIntVal, alloc_bigint, read_bigint},
    date,
};

fn create_bigint(f: &mut Frame<'_>, value: BigIntVal, out: *mut Raw) -> Status {
    if out.is_null() {
        return INVALID;
    }
    let Ok(v) = alloc_bigint(f.scope.vm(), &value) else {
        return FAILED;
    };
    f.finish(Ok(v), out)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_bigint_int64(
    env: *const Env,
    value: i64,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| create_bigint(f, BigIntVal::from_i64(value), out))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_bigint_uint64(
    env: *const Env,
    value: u64,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| create_bigint(f, BigIntVal::from_u64(value), out))
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_bigint_words(
    env: *const Env,
    sign: i32,
    count: usize,
    words: *const u64,
    out: *mut Raw,
) -> Status {
    with_frame(env, |f| {
        if words.is_null() || out.is_null() || count > i32::MAX as usize {
            return INVALID;
        }
        // Check the engine limit and realm cap before touching caller storage.
        if count > ((1usize << 30) - 1) / 64 || count > f.scope.vm_ref().heap.max_heap_bytes / 8 {
            let error = f
                .scope
                .vm()
                .make_range_error("Maximum BigInt size exceeded");
            return f.finish(Err(error), ptr::null_mut());
        }
        // @ref LLP 0003#1-gc-cell-extensions-ibex-heap--ibex-vm — VM limbs have half the width of a Node-API word.
        let words = unsafe { std::slice::from_raw_parts(words, count) };
        let mut limbs = Vec::with_capacity(count * 2);
        for &word in words {
            limbs.push(word as u32);
            limbs.push((word >> 32) as u32);
        }
        while limbs.last() == Some(&0) {
            limbs.pop();
        }
        let neg = sign != 0 && !limbs.is_empty();
        create_bigint(f, BigIntVal { neg, limbs }, out)
    })
}

fn bigint(f: &Frame<'_>, value: Raw) -> Result<BigIntVal, Status> {
    let v = f.get(value).ok_or(INVALID)?;
    if !v.is_bigint() {
        return Err(BIGINT);
    }
    Ok(read_bigint(f.scope.vm_ref(), v.as_ptr().unwrap()))
}

fn word(limbs: &[u32]) -> u64 {
    let lo = limbs.first().copied().unwrap_or(0);
    let hi = limbs.get(1).copied().unwrap_or(0);
    u64::from(lo) | (u64::from(hi) << 32)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_bigint_words(
    env: *const Env,
    value: Raw,
    sign: *mut i32,
    count: *mut usize,
    words: *mut u64,
) -> Status {
    with_frame(env, |f| {
        if count.is_null() {
            return INVALID;
        }
        let n = match bigint(f, value) {
            Ok(v) => v,
            Err(s) => return s,
        };
        if sign.is_null() != words.is_null() {
            return INVALID;
        }
        // Query mode leaves the input count uninitialized. In copy mode the
        // count is capacity on entry and full required size even on truncation.
        if !words.is_null() {
            let capacity = unsafe { *count };
            unsafe { sign.write(i32::from(n.neg)) };
            for (i, limbs) in n.limbs.chunks(2).take(capacity).enumerate() {
                unsafe { words.add(i).write(word(limbs)) };
            }
        }
        unsafe { count.write(n.limbs.len().div_ceil(2)) };
        OK
    })
}

fn get_64(env: *const Env, value: Raw, out: *mut u64, lossless: *mut bool, signed: bool) -> Status {
    with_frame(env, |f| {
        if out.is_null() || lossless.is_null() {
            return INVALID;
        }
        let n = match bigint(f, value) {
            Ok(v) => v,
            Err(s) => return s,
        };
        let bits = word(&n.limbs);
        let fits = if signed {
            n.to_i64_exact().is_some()
        } else {
            !n.neg && n.limbs.len() <= 2
        };
        unsafe {
            out.write(if n.neg { bits.wrapping_neg() } else { bits });
            lossless.write(fits);
        }
        OK
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_bigint_int64(
    env: *const Env,
    value: Raw,
    out: *mut i64,
    lossless: *mut bool,
) -> Status {
    get_64(env, value, out.cast(), lossless, true)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_value_bigint_uint64(
    env: *const Env,
    value: Raw,
    out: *mut u64,
    lossless: *mut bool,
) -> Status {
    get_64(env, value, out, lossless, false)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_create_date(env: *const Env, milliseconds: f64, out: *mut Raw) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        // Read the bootstrap prototype after allocation, which can move it.
        // Never invoke an application replacement for the Date constructor.
        let vm = f.scope.vm();
        let value = date::construct_date_obj(vm, &[Value::from_f64(milliseconds)]).and_then(|v| {
            let proto = crate::host::native_state::NativeState::get(vm)
                .and_then(|state| state.addons.as_ref()?.date_prototype.as_ref())
                .and_then(|root| vm.read_host_root(root))
                .and_then(Value::as_ptr)
                .ok_or_else(|| vm.make_type_error("Missing Date prototype"))?;
            ibex_vm::object::set_prototype_of(vm, v.as_ptr().unwrap(), proto)?;
            Ok(v)
        });
        f.finish(value, out)
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_is_date(env: *const Env, value: Raw, out: *mut bool) -> Status {
    values::predicate(env, value, out, |vm, v| {
        date::read_own_date_ms(vm, v).is_some()
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn napi_get_date_value(env: *const Env, value: Raw, out: *mut f64) -> Status {
    with_frame(env, |f| {
        if out.is_null() {
            return INVALID;
        }
        let Some(v) = f.get(value) else {
            return INVALID;
        };
        let Some(ms) = date::read_own_date_ms(f.scope.vm_ref(), v) else {
            return DATE;
        };
        unsafe { out.write(ms) };
        OK
    })
}
