//! @ref LLP 0019.003#31-paths — supply normalization to standalone packages
//! without linking Unicode tables into the embedded VM.

use ibex_value::Value;
use ibex_vm::coerce::{PrimHint, to_primitive, to_string_val};
use ibex_vm::object::put_own_prop_with_attrs;
use ibex_vm::shape::{PROP_CONFIGURABLE, PROP_WRITABLE};
use ibex_vm::string_es2024::{alloc_utf16_units, require_coercible_str, value_to_utf16_units};
use ibex_vm::{Vm, VmError, alloc_external_native_method};
use unicode_normalization::UnicodeNormalization;

pub(super) const NORMALIZE: u16 = 119;

pub(super) fn install(vm: &mut Vm, mod_id: u16) -> Result<(), VmError> {
    let method = alloc_external_native_method(vm, "normalize", mod_id, NORMALIZE)
        .map_err(|_| VmError::OutOfMemory)?;
    let key = vm.roots.atoms.intern("normalize");
    let proto = vm.roots.intrinsics.string_proto;
    put_own_prop_with_attrs(
        vm,
        proto,
        key,
        Value::from_object(method),
        PROP_WRITABLE | PROP_CONFIGURABLE,
    )
    .map_err(|_| VmError::OutOfMemory)
}

pub(super) fn normalize(vm: &mut Vm, receiver: Value, args: &[Value]) -> Result<Value, Value> {
    // Coerce the receiver first. A user-defined toString can move the form.
    require_coercible_str(vm, receiver, "normalize")?;
    let mut scope = vm.root_scope();
    let form = scope.root(args.first().copied().unwrap_or(Value::UNDEFINED));
    let text = to_primitive(scope.vm(), receiver, PrimHint::String)?;
    let source = value_to_utf16_units(scope.vm(), text)?;
    let form = scope.get(form);
    let vm = scope.vm();
    let name = if form.is_undefined() {
        "NFC".to_owned()
    } else {
        to_string_val(vm, form)?
    };
    if !matches!(name.as_str(), "NFC" | "NFD" | "NFKC" | "NFKD") {
        return Err(
            vm.make_range_error("The normalization form should be one of NFC, NFD, NFKC, NFKD.")
        );
    }

    // Unpaired surrogates survive verbatim and separate normalization runs.
    let mut result = Vec::with_capacity(source.len());
    let mut chars = char::decode_utf16(source).peekable();
    while chars.peek().is_some() {
        let mut lone = None;
        let run = chars
            .by_ref()
            .map_while(|item| match item {
                Ok(ch) => Some(ch),
                Err(err) => {
                    lone = Some(err.unpaired_surrogate());
                    None
                }
            })
            .fuse();
        let push = |ch: char| result.extend_from_slice(ch.encode_utf16(&mut [0; 2]));
        match name.as_str() {
            "NFC" => run.nfc().for_each(push),
            "NFD" => run.nfd().for_each(push),
            "NFKC" => run.nfkc().for_each(push),
            _ => run.nfkd().for_each(push),
        }
        if let Some(unit) = lone {
            result.push(unit);
        }
    }
    Ok(Value::from_string(alloc_utf16_units(vm, &result)?))
}

#[cfg(feature = "intl")]
pub(super) const COLLATE: u16 = 133;

// @ref LLP 0005.005#2-deterministic-hostenv-complete-date-unicode-p-and-opt-in-icu4x-intl — use compiled CLDR data across platforms.
#[cfg(feature = "intl")]
pub(super) fn collate(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    use icu_collator::{
        Collator, CollatorPreferences,
        options::{AlternateHandling, CaseLevel, CollatorOptions, Strength},
        preferences::{CollationCaseFirst, CollationNumericOrdering},
    };
    let [locale, sensitivity, numeric, first, ignore, left, right] = args else {
        return Err(vm.make_type_error("Expected collation options and two strings"));
    };
    if ![locale, sensitivity, first, left, right].iter().all(|s| s.is_string()) {
        return Err(vm.make_type_error("Expected strings"));
    }
    let locale = to_string_val(vm, *locale)?.parse::<icu_locale::Locale>()
        .map_err(|_| vm.make_range_error("Invalid collation locale"))?;
    let mut prefs = CollatorPreferences::from(locale);
    prefs.numeric_ordering = Some(if numeric.as_bool() == Some(true) {
        CollationNumericOrdering::True
    } else {
        CollationNumericOrdering::False
    });
    prefs.case_first = Some(match to_string_val(vm, *first)?.as_str() {
        "upper" => CollationCaseFirst::Upper,
        "lower" => CollationCaseFirst::Lower,
        _ => CollationCaseFirst::False,
    });
    let mut opts = CollatorOptions::default();
    opts.strength = Some(match to_string_val(vm, *sensitivity)?.as_str() {
        "base" => Strength::Primary,
        "case" => {
            opts.case_level = Some(CaseLevel::On);
            Strength::Primary
        }
        "accent" => Strength::Secondary,
        _ => Strength::Tertiary,
    });
    if ignore.as_bool() == Some(true) {
        opts.alternate_handling = Some(AlternateHandling::Shifted);
    }
    let comp = Collator::try_new(prefs, opts)
        .map_err(|_| vm.make_range_error("Unsupported collation"))?;
    let a = value_to_utf16_units(vm, *left)?;
    let b = value_to_utf16_units(vm, *right)?;
    Ok(Value::from_f64(comp.compare_utf16(&a, &b) as i8 as f64))
}
