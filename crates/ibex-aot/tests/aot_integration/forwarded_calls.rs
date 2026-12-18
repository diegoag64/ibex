use super::{assert_selected_fuel_parity, compile_js};

#[test]
fn apply_methods_keep_the_forwarded_frame_with_finite_grants() {
    let ibc = compile_js(
        r#"
        function leaf(x) { return x + 1; }
        function viaReflect(f, receiver, args) { return Reflect.apply(f, receiver, args); }
        function viaApply(f, receiver, args) { return f.apply(receiver, args); }
        const a = new Proxy(leaf, { apply: viaReflect });
        const b = new Proxy(leaf, { apply: viaApply });
        let sum = 0;
        for (let i = 0; i < 12; ++i) sum += [i].map(a)[0] + [i].map(b)[0];
        print(sum);
        "#,
    );
    assert_selected_fuel_parity(&ibc, &[b"viaReflect", b"viaApply"], &[(&[], "156")]);
}

#[test]
fn spread_method_call_preserves_forwarded_callback_fuel() {
    let ibc = compile_js(
        r#"
        function method(callback, x) { return callback(x) }
        function wrap(receiver, args) { return receiver.call(x => x + 1, ...args) }
        let sum = 0;
        for (let i = 0; i < 7; i++) sum += wrap({call: method}, [i]);
        try { wrap({call() { throw 3 }}, []); } catch (e) { sum += e; }
        print(sum);
        "#,
    );
    assert_selected_fuel_parity(&ibc, &[b"wrap"], &[(&[], "31")]);
}
