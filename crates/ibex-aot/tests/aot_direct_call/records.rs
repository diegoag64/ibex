use super::{check_chunks, compile_ts};

// @ref LLP 0031.021#guard-one-call — a cached shape is insufficient after a replacement.
#[test]
fn record_math_rechecks_the_live_function_and_preserves_late_effects() {
    let ibc = compile_ts(
        r#"
        "use strict";
        function lengthSum(a) {
            let total = 0;
            for (let i=0; i<a.length; i++) {
                const p = a[i];
                total += Math.sqrt(p.x*p.x + p.y*p.y);
            }
            return total;
        }
        function move(a) {
            let total = 0;
            for (let i=0; i<a.length; i++) {
                const p = a[i];
                p.x = Math.floor(p.x + p.dx);
                p.y += p.dy;
                total += p.x+p.y;
            }
            return total;
        }
        const rows=[];
        for(let j=0;j<16;j++) rows.push({x:j+.25,y:j+.125,dx:1.5,dy:.25});
        print(lengthSum(rows), move(rows), lengthSum(rows), move(rows));
        rows[6]=rows[5];
        rows[9].dy={valueOf(){print("late",rows[9].x,rows[5].y);return .375;}};
        print(move(rows), rows[6].x, rows[9].y);
        rows[9].dy=.5;
        const old = Math.sqrt;
        Math.sqrt = x => x - 1;
        print(lengthSum(rows));
        Math.sqrt = old;
        print(lengthSum(rows));
        const saved = Math;
        globalThis.Math = {sqrt(x) { print("replacement"); return x+1; }};
        print(lengthSum(rows));
        globalThis.Math = new Proxy(saved, {
            get(target, key) { print("proxy", key); return target[key]; }
        });
        print(lengthSum(rows));
        globalThis.Math = saved;
        Object.defineProperty(Math, "sqrt", {get(){print("get");return old;}});
        print(lengthSum(rows));
        Object.defineProperty(rows[11], "dx", {get(){print("stop",rows[10].x);throw 42;}});
        try { move(rows); } catch(e) { print(e, rows[11].x); }
        "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 2, false);
}

#[test]
fn record_math_handles_all_six_unary_operations_and_plain_sums() {
    let mut program = String::from(
        r#"
        const rows=[];
        for (let value of [-1.5,-.5,-0,0,.5,.49999999999999994,-.5000000000000001,
                           Infinity,-Infinity,NaN,4503599627370496])
            rows.push({x:1,y:value});
        function sum(a) {
            let total=0;
            for (let i=0; i<a.length; i++) {
                const p=a[i];
                total+=p.x+p.y;
            }
            return total;
        }
        "#,
    );
    for name in ["abs", "ceil", "floor", "trunc", "round", "sqrt"] {
        program.push_str(&format!(
            r#"
            function apply_{name}(a) {{
                let total=0;
                for (let i=0; i<a.length; i++) {{
                    const p=a[i];
                    p.x=Math.{name}(p.y);
                    total+=p.x;
                }}
                return total;
            }}
            print(apply_{name}(rows),apply_{name}(rows),sum(rows));
            for (let p of rows) print(p.x,1/p.x);
            "#
        ));
    }
    check_chunks(&compile_ts(&program), "numeric_record_loop", 7, true);
}

// @ref LLP 0031.022#conditional-commit — skipped writes must have no effects.
#[test]
fn conditional_record_writes_respect_aliases_guards_and_exceptions() {
    let ibc = compile_ts(
        r#"
        "use strict";
        function credit(a) {
            let sum=0;
            for (let i=0; i<a.length; i++) {
                const p=a[i];
                if (p.delta>0) p.balance+=p.delta;
                sum+=p.balance;
            }
            return sum;
        }
        const a=[];
        for(let i=0;i<18;i++) a.push({balance:i+.25,delta:i%3===1?-1:.5});
        a[4]=a[3];
        print(credit(a),credit(a),a[4].balance);
        a[6].delta=NaN; a[7].delta=-0; a[7].balance=-0;
        print(credit(a),a[6].balance,1/a[7].balance);
        a[9].delta={valueOf(){print("convert",a[8].balance);return 1;}};
        print(credit(a),a[9].balance);
        a[9].delta=-1;
        Object.defineProperty(a[11],"balance",{writable:false});
        a[11].delta=-1;
        print(credit(a));
        a[11].delta=1;
        try {credit(a);} catch(e) {print(e.name,a[10].balance,a[11].balance);}
        "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 1, true);
}

#[test]
fn conditional_record_reads_in_skipped_arms_have_no_effects() {
    let ibc = compile_ts(
        r#"
        function apply(a) {
            let sum = 0;
            for (let i = 0; i < a.length; i++) {
                const p = a[i];
                if (p.delta > 0) p.balance += p.amount;
                sum += p.balance;
            }
            return sum;
        }
        const rows = [];
        for (let j = 0; j < 18; j++) rows.push({delta: 1, balance: j, amount: 0.5});
        print(apply(rows), apply(rows));
        Object.defineProperty(rows[8], "amount", {
            get() { print("read", rows[7].balance); throw 42; }
        });
        rows[8].delta = -1;
        print(apply(rows), rows[8].balance);
        rows[8].delta = 1;
        try { apply(rows); } catch (e) { print(e, rows[8].balance, rows[9].balance); }
        "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 1, true);
}

#[test]
fn record_planner_declines_other_control_flow_and_effects() {
    for body in [
        "if (p.x>0 && p.y<2 && p.z>1) p.y+=p.x;",
        "if (p.x>0) p.y+=p.x; else p.z-=p.x;",
        "if (p.x>0) p.y+=p.x; else p.y-=p.z;",
        "if (p.x>0) { p.y+=p.x; p.z+=p.x; p.x+=1; }",
        "p.z+=p.x; if (p.x>0) p.y+=p.x;",
        "if (p.x>0) p.y+=p.x; p.z+=p.x;",
        "if (Math.abs(p.x)>0) p.y+=p.x;",
        "const q=a[i-1]; p.y+=q.x;",
        "const q=a[i+1]; sum+=q.x;",
        "const q=a[i-2]; sum+=q.x;",
        "p.y+=Math.abs(p.z)+Math.abs(p.x)+Math.abs(p.y)+Math.abs(p.x);",
        "p.y+=p.x; p.z=Math.sin(p.y);",
        "p.y=Math.sqrt(Math.abs(p.x));",
        "p.y=Math.sin(p.x);",
    ] {
        let ibc = compile_ts(&format!(
            r#"
            function update(a) {{
                let sum = 0;
                for (let i = 0; i < a.length; i++) {{
                    const p = a[i];
                    {body}
                    sum += p.y;
                }}
                return sum;
            }}
            print(update([{{x: 1, y: 2, z: 3}}]));
            "#
        ));
        let report = ibex_aot::analyze_module_report(&ibc).unwrap();
        assert!(
            !report
                .functions
                .iter()
                .flat_map(|f| &f.counted_loops)
                .any(|lp| lp.kind == "numeric_record_loop"),
            "{body}"
        );
    }
}

// @ref LLP 0031.023#numeric-segments — each lookup must still see its actual binding.
#[test]
fn record_math_crosses_numeric_segments_but_replays_guest_effects() {
    let ibc = compile_ts(
        r#"
        "use strict";
        function distance(a) {
            let sum = 0;
            for (let i=0; i<a.length; i++) {
                const p=a[i];
                const dx=p.x-300, dy=p.y-100;
                sum+=Math.sqrt(dx*dx+dy*dy);
            }
            return sum;
        }
        function step(a) {
            let sum = 0;
            for (let i=0; i<a.length; i++) {
                const p=a[i];
                p.x = Math.floor(p.x+p.dx);
                p.y = Math.abs(p.y+p.dy);
                sum += p.x+p.y;
            }
            return sum;
        }
        const rows=[];
        for(let i=0;i<18;i++) rows.push({x:i+.25,y:-i,dx:1.5,dy:.25});
        print(distance(rows), step(rows), distance(rows), step(rows));
        const sqrt=Math.sqrt;
        Math.sqrt=x=>x+1;
        print(distance(rows));
        Math.sqrt=sqrt;
        print(distance(rows));
        const abs=Math.abs;
        Math.abs=x=>x-1;
        print(step(rows));
        Math.abs=abs;
        print(step(rows));
        rows[9].dy={valueOf(){print("late",rows[9].x);throw 42;}};
        try {step(rows);} catch(e){print(e,rows[8].y,rows[9].y);}
        rows[9].dy=-0;
        Object.defineProperty(Math,"abs",{get(){print("get",rows[0].x);return abs;}});
        print(step(rows));
        rows[5]=Math;
        rows[6]=globalThis;
        print(distance(rows));
    "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 2, false);
}

// @ref LLP 0031.024#two-receivers — equality can occur after successful rows.
#[test]
fn record_inputs_preserve_aliases_across_rows_and_short_storage() {
    let ibc = compile_ts(
        r#"
        function move(a,b) {
            let sum=0;
            for(let i=0;i<a.length;i++) {
                const p=a[i], q=b[i];
                p.x+=q.y;
                p.y+=q.x;
                sum+=p.x+p.y;
            }
            return sum;
        }
        const a=[], b=[];
        for(let j=0;j<18;j++){
            a.push({x:j+.25,y:j+.125});
            b.push({x:j+.5,y:j+.75});
        }
        print(move(a,b),move(a,b));
        b[5]=a[3]; b[8]=a[8]; b[13]=a[14];
        print(move(a,b),a[8].x,a[8].y,move(a,a),move(a,b));
        Object.defineProperty(b[10],"x",{get(){print("late",a[10].x);throw 42;}});
        try {move(a,b);}catch(e){print(e,a[10].y);}
        delete b[6];
        try {move(a,b);}catch(e){print(e.name,a[5].x,a[6].x);}
        b.length=4;
        try {move(a,b);}catch(e){print(e.name,a[3].x,a[4].x);}
    "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 1, true);
}

// @ref LLP 0031.025#review-and-revision — the final increment still changes the observable index.
#[test]
fn record_counted_bound_keeps_final_index_and_combines_fixed_inputs_with_math() {
    let ibc = compile_ts(
        r#"
        function move(a,c,n) {
            let sum=0;
            let i=1;
            for(;i<n;i++) {
                const p=a[i];
                p.x=Math.floor(p.x+c.x);
                p.y+=c.y;
                sum+=p.x+p.y;
            }
            print(sum,i);
        }
        function cached(a) {
            let total=0;
            const n=a.length;
            for(let i=0;i<n;i++) {
                const p=a[i];
                p.x+=p.y;
                total+=p.x;
            }
            return total;
        }
        const a=[];
        for(let j=0;j<18;j++)a.push({x:j+.25,y:j+.125});
        const c=Object.freeze({x:1.5,y:.25});
        print(cached(a),cached(a));
        move(a,c,18);move(a,c,18);
        move(a,a[6],13);
        for(let n of [0,1,2,3,17,18,18.5,4.5,-1,NaN,Infinity,1e50,"12",
                     {valueOf(){print("bound");return 5;}}]){
            try {move(a,c,n);}catch(e){print(e.name);}
            print(a[1].x,a[17].y);
        }
        Object.defineProperty(a[8],"y",{get(){print("at",a[8].x);throw 42;}});
        try {move(a,c,18);}catch(e){print(e,a[7].y,a[8].x);}
    "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 2, true);
}

// @ref LLP 0031.026#widen-existing-guards — reserve all destinations before changing any.
#[test]
fn wide_updates_and_frozen_reads_preserve_late_effects() {
    let ibc = compile_ts(
        r#"
        "use strict";
        function step(a){
            let sum=0;
            for(let i=0;i<a.length;i++){
                const p=a[i];
                p.x+=p.dx; p.y+=p.dy; p.z+=p.dx; p.w+=p.dy;
                sum+=p.x+p.y+p.z+p.w;
            }
            return sum;
        }
        function norm(a){
            let total=0;
            for(let i=0;i<a.length;i++){
                const p=a[i];
                total+=Math.abs(p.x)+Math.abs(p.y)+Math.abs(p.z);
            }
            return total;
        }
        const a=[];
        for(let j=0;j<18;j++)a.push({x:j,y:j+.5,z:-j,w:j+1,dx:.25,dy:j%2?1:.5});
        a[7]=a[6];
        print(step(a),step(a),a[7].x,a[6].z,norm(a));
        a[11].w={valueOf(){ print("late",a[11].x,a[11].y,a[11].z);throw 42; }};
        try{step(a);}catch(e){print(e,a[12].x);}
        a[11].w=1;
        for(const p of a) Object.freeze(p);
        print(norm(a),norm(a));
        try{step(a);}catch(e){print(e.name,a[0].x);}
        Math.abs=x=>x-1;
        print(norm(a));
        "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 2, false);
}

// @ref LLP 0031.027#validate-the-arms — cold or skipped arms cannot publish stores.
#[test]
fn guarded_arms_preserve_short_circuit_and_store_order() {
    let ibc = compile_ts(
        r#"
        "use strict";
        function pair(a){
            let sum=0;
            for(let i=0;i<18;i++){
                const p=a[i];
                if(p.dx>0){p.x+=p.dx;p.y+=p.dy;}
                sum+=p.x+p.y;
            }
            return sum;
        }
        function round(a){
            let sum=0;
            for(let i=0;i<a.length;i++){
                const p=a[i];
                if(p.dx>0) p.x=Math.floor(p.x+p.dx);
                sum+=p.x;
            }
            return sum;
        }
        function clip(a){
            let sum=0;
            for(let i=0;i<a.length;i++){
                const p=a[i];
                if(p.dx>0 && p.dy<2) p.x+=p.dx;
                sum+=p.x;
            }
            return sum;
        }
        function either(a){
            let sum=0;
            for(let i=0;i<a.length;i++){
                const p=a[i];
                if(p.dx>0) p.x+=p.dx; else p.x-=p.dx;
                sum+=p.x;
            }
            return sum;
        }
        const a=[];
        for(let j=0;j<18;j++)a.push({x:j+.25,y:j+.125,dx:-1,dy:j%3});
        print(pair(a),round(a),clip(a),either(a));
        a[4]=a[3];a[8].dx=NaN;
        for(let j=1;j<18;j+=2)a[j].dx=.5;
        print(pair(a),round(a),clip(a),either(a),a[4].x);
        print(pair(a),round(a),clip(a),either(a),a[4].x);
        Math.floor=x=>x+1;
        print(round(a));
        Object.defineProperty(a[12],"dy",{get(){print("late",a[12].x);throw 42;}});
        print(clip(a),pair(a));
        a[12].dx=.5;
        try{clip(a);}catch(e){print(e,a[12].x);}
        try{pair(a);}catch(e){print(e,a[12].x,a[12].y);}
        Object.defineProperty(a[9],"y",{writable:false});
        try{pair(a);}catch(e){print(e.name,a[9].x,a[9].y);}
        "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 4, false);
}

// @ref LLP 0031.028#preserve-the-original-exit — use the actual last row and live index.
#[test]
fn captured_and_literal_headers_guard_bounds_and_final_values() {
    let ibc = compile_ts(
        r#"
        const rows=[];
        for(let j=0;j<18;j++) rows.push({x:j+.25,dx:.5});
        function captured(start){
            let sum=0;
            for(let i=+start;i<rows.length;i++){
                const p=rows[i]; p.x+=p.dx; sum+=p.x;
            }
            return sum;
        }
        function literal(a){
            let sum=0,i=0;
            for(;i<18;i++){
                const p=a[i]; p.x+=p.dx; sum+=p.x;
            }
            print(sum,i);
        }
        print(captured(0),captured(1));
        literal(rows);literal(rows);
        try{captured(1.5);}catch(e){print(e.name);}
        Object.defineProperty(rows[17],"dx",{get(){print("last",rows[16].x);throw 42;}});
        try{literal(rows);}catch(e){print(e,rows[17].x);}
        rows.length=17;
        try{literal(rows);}catch(e){print(e.name,rows[16].x);}
        delete rows[8];
        try{captured(0);}catch(e){print(e.name,rows[7].x);}
        "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 2, true);
}

// @ref LLP 0031.029#indexed-neighbor — guard both endpoints before indexing shared storage.
#[test]
fn adjacent_records_respect_holes_and_logical_bounds() {
    let ibc = compile_ts(
        r#"
        function prev(a,start){
            let sum=0;
            for(let i=+start;i<a.length;i++){
                const p=a[i],q=a[i-1];
                sum+=Math.abs(p.x-q.x);
            }
            return sum;
        }
        function next(a,n){
            let sum=0;
            for(let i=0;i<n;i++){
                const p=a[i],q=a[i+1];
                sum+=Math.abs(p.x-q.x);
            }
            return sum;
        }
        const a=[];
        for(let j=0;j<18;j++) a.push({x:-j*.5});
        a[8]=a[7];Object.freeze(a[6]);
        print(prev(a,1),next(a,17),prev(a,1),next(a,17),next(a,0));
        Object.defineProperty(a,"-1",{get(){print("negative");return {x:-1};}});
        print(prev(a,0));
        try{next(a,18);}catch(e){print(e.name);}
        Object.defineProperty(a[12],"x",{get(){print("late");throw 42;}});
        try{next(a,17);}catch(e){print(e);}
        delete a[11];
        try{prev(a,1);}catch(e){print(e.name);}
        a.length=1;
        print(prev(a,1),next(a,0));
        try{next(a,1);}catch(e){print(e.name);}
        "#,
    );
    check_chunks(&ibc, "numeric_record_loop", 2, true);
}
