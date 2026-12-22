//! @ref LLP 0032.003#2.3 — recognize a counted polynomial hash over string code units.
use super::regexp_scan::Scan;
use ibex_bc::decode::{DecodedInst, DecodedOp as Op};
use ibex_bc::format::ModuleView;
use ibex_vm::jit_rt::JitHelperId;

pub(super) fn select(code: &[DecodedInst], pc: u32, view: ModuleView<'_>) -> Option<Scan> {
    let pos = code.binary_search_by_key(&(pc as usize), |i| i.pc).ok()?;
    let [
        header,
        test,
        exit,
        global,
        factor,
        mul,
        read,
        add,
        wrap,
        step,
        back,
    ] = code.get(pos..pos + 11)?
    else {
        return None;
    };
    let Op::GetLength {
        dst: len,
        obj: text,
    } = header.op
    else {
        return None;
    };
    let Op::JLess {
        a: index,
        b,
        target,
    } = test.op
    else {
        return None;
    };
    let Op::Jmp { target: out } = exit.op else {
        return None;
    };
    if pc == 0
        || b != len
        || target != global.pc
        || out <= back.pc
        || back.op != (Op::Jmp { target: header.pc })
    {
        return None;
    }
    let Op::GetGlobalById {
        dst: math,
        atom: base,
        ..
    } = global.op
    else {
        return None;
    };
    let (constant, value) = match factor.op {
        Op::LoadI8 { dst, imm } => (dst, i32::from(imm)),
        Op::LoadI32 { dst, imm } => (dst, imm),
        _ => return None,
    };
    let Op::CallProp2 {
        dst: product,
        obj,
        a0,
        a1,
        atom: imul,
        ..
    } = mul.op
    else {
        return None;
    };
    let acc = if a1 == constant {
        a0
    } else if a0 == constant {
        a1
    } else {
        return None;
    };
    let Op::CallProp1 {
        dst: unit,
        obj: receiver,
        a0: arg,
        atom: method,
        ..
    } = read.op
    else {
        return None;
    };
    let (Op::Add { dst: sum, a, b } | Op::AddN { dst: sum, a, b }) = add.op else {
        return None;
    };
    let Op::AddI8N {
        dst,
        src,
        imm: stride,
    } = step.op
    else {
        return None;
    };
    if obj != math
        || receiver != text
        || arg != index
        || !((a == product && b == unit) || (b == product && a == unit))
        || wrap.op
            != (Op::ShlI8 {
                dst: acc,
                src: sum,
                imm: 0,
            })
        || dst != index
        || src != index
        || stride <= 0
    {
        return None;
    }
    // Math remains live through the literal load, and the product through
    // the code unit read. Other scratch aliases are restored in program order.
    if text == index
        || text == acc
        || index == acc
        || math == constant
        || product == unit
        || [len, math, constant, product, unit, sum]
            .iter()
            .any(|r| [text, index, acc].contains(r))
        || view.string_to_rust(u32::from(method))? != "charCodeAt"
        || std::env::var_os("IBEX_JIT_NO_STRING_FOLD").is_some()
    {
        return None;
    }
    let [lo, hi] = method.to_le_bytes();
    Some(Scan {
        header: pc,
        test: test.pc as u32,
        helper: JitHelperId::StringFold,
        operand: value as u32,
        layout: u64::from_le_bytes([text, index, acc, len, math, constant, product, unit]),
        names: u32::from(base) | (u32::from(imul) << 16),
        outputs: u32::from_le_bytes([lo, hi, sum, stride as u8]),
    })
}

#[cfg(test)]
mod tests {
    use crate::arch::region_tests::compare_refill;

    #[test]
    fn folds_resume_at_comparisons_and_preserve_exit_values() {
        // Cross a normal OSR sample even at unlimited fuel. The shorter
        // grants exercise partial prefixes and the final dispatch tick.
        compare_refill(
            r#"
            function fold(s, h) {
                try {
                    let i = 0;
                    for (; i < s.length; i += 3)
                        h = (Math.imul(h, 65599) + s.charCodeAt(i)) | 0;
                    print(h, i);
                } catch (e) { print("threw", e); }
            }
            fold("aøZ".repeat(17001), 2147483647);
            fold("ab\u0100ca", -8);
            fold("xy", -1);
            fold("", 5);
            "#,
            Some(false),
            64,
            83,
        );
    }

    #[test]
    fn replaced_methods_replay_once_and_retire_the_region() {
        compare_refill(
            r#"
            function fold(s) {
                let h = 1;
                for (let i = 0; i < s.length; i += 2)
                    h = (Math.imul(h, 17) + s.charCodeAt(i)) | 0;
                return h;
            }
            print(fold("az".repeat(17001)));
            const original = Math.imul;
            let calls = 0;
            Math.imul = function(a,b) { ++calls; return a - b; };
            print(fold("abcde"), calls);
            Math.imul = original;
            const read = String.prototype.charCodeAt;
            Object.defineProperty(String.prototype, "charCodeAt", {
                get() { if (++calls === 14) throw 91; return read; }
            });
            try { print(fold("abcdefghij".repeat(3))); } catch (e) { print(e, calls); }
            "#,
            Some(true),
            64,
            83,
        );
    }
}
