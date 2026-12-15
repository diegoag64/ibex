//! ES2024 `async function*` (AsyncGenerator) and `for await (... of ...)` lowering.
//!
//! @ref LLP 0005.003#step-1--reverse-pipeline-direct-lowering-green-at-every-step — fixed indices in the async generator state and request arrays
//!
//! Builds directly on the unified resumable state machine (`resumable.rs`):
//! - A driver returns a raw await operand or a public iterator result. Its
//!   resume state distinguishes the two without inspecting the guest value.
//! - The outer `async function*` returns `{ next, return, throw, [Symbol.asyncIterator] }`,
//!   each method returning a Promise driven by `AsyncGenExecutor` and `AsyncGenStep`.

use ibex_bc::{LiteralConst, Opcode};
use oxc_ast::ast::*;

use crate::{
    CompileError, Result,
    lower::{Control, Finally, Lower},
    resumable::{AWAIT_RETURN, COMPLETED},
    scope::{SynthId, Unit},
};

// The active request lives in the generator. Only overlapping requests
// allocate a FIFO node [mode, value, resolve, reject, next].
const RESOLVE: u8 = 0;
const REJECT: u8 = 1;
const STEP: u8 = 2;
const HEAD: u8 = 3;
const TAIL: u8 = 4;
const NEXT_REQUEST: u8 = 4;

impl<'m, 's, 'a> Lower<'m, 's, 'a> {
    /// Emit the outer `{ next, return, throw, [Symbol.asyncIterator] }` AsyncGenerator object.
    pub(crate) fn compile_async_gen_outer(&mut self, driver: u8) -> Result<()> {
        let helpers = self.analysis.async_gen_helpers.unwrap();
        let iter = self.alloc()?;
        let next_k = self.module.intern_string("next");
        let ret_k = self.module.intern_string("return");
        let thr_k = self.module.intern_string("throw");
        self.pools.object()?;
        let tmpl = self.module.add_obj_template(vec![
            (next_k, LiteralConst::Undefined),
            (ret_k, LiteralConst::Undefined),
            (thr_k, LiteralConst::Undefined),
        ]);
        self.emit_u16(Opcode::NewObjectWithBuffer, iter, tmpl);

        let ag_state = self.alloc()?;
        self.emit_u16(Opcode::NewArray, ag_state, u16::from(TAIL) + 1);
        let empty = self.alloc()?;
        self.emit(Opcode::LoadUndef, &[empty]);
        let ah = self.analysis.async_helpers.unwrap();
        let step = self.alloc()?;
        let [sa, sb] = (self.fn_base + helpers.step).to_le_bytes();
        let state_cell = self.synth_reg(SynthId::ResumableState(self.id))?;
        self.emit(Opcode::NewClosure, &[step, sa, sb, 5]);
        self.emit(Opcode::SetClosureUpval, &[step, 0, ag_state]);
        self.emit(Opcode::SetClosureUpval, &[step, 1, driver]);
        self.emit(Opcode::SetClosureUpval, &[step, 2, state_cell]);
        let rejected = self.alloc()?;
        let [ra, rb] = (self.fn_base + ah.rejected).to_le_bytes();
        self.emit(Opcode::NewClosure1, &[rejected, ra, rb, step]);
        self.emit(Opcode::SetClosureUpval, &[step, 3, step]);
        self.emit(Opcode::SetClosureUpval, &[step, 4, rejected]);
        for slot in [empty, empty, step, empty, empty] {
            self.emit(Opcode::ArrayPush, &[ag_state, slot]);
        }

        let next_fn = self.alloc()?;
        let [a, b] = (self.fn_base + helpers.next).to_le_bytes();
        self.emit(Opcode::NewClosure1, &[next_fn, a, b, ag_state]);
        self.emit(Opcode::PutOwnBySlot, &[iter, 0, next_fn]);

        let ret_fn = self.alloc()?;
        let [a, b] = (self.fn_base + helpers.ret).to_le_bytes();
        self.emit(Opcode::NewClosure1, &[ret_fn, a, b, ag_state]);
        self.emit(Opcode::PutOwnBySlot, &[iter, 1, ret_fn]);

        let thr_fn = self.alloc()?;
        let [a, b] = (self.fn_base + helpers.throw).to_le_bytes();
        self.emit(Opcode::NewClosure1, &[thr_fn, a, b, ag_state]);
        self.emit(Opcode::PutOwnBySlot, &[iter, 2, thr_fn]);

        // iter[Symbol.asyncIterator] = iter_self
        let sym = self.alloc()?;
        self.get_global(sym, "Symbol")?;
        let sym_ai = self.alloc()?;
        self.get_id(sym_ai, sym, "asyncIterator")?;
        let iter_self = self.alloc()?;
        let [a, b] = (self.fn_base + self.analysis.gen_helpers.unwrap().iter_self).to_le_bytes();
        self.emit(Opcode::NewClosure, &[iter_self, a, b, 0]);
        self.emit(Opcode::PutByVal, &[iter, sym_ai, iter_self]);

        let ign = self.alloc()?;
        self.call_builtin(ign, 503, &[iter])?; // SetGeneratorProto
        self.emit(Opcode::Ret, &[iter]);
        Ok(())
    }

    /// Compile the shared `AsyncGenerator` helper functions.
    pub(crate) fn compile_async_gen_helper(&mut self, unit: Unit<'a>) -> Result<()> {
        let ag = self.analysis.async_gen_helpers.unwrap();
        match unit {
            Unit::AsyncGenNext | Unit::AsyncGenReturn | Unit::AsyncGenThrow => {
                // fn(val: r0), upval[0] = ag_state -> new Promise(AsyncGenExecutor[ag_state, val, mode])
                let mode_val = match unit {
                    Unit::AsyncGenNext => 0.0,
                    Unit::AsyncGenThrow => 1.0,
                    Unit::AsyncGenReturn => 2.0,
                    _ => unreachable!(),
                };
                let ag_state = self.alloc()?;
                self.emit(Opcode::GetUpval, &[ag_state, 0]);
                let mode = self.alloc()?;
                self.number(mode, mode_val)?;
                let base = self.alloc_n(3)?;
                let executor = base + 2;
                let [a, b] = (self.fn_base + ag.executor).to_le_bytes();
                self.emit(Opcode::NewClosure, &[executor, a, b, 3]);
                self.emit(Opcode::SetClosureUpval, &[executor, 0, ag_state]);
                self.emit(Opcode::SetClosureUpval, &[executor, 1, 0]);
                self.emit(Opcode::SetClosureUpval, &[executor, 2, mode]);
                self.get_global(base, "Promise")?;
                self.emit(Opcode::LoadUndef, &[base + 1]);
                let res = self.alloc()?;
                self.emit(Opcode::Construct, &[res, base, 1]);
                self.emit(Opcode::Ret, &[res]);
            }
            Unit::AsyncGenExecutor => {
                // fn(resolve: r0, reject: r1), captures [ag_state, value, mode]
                let ag_state = self.alloc()?;
                let init_val = self.alloc()?;
                let init_mode = self.alloc()?;
                self.emit(Opcode::GetUpval, &[ag_state, 0]);
                self.emit(Opcode::GetUpval, &[init_val, 1]);
                self.emit(Opcode::GetUpval, &[init_mode, 2]);

                let active = self.alloc()?;
                self.emit(Opcode::GetByIdx, &[active, ag_state, RESOLVE]);
                let enqueue = self.ir.label();
                self.ir.branch(Opcode::JTrue, &[active], enqueue);
                self.emit(Opcode::PutByIdx, &[ag_state, 0, RESOLVE]);
                self.emit(Opcode::PutByIdx, &[ag_state, 1, REJECT]);
                let step = self.alloc()?;
                self.emit(Opcode::GetByIdx, &[step, ag_state, STEP]);
                let ign = self.alloc()?;
                self.emit(Opcode::Call2, &[ign, step, init_val, init_mode]);
                self.emit(Opcode::RetUndef, &[]);

                self.ir.bind(enqueue);
                let req = self.alloc()?;
                let empty = self.alloc()?;
                self.emit(Opcode::LoadUndef, &[empty]);
                self.emit_u16(Opcode::NewArray, req, u16::from(NEXT_REQUEST) + 1);
                for slot in [init_mode, init_val, 0, 1, empty] {
                    self.emit(Opcode::ArrayPush, &[req, slot]);
                }
                let tail = self.alloc()?;
                self.emit(Opcode::GetByIdx, &[tail, ag_state, TAIL]);
                self.emit(Opcode::PutByIdx, &[ag_state, req, TAIL]);
                let first = self.ir.label();
                self.ir.branch(Opcode::JFalse, &[tail], first);
                self.emit(Opcode::PutByIdx, &[tail, req, NEXT_REQUEST]);
                self.emit(Opcode::RetUndef, &[]);
                self.ir.bind(first);
                self.emit(Opcode::PutByIdx, &[ag_state, req, HEAD]);
                self.emit(Opcode::RetUndef, &[]);
            }
            Unit::AsyncGenStep => {
                // fn(val: r0, mode?: r1), captures [ag_state, driver, state_cell, self, rejected]
                // Invoked directly as onFulfilled(val) (r1=undefined -> mode=0), or step(val, 1/2)
                // @ref LLP 0005.003#step-1--reverse-pipeline-direct-lowering-green-at-every-step — keep the await operands adjacent and the state live on throws
                let ag_state = self.alloc()?;
                let driver = self.alloc()?;
                let state_cell = self.alloc()?;
                let awaited = self.alloc()?;
                let fulfilled = self.alloc()?;
                let rejected = self.alloc()?;
                self.emit(Opcode::GetUpval, &[ag_state, 0]);
                self.emit(Opcode::GetUpval, &[driver, 1]);
                self.emit(Opcode::GetUpval, &[state_cell, 2]);
                self.emit(Opcode::LoadUndef, &[awaited]);
                let mode_ok = self.ir.label();
                self.ir.branch(Opcode::JStrictNeq, &[1, awaited], mode_ok);
                self.emit(Opcode::LoadZero, &[1]);
                self.ir.bind(mode_ok);

                let loop_top = self.ir.label();
                let try_start = self.ir.label();
                let try_end = self.ir.label();
                let caught = self.ir.label();
                let do_await = self.ir.label();
                let do_await_ret = self.ir.label();
                let await_try_start = self.ir.label();
                let await_try_end = self.ir.label();
                let await_caught = self.ir.label();
                let not_await_ret = self.ir.label();
                let await_ret_rej = self.ir.label();
                let check_next = self.ir.label();
                let exc = self.alloc()?;
                let await_exc = self.alloc()?;
                let ign = self.alloc()?;

                // Every branch below ends with a return or a jump. Only the
                // request state and handler registers survive across arms.
                let arm = self.mark();
                self.ir.bind(loop_top);
                // AsyncGeneratorAwaitReturn completes without reentering the driver.
                let state = self.alloc()?;
                self.emit(Opcode::LoadCell, &[state, state_cell]);
                self.ir.branch(Opcode::JStrictNeqI8, &[state, AWAIT_RETURN as u8], not_await_ret);
                self.number(state, f64::from(COMPLETED))?;
                self.emit(Opcode::StoreCell, &[state_cell, state]);
                self.ir.branch(Opcode::JStrictEqI8, &[1, 1], await_ret_rej);
                let ar_res = self.alloc()?;
                self.emit_iter_result(ar_res, 0, true)?;
                let ar_resolve = self.alloc()?;
                self.emit(Opcode::GetByIdx, &[ar_resolve, ag_state, RESOLVE]);
                self.emit(Opcode::Call1, &[ign, ar_resolve, ar_res]);
                self.ir.jump(check_next);

                self.release(arm);
                self.ir.bind(await_ret_rej);
                let ar_reject = self.alloc()?;
                self.emit(Opcode::GetByIdx, &[ar_reject, ag_state, REJECT]);
                self.emit(Opcode::Call1, &[ign, ar_reject, 0]);
                self.ir.jump(check_next);

                self.release(arm);
                self.ir.bind(not_await_ret);
                self.ir.bind(try_start);
                // A reentrant request can only enqueue while this request is
                // active. No other driver can change the state before this load.
                self.emit(Opcode::Call2, &[awaited, driver, 0, 1]);
                let state = self.alloc()?;
                self.emit(Opcode::LoadCell, &[state, state_cell]);
                let zero = self.alloc()?;
                self.emit(Opcode::LoadZero, &[zero]);
                self.ir.branch(Opcode::JLessN, &[zero, state], do_await);
                self.ir.branch(Opcode::JStrictEqI8, &[state, AWAIT_RETURN as u8], do_await_ret);

                // Yielded or completed. Keep this request active until resolve returns.
                let resolve = self.alloc()?;
                self.emit(Opcode::GetByIdx, &[resolve, ag_state, RESOLVE]);
                self.emit(Opcode::Call1, &[ign, resolve, awaited]);
                self.ir.jump(check_next);

                // A return at suspendedStart or after completion awaits outside
                // the body, so a synchronous throw must reject directly.
                self.release(arm);
                self.ir.bind(do_await_ret);
                self.emit(Opcode::GetUpval, &[fulfilled, 3]);
                self.emit(Opcode::GetUpval, &[rejected, 4]);
                self.call_builtin(ign, 572, &[awaited, fulfilled, rejected])?;
                self.emit(Opcode::RetUndef, &[]);

                // Suspended on internal `await`: ES2024 §6.2.3.1 Await.
                // If PromiseResolve throws synchronously (e.g. broken .constructor getter), feed
                // the error back into driver(err, 1) so enclosing try/catch blocks observe it!
                self.release(arm);
                self.ir.bind(do_await);
                self.ir.bind(await_try_start);
                self.emit(Opcode::GetUpval, &[fulfilled, 3]);
                self.emit(Opcode::GetUpval, &[rejected, 4]);
                self.call_builtin(ign, 572, &[awaited, fulfilled, rejected])?;
                self.emit(Opcode::RetUndef, &[]);
                self.ir.bind(await_try_end);
                self.ir.bind(await_caught);
                self.ir.handler(await_try_start, await_try_end, await_caught, await_exc);
                self.mov(0, await_exc);
                self.emit(Opcode::LoadOne, &[1]);
                self.ir.jump(loop_top);
                self.ir.bind(try_end);

                self.release(arm);
                self.ir.bind(caught);
                self.ir.handler(try_start, try_end, caught, exc);
                let completed = self.alloc()?;
                self.number(completed, f64::from(COMPLETED))?;
                self.emit(Opcode::StoreCell, &[state_cell, completed]);
                let reject = self.alloc()?;
                self.emit(Opcode::GetByIdx, &[reject, ag_state, REJECT]);
                self.emit(Opcode::Call1, &[ign, reject, exc]);

                self.release(arm);
                self.ir.bind(check_next);
                // Resolve can synchronously read a then getter which calls next().
                // Observe the head only now, so the new request runs exactly once.
                let next_req = self.alloc()?;
                self.emit(Opcode::GetByIdx, &[next_req, ag_state, HEAD]);
                let has_more = self.ir.label();
                self.ir.branch(Opcode::JTrue, &[next_req], has_more);
                // An empty head is undefined. Release both settled callbacks.
                self.emit(Opcode::PutByIdx, &[ag_state, next_req, RESOLVE]);
                self.emit(Opcode::PutByIdx, &[ag_state, next_req, REJECT]);
                self.emit(Opcode::RetUndef, &[]);

                self.ir.bind(has_more);
                let head = self.alloc()?;
                self.emit(Opcode::GetByIdx, &[head, next_req, NEXT_REQUEST]);
                self.emit(Opcode::PutByIdx, &[ag_state, head, HEAD]);
                let promote = self.ir.label();
                self.ir.branch(Opcode::JTrue, &[head], promote);
                self.emit(Opcode::PutByIdx, &[ag_state, head, TAIL]);
                self.ir.bind(promote);
                let callback = self.alloc()?;
                for (idx, slot) in [(2, RESOLVE), (3, REJECT)] {
                    self.emit(Opcode::GetByIdx, &[callback, next_req, idx]);
                    self.emit(Opcode::PutByIdx, &[ag_state, callback, slot]);
                }
                self.emit(Opcode::GetByIdx, &[1, next_req, 0]);
                self.emit(Opcode::GetByIdx, &[0, next_req, 1]);
                self.ir.jump(loop_top);
            }
            _ => unreachable!(),
        }
        Ok(())
    }

    /// Direct AST/IR lowering of `for await (lhs of iterable)` inside async / async-generator functions.
    pub(crate) fn for_await(&mut self, statement: &ForOfStatement<'a>) -> Result<()> {
        if !self.is_resumable() {
            return Err(CompileError::new(
                "for await is only valid inside async functions or async generators",
            ));
        }
        let spill_mark = self.spill_mark();
        let mark = self.mark();
        if let Some(scope) = statement.scope_id.get() {
            self.enter_scope(scope)?;
        }
        let iterable = self.expr(&statement.right)?;
        let (iterator, next, done, from_sync) = self.open_async_iterator(iterable)?;
        let iter_s = self.spill(iterator)?;
        let next_s = self.spill(next)?;
        let done_s = self.spill(done)?;
        let sync_s = self.spill(from_sync)?;

        let try_start = self.ir.label();
        let top = self.ir.label();
        let try_end = self.ir.label();
        let exceptional = self.ir.label();
        let normal = self.ir.label();
        let final_entry = self.ir.label();
        let end = self.ir.label();

        let exception = self.alloc()?;
        let kind = self.alloc()?;
        let saved_val = self.alloc()?;
        let kind_slot = self.alloc_spill_slot();
        let value_slot = self.alloc_spill_slot();

        let depth_before = self.finalizers.len();
        self.finalizers.push(Finally {
            entry: final_entry,
            kind,
            value: saved_val,
            kind_slot: Some(kind_slot),
            value_slot: Some(value_slot),
            actions: Vec::new(),
        });
        let depth_after = self.finalizers.len();
        let labels = std::mem::take(&mut self.pending_labels);
        self.controls.push(Control {
            labels,
            break_to: end,
            continue_to: Some(top),
            break_finally_depth: depth_before,
            continue_finally_depth: depth_after,
            unlabeled_break: true,
        });

        self.ir.bind(try_start);
        self.ir.bind(top);
        let step_mark = self.mark();
        let value = self.alloc()?;

        // Mark done = true while awaiting next() and reading .done / .value.
        let t_flag = self.alloc()?;
        self.emit(Opcode::LoadTrue, &[t_flag]);
        self.store_spill(done_s, t_flag)?;

        let cur_iter = self.alloc()?;
        let cur_next = self.alloc()?;
        self.load_spill(cur_iter, iter_s)?;
        self.load_spill(cur_next, next_s)?;
        let raw_result = self.alloc()?;
        self.call_registers(raw_result, cur_next, Some(cur_iter), &[])?;

        // ES2024 §27.1.4.2.1 + §27.1.4.4 AsyncFromSyncIteratorContinuation:
        // When adapting a sync iterator, synchronously unwrap { done, value } and wrap
        // PromiseResolve(%Promise%, value) -> out_promise BEFORE the outer Await.
        let is_sync = self.alloc()?;
        self.load_spill(is_sync, sync_s)?;
        let await_result = self.ir.label();
        self.ir.branch(Opcode::JFalse, &[is_sync], await_result);
        self.require_object(raw_result, "Iterator result is not an object")?;
        let sync_done = self.alloc()?;
        self.get_id(sync_done, raw_result, "done")?;
        let sync_val = self.alloc()?;
        self.get_id(sync_val, raw_result, "value")?;
        // Record sync_done BEFORE awaiting out_promise so a rejected yielded promise triggers
        // AsyncIteratorClose(syncIterator) when !done, and skips it when done.
        self.store_spill(done_s, sync_done)?;
        self.call_builtin(raw_result, 572, &[sync_val, sync_done])?;

        self.ir.bind(await_result);
        let result = self.alloc()?;
        self.emit_suspend_reg_mode(raw_result, result, statement.span.start, true)?;
        self.require_object(result, "Iterator result is not an object")?;
        let is_done = self.alloc()?;
        self.get_id(is_done, result, "done")?;
        self.ir.branch(Opcode::JTrue, &[is_done], normal);
        self.get_id(value, result, "value")?;

        let f_flag = self.alloc()?;
        self.emit(Opcode::LoadFalse, &[f_flag]);
        self.store_spill(done_s, f_flag)?;

        match &statement.left {
            ForStatementLeft::VariableDeclaration(d) => {
                if let Some(scope) = statement.scope_id.get() {
                    self.enter_scope(scope)?;
                }
                self.bind_pattern(&d.declarations[0].id, value)?;
            }
            target => self.assign_pattern(target.to_assignment_target(), value)?,
        }
        self.release(step_mark);
        self.stmt(&statement.body)?;
        self.ir.jump(top);
        self.ir.bind(try_end);

        // Exceptional completion
        self.ir.bind(exceptional);
        self.ir.handler(try_start, try_end, exceptional, exception);
        self.store_spill(value_slot, exception)?;
        let tmp = self.alloc()?;
        self.number(tmp, -1.0)?;
        self.store_spill(kind_slot, tmp)?;
        self.ir.jump(final_entry);

        // Normal exhaustion
        self.ir.bind(normal);
        let tmp2 = self.alloc()?;
        self.number(tmp2, 0.0)?;
        self.store_spill(kind_slot, tmp2)?;
        self.ir.jump(final_entry);

        // AsyncIteratorClose pad
        self.ir.bind(final_entry);
        self.controls.pop();
        let context = self.finalizers.pop().unwrap();
        let close_iter = self.alloc()?;
        let close_done = self.alloc()?;
        self.load_spill(close_iter, iter_s)?;
        self.load_spill(close_done, done_s)?;
        let kind_val = self.alloc()?;
        self.load_spill(kind_val, kind_slot)?;

        let tag = self.alloc()?;
        let on_throw = self.ir.label();
        self.number(tag, -1.0)?;
        self.ir.branch(Opcode::JStrictEq, &[kind_val, tag], on_throw);

        self.async_iterator_close(close_iter, close_done, false, statement.span.start)?;
        let action_labels = context
            .actions
            .iter()
            .map(|_| self.ir.label())
            .collect::<Vec<_>>();
        for (index, &label) in action_labels.iter().enumerate() {
            self.number(tag, (index + 1) as f64)?;
            self.ir.branch(Opcode::JStrictEq, &[kind_val, tag], label);
        }
        self.ir.jump(end);

        self.ir.bind(on_throw);
        self.async_iterator_close(close_iter, close_done, true, statement.span.start)?;
        let rethrow = self.alloc()?;
        self.load_spill(rethrow, value_slot)?;
        self.emit(Opcode::Throw, &[rethrow]);

        for (action, label) in context.actions.into_iter().zip(action_labels) {
            self.ir.bind(label);
            let sv = self.alloc()?;
            self.load_spill(sv, value_slot)?;
            self.abrupt(action, Some(sv))?;
        }

        self.ir.bind(end);
        self.release(mark);
        self.release_spill(spill_mark);
        Ok(())
    }

    fn open_async_iterator(&mut self, iterable: u8) -> Result<(u8, u8, u8, u8)> {
        let iterator = self.alloc()?;
        let next = self.alloc()?;
        let done = self.alloc()?;
        let from_sync = self.alloc()?;

        let mark = self.mark();
        let undef = self.alloc()?;
        let null = self.alloc()?;
        self.emit(Opcode::LoadUndef, &[undef]);
        self.emit(Opcode::LoadNull, &[null]);

        let sym = self.alloc()?;
        self.get_global(sym, "Symbol")?;
        let sym_ai = self.alloc()?;
        self.get_id(sym_ai, sym, "asyncIterator")?;
        let method = self.alloc()?;
        self.emit(Opcode::GetByVal, &[method, iterable, sym_ai]);

        let try_sync = self.ir.label();
        let have_method = self.ir.label();
        self.ir.branch(Opcode::JStrictEq, &[method, undef], try_sync);
        self.ir.branch(Opcode::JStrictEq, &[method, null], try_sync);
        self.emit(Opcode::LoadFalse, &[from_sync]);
        self.ir.jump(have_method);

        self.ir.bind(try_sync);
        let sym_it = self.alloc()?;
        self.get_id(sym_it, sym, "iterator")?;
        self.emit(Opcode::GetByVal, &[method, iterable, sym_it]);
        self.emit(Opcode::LoadTrue, &[from_sync]);

        self.ir.bind(have_method);
        self.call_registers(iterator, method, Some(iterable), &[])?;
        self.require_object(iterator, "Async iterator must return an object")?;
        self.get_id(next, iterator, "next")?;
        self.emit(Opcode::LoadTrue, &[done]);
        self.release(mark);
        Ok((iterator, next, done, from_sync))
    }

    fn async_iterator_close(
        &mut self,
        iterator: u8,
        done: u8,
        suppress_errors: bool,
        span_start: u32,
    ) -> Result<()> {
        let mark = self.mark();
        let skip = self.ir.label();
        self.ir.branch(Opcode::JTrue, &[done], skip);

        let try_start = self.ir.label();
        let try_end = self.ir.label();
        let caught = self.ir.label();
        let exc = self.alloc()?;

        if suppress_errors {
            self.ir.bind(try_start);
        }
        let close_fn = self.alloc()?;
        self.get_id(close_fn, iterator, "return")?;
        let undef = self.alloc()?;
        let null = self.alloc()?;
        self.emit(Opcode::LoadUndef, &[undef]);
        self.emit(Opcode::LoadNull, &[null]);
        self.ir.branch(Opcode::JStrictEq, &[close_fn, undef], skip);
        self.ir.branch(Opcode::JStrictEq, &[close_fn, null], skip);
        let raw_closed = self.alloc()?;
        self.call_registers(raw_closed, close_fn, Some(iterator), &[])?;
        let closed = self.alloc()?;
        self.emit_suspend_reg_mode(raw_closed, closed, span_start, true)?;
        if !suppress_errors {
            self.require_object(closed, "Iterator return result is not an object")?;
        }
        if suppress_errors {
            self.ir.bind(try_end);
            self.ir.jump(skip);
            self.ir.bind(caught);
            self.ir.handler(try_start, try_end, caught, exc);
        }
        self.ir.bind(skip);
        self.release(mark);
        Ok(())
    }

    /// Low-level generator suspension used by `yield*`: yields `val` and returns the raw
    /// resumed `(input, mode)` pair without immediately throwing or returning, so `yield*`
    /// can forward `.throw()` and `.return()` to the delegated inner iterator per ES2024 15.5.5.
    fn emit_yield_raw(
        &mut self,
        val: u8,
        out_input: u8,
        out_mode: u8,
        span_start: u32,
        is_async_gen: bool,
        pass_through_result: bool,
    ) -> Result<()> {
        let (outer_id, kind) = {
            let Some(r) = self.resumable.as_ref() else {
                return Err(CompileError::new("yield* outside generator"));
            };
            (r.outer_id, r.kind)
        };
        let mark = self.mark();
        let prev_span = self.ir.set_span(Some(span_start));

        let yield_val = if is_async_gen {
            let awaited = self.alloc()?;
            self.emit_suspend_reg_mode(val, awaited, span_start, true)?;
            awaited
        } else {
            val
        };

        let resume_label = self.ir.label();
        let state_num = self.resumable.as_mut().unwrap().add_resume(resume_label, false);
        let st = self.alloc()?;
        self.number(st, state_num as f64)?;
        self.store_synth(crate::scope::SynthId::ResumableState(outer_id), st)?;
        if pass_through_result {
            self.emit(Opcode::Ret, &[yield_val]);
        } else {
            let res = self.alloc()?;
            self.emit_iter_result(res, yield_val, false)?;
            self.emit(Opcode::Ret, &[res]);
        }

        self.ir.bind(resume_label);
        if kind == crate::scope::ResumableKind::Generator {
            let tag = self.alloc()?;
            self.number(tag, -2.0)?;
            self.store_synth(crate::scope::SynthId::ResumableState(outer_id), tag)?;
        }
        // r0 = input, r1 = mode (0/undef = next, 1 = throw, 2 = return)
        if kind == crate::scope::ResumableKind::AsyncGenerator {
            let two = self.alloc()?;
            self.number(two, 2.0)?;
            let not_ret = self.ir.label();
            let done_unwrap = self.ir.label();
            self.ir.branch(Opcode::JStrictNeq, &[1, two], not_ret);
            // ES2024 §27.6.3.7 AsyncGeneratorUnwrapYieldResumption:
            // Await resumptionValue.[[Value]] before entering yield*'s return handler.
            self.emit(Opcode::LoadZero, &[1]);
            let awaited = self.alloc()?;
            self.emit_suspend_reg_mode(0, awaited, span_start, true)?;
            self.mov(out_input, awaited);
            self.number(out_mode, 2.0)?;
            self.ir.jump(done_unwrap);
            self.ir.bind(not_ret);
            self.mov(out_input, 0);
            self.mov(out_mode, 1);
            self.emit(Opcode::LoadZero, &[1]);
            self.ir.bind(done_unwrap);
        } else {
            self.mov(out_input, 0);
            self.mov(out_mode, 1);
            self.emit(Opcode::LoadZero, &[1]);
        }
        self.ir.set_span(prev_span);
        self.release(mark);
        Ok(())
    }

    /// Lower ES2024 `yield* expr` for both synchronous `function*` and `async function*`.
    pub(crate) fn emit_yield_star(
        &mut self,
        arg: &Expression<'a>,
        dst: u8,
        span_start: u32,
    ) -> Result<()> {
        let kind = self
            .resumable
            .as_ref()
            .map(|r| r.kind)
            .ok_or_else(|| CompileError::new("yield* outside generator"))?;
        if !matches!(
            kind,
            crate::scope::ResumableKind::Generator | crate::scope::ResumableKind::AsyncGenerator
        ) {
            return Err(CompileError::new("yield* outside generator"));
        }
        let is_async_gen = kind == crate::scope::ResumableKind::AsyncGenerator;
        let spill_mark = self.spill_mark();
        let mark = self.mark();

        let iterable = self.alloc()?;
        self.expr_into(arg, iterable)?;

        let iter_s = self.alloc_spill_slot();
        let next_s = self.alloc_spill_slot();
        let sync_s = self.alloc_spill_slot();
        let rec_val_s = self.alloc_spill_slot();
        let rec_mode_s = self.alloc_spill_slot();

        if is_async_gen {
            let (iterator, next, _done, from_sync) = self.open_async_iterator(iterable)?;
            self.store_spill(iter_s, iterator)?;
            self.store_spill(next_s, next)?;
            self.store_spill(sync_s, from_sync)?;
        } else {
            let (iterator, next, _done) = self.open_iterator(iterable)?;
            self.store_spill(iter_s, iterator)?;
            self.store_spill(next_s, next)?;
            let f_false = self.alloc()?;
            self.emit(Opcode::LoadFalse, &[f_false]);
            self.store_spill(sync_s, f_false)?;
        }

        let init_val = self.alloc()?;
        self.emit(Opcode::LoadUndef, &[init_val]);
        self.store_spill(rec_val_s, init_val)?;
        let init_mode = self.alloc()?;
        self.emit(Opcode::LoadZero, &[init_mode]);
        self.store_spill(rec_mode_s, init_mode)?;
        self.release(mark);

        let loop_head = self.ir.label();
        let do_throw = self.ir.label();
        let do_return = self.ir.label();
        let check_result = self.ir.label();
        let done_label = self.ir.label();

        // Spill slot for inner iterator result when converging from next / throw paths.
        let inner_res_s = self.alloc_spill_slot();

        self.ir.bind(loop_head);
        let step_mark = self.mark();
        let mode = self.alloc()?;
        self.load_spill(mode, rec_mode_s)?;
        let tag = self.alloc()?;
        self.number(tag, 1.0)?;
        self.ir.branch(Opcode::JStrictEq, &[mode, tag], do_throw);
        self.number(tag, 2.0)?;
        self.ir.branch(Opcode::JStrictEq, &[mode, tag], do_return);

        // Normal path: innerResult = iterator.next(received)
        {
            let cur_iter = self.alloc()?;
            let cur_next = self.alloc()?;
            let cur_val = self.alloc()?;
            self.load_spill(cur_iter, iter_s)?;
            self.load_spill(cur_next, next_s)?;
            self.load_spill(cur_val, rec_val_s)?;
            let raw_res = self.alloc()?;
            self.call_registers(raw_res, cur_next, Some(cur_iter), &[cur_val])?;
            let res = if is_async_gen {
                let awaited = self.alloc()?;
                self.emit_suspend_reg_mode(raw_res, awaited, span_start, true)?;
                awaited
            } else {
                raw_res
            };
            self.store_spill(inner_res_s, res)?;
            self.ir.jump(check_result);
        }

        // Throw path: forward .throw(received) to inner iterator
        self.ir.bind(do_throw);
        {
            let t_mark = self.mark();
            let cur_iter = self.alloc()?;
            self.load_spill(cur_iter, iter_s)?;
            let throw_fn = self.alloc()?;
            self.get_id(throw_fn, cur_iter, "throw")?;
            let undef = self.alloc()?;
            let null = self.alloc()?;
            self.emit(Opcode::LoadUndef, &[undef]);
            self.emit(Opcode::LoadNull, &[null]);
            let no_throw = self.ir.label();
            self.ir.branch(Opcode::JStrictEq, &[throw_fn, undef], no_throw);
            self.ir.branch(Opcode::JStrictEq, &[throw_fn, null], no_throw);

            let cur_val = self.alloc()?;
            self.load_spill(cur_val, rec_val_s)?;
            let raw_res = self.alloc()?;
            self.call_registers(raw_res, throw_fn, Some(cur_iter), &[cur_val])?;
            let res = if is_async_gen {
                let awaited = self.alloc()?;
                self.emit_suspend_reg_mode(raw_res, awaited, span_start, true)?;
                awaited
            } else {
                raw_res
            };
            self.store_spill(inner_res_s, res)?;
            self.ir.jump(check_result);

            // Inner iterator lacks `throw`: close it cleanly if `return` exists, then throw TypeError.
            self.ir.bind(no_throw);
            let close_iter = self.alloc()?;
            self.load_spill(close_iter, iter_s)?;
            let f_done = self.alloc()?;
            self.emit(Opcode::LoadFalse, &[f_done]);
            if is_async_gen {
                self.async_iterator_close(close_iter, f_done, false, span_start)?;
            } else {
                self.iterator_close(close_iter, f_done, false)?;
            }
            self.throw_error(
                "TypeError",
                "The iterator does not provide a 'throw' method",
            )?;
            self.release(t_mark);
        }

        // Return path: forward .return(received) to inner iterator
        self.ir.bind(do_return);
        {
            let r_mark = self.mark();
            let cur_iter = self.alloc()?;
            self.load_spill(cur_iter, iter_s)?;
            let ret_fn = self.alloc()?;
            self.get_id(ret_fn, cur_iter, "return")?;
            let undef = self.alloc()?;
            let null = self.alloc()?;
            self.emit(Opcode::LoadUndef, &[undef]);
            self.emit(Opcode::LoadNull, &[null]);
            let no_ret = self.ir.label();
            self.ir.branch(Opcode::JStrictEq, &[ret_fn, undef], no_ret);
            self.ir.branch(Opcode::JStrictEq, &[ret_fn, null], no_ret);

            let cur_val = self.alloc()?;
            self.load_spill(cur_val, rec_val_s)?;
            let raw_res = self.alloc()?;
            self.call_registers(raw_res, ret_fn, Some(cur_iter), &[cur_val])?;
            let res = if is_async_gen {
                let awaited = self.alloc()?;
                self.emit_suspend_reg_mode(raw_res, awaited, span_start, true)?;
                awaited
            } else {
                raw_res
            };
            self.require_object(res, "Iterator result is not an object")?;
            let is_done = self.alloc()?;
            self.get_id(is_done, res, "done")?;
            let ret_not_done = self.ir.label();
            self.ir.branch(Opcode::JFalse, &[is_done], ret_not_done);
            let ret_val = self.alloc()?;
            self.get_id(ret_val, res, "value")?;
            if is_async_gen {
                let is_sync = self.alloc()?;
                self.load_spill(is_sync, sync_s)?;
                let skip_u = self.ir.label();
                self.ir.branch(Opcode::JFalse, &[is_sync], skip_u);
                let unw = self.alloc()?;
                self.emit_suspend_reg_mode(ret_val, unw, span_start, true)?;
                self.mov(ret_val, unw);
                self.ir.bind(skip_u);
            }
            self.abrupt(crate::lower::Abrupt::Return, Some(ret_val))?;

            // Inner `return()` returned `{ done: false, value }` (e.g., yield inside inner finally):
            // yield that result and continue delegating!
            self.ir.bind(ret_not_done);
            let next_in = self.alloc()?;
            let next_mode = self.alloc()?;
            if is_async_gen {
                let y_val = self.alloc()?;
                self.get_id(y_val, res, "value")?;
                let is_sync = self.alloc()?;
                self.load_spill(is_sync, sync_s)?;
                let skip_u = self.ir.label();
                self.ir.branch(Opcode::JFalse, &[is_sync], skip_u);
                let unw = self.alloc()?;
                self.emit_suspend_reg_mode(y_val, unw, span_start, true)?;
                self.mov(y_val, unw);
                self.ir.bind(skip_u);
                self.emit_yield_raw(y_val, next_in, next_mode, span_start, false, false)?;
            } else {
                self.emit_yield_raw(res, next_in, next_mode, span_start, false, true)?;
            }
            self.store_spill(rec_val_s, next_in)?;
            self.store_spill(rec_mode_s, next_mode)?;
            self.ir.jump(loop_head);

            self.ir.bind(no_ret);
            let cur_val2 = self.alloc()?;
            self.load_spill(cur_val2, rec_val_s)?;
            let final_ret = if is_async_gen {
                let awaited = self.alloc()?;
                self.emit_suspend_reg_mode(cur_val2, awaited, span_start, true)?;
                awaited
            } else {
                cur_val2
            };
            self.abrupt(crate::lower::Abrupt::Return, Some(final_ret))?;
            self.release(r_mark);
        }

        // Common check for next / throw inner result
        self.ir.bind(check_result);
        {
            let c_mark = self.mark();
            let res = self.alloc()?;
            self.load_spill(res, inner_res_s)?;
            self.require_object(res, "Iterator result is not an object")?;
            let is_done = self.alloc()?;
            self.get_id(is_done, res, "done")?;
            let not_done = self.ir.label();
            self.ir.branch(Opcode::JFalse, &[is_done], not_done);
            self.get_id(dst, res, "value")?;
            if is_async_gen {
                let is_sync = self.alloc()?;
                self.load_spill(is_sync, sync_s)?;
                let skip_u = self.ir.label();
                self.ir.branch(Opcode::JFalse, &[is_sync], skip_u);
                let unw = self.alloc()?;
                self.emit_suspend_reg_mode(dst, unw, span_start, true)?;
                self.mov(dst, unw);
                self.ir.bind(skip_u);
            }
            self.ir.jump(done_label);

            self.ir.bind(not_done);
            let next_in = self.alloc()?;
            let next_mode = self.alloc()?;
            if is_async_gen {
                let y_val = self.alloc()?;
                self.get_id(y_val, res, "value")?;
                let is_sync = self.alloc()?;
                self.load_spill(is_sync, sync_s)?;
                let skip_u = self.ir.label();
                self.ir.branch(Opcode::JFalse, &[is_sync], skip_u);
                let t_start = self.ir.label();
                let t_end = self.ir.label();
                let t_catch = self.ir.label();
                let t_exc = self.alloc()?;
                self.ir.bind(t_start);
                let unw = self.alloc()?;
                self.emit_suspend_reg_mode(y_val, unw, span_start, true)?;
                self.mov(y_val, unw);
                self.ir.bind(t_end);
                self.ir.jump(skip_u);
                self.ir.bind(t_catch);
                self.ir.handler(t_start, t_end, t_catch, t_exc);
                let exc_slot = self.spill(t_exc)?;
                let ci = self.alloc()?;
                self.load_spill(ci, iter_s)?;
                let f_done = self.alloc()?;
                self.emit(Opcode::LoadFalse, &[f_done]);
                self.async_iterator_close(ci, f_done, true, span_start)?;
                let rethrow = self.alloc()?;
                self.load_spill(rethrow, exc_slot)?;
                self.emit(Opcode::Throw, &[rethrow]);
                self.ir.bind(skip_u);
                self.emit_yield_raw(y_val, next_in, next_mode, span_start, false, false)?;
            } else {
                self.emit_yield_raw(res, next_in, next_mode, span_start, false, true)?;
            }
            self.store_spill(rec_val_s, next_in)?;
            self.store_spill(rec_mode_s, next_mode)?;
            self.ir.jump(loop_head);
            self.release(c_mark);
        }

        self.ir.bind(done_label);
        self.release(step_mark);
        self.release_spill(spill_mark);
        Ok(())
    }

    // @ref LLP 0005.003#step-1--reverse-pipeline-direct-lowering-green-at-every-step — ordinary returns share AsyncRun's synchronous completion inside the rejection handler.
    pub(crate) fn complete_async_return(&mut self, value: u8) -> Result<()> {
        let ctor = self.alloc()?;
        self.get_global(ctor, "Promise")?;
        let resolve = self.alloc()?;
        self.get_id(resolve, ctor, "resolve")?;
        let result = self.alloc()?;
        self.emit(Opcode::CallThis1, &[result, resolve, ctor, value]);
        self.emit(Opcode::Ret, &[result]);
        Ok(())
    }

    /// Compile the shared `async` Promise driver helpers (`AsyncRun`, `AsyncExecutor`, `AsyncStep`, `AsyncFulfilled`, `AsyncRejected`).
    pub(crate) fn compile_async_helper(&mut self, unit: Unit<'a>) -> Result<()> {
        let helpers = self.analysis.async_helpers.unwrap();
        match unit {
            Unit::AsyncRun => {
                // Run the first step before constructing the executor. The driver
                // stores -1 on completion and a positive state on suspension.
                let try_start = self.ir.label();
                let try_end = self.ir.label();
                let caught = self.ir.label();
                let not_done = self.ir.label();
                let exc = self.alloc()?;
                let undef = self.alloc()?;
                let zero = self.alloc()?;
                self.emit(Opcode::LoadUndef, &[undef]);
                self.emit(Opcode::LoadZero, &[zero]);

                let state_cell = self.alloc()?;
                self.emit(Opcode::GetUpval, &[state_cell, 0]);
                self.ir.bind(try_start);
                let val = self.alloc()?;
                self.emit(Opcode::Call2, &[val, 0, undef, zero]);
                let state = self.alloc()?;
                self.emit(Opcode::LoadCell, &[state, state_cell]);
                self.ir.branch(Opcode::JStrictNeqI8, &[state, COMPLETED as u8], not_done);
                let after_value = self.mark();
                self.complete_async_return(val)?;
                self.ir.bind(try_end);

                self.ir.bind(not_done);
                // Only a suspension needs callbacks for subsequent steps.
                self.release(after_value);
                let base = self.alloc_n(3)?;
                let executor = base + 2;
                let [a, b] = (self.fn_base + helpers.executor).to_le_bytes();
                self.emit(Opcode::NewClosure, &[executor, a, b, 3]);
                self.emit(Opcode::SetClosureUpval, &[executor, 0, 0]);
                self.emit(Opcode::SetClosureUpval, &[executor, 1, state_cell]);
                self.emit(Opcode::SetClosureUpval, &[executor, 2, val]);
                self.get_global(base, "Promise")?;
                self.emit(Opcode::LoadUndef, &[base + 1]);
                let res_pend = self.alloc()?;
                self.emit(Opcode::Construct, &[res_pend, base, 1]);
                self.emit(Opcode::Ret, &[res_pend]);

                self.ir.bind(caught);
                self.ir.handler(try_start, try_end, caught, exc);
                self.release(after_value);
                let p_ctor2 = self.alloc()?;
                self.get_global(p_ctor2, "Promise")?;
                let rej_fn = self.alloc()?;
                self.get_id(rej_fn, p_ctor2, "reject")?;
                let res_rej = self.alloc()?;
                self.emit(Opcode::CallThis1, &[res_rej, rej_fn, p_ctor2, exc]);
                self.emit(Opcode::Ret, &[res_rej]);
            }
            Unit::AsyncExecutor => {
                // fn(resolve: r0, reject: r1), captures [driver, state_cell, first_val]
                let driver = self.alloc()?;
                let state_cell = self.alloc()?;
                let first_val = self.alloc()?;
                self.emit(Opcode::GetUpval, &[driver, 0]);
                self.emit(Opcode::GetUpval, &[state_cell, 1]);
                self.emit(Opcode::GetUpval, &[first_val, 2]);

                let fulfilled = self.alloc()?;
                let [a, b] = (self.fn_base + helpers.step).to_le_bytes();
                self.emit(Opcode::NewClosure, &[fulfilled, a, b, 6]);
                self.emit(Opcode::SetClosureUpval, &[fulfilled, 0, driver]);
                // Initialize the cell before the self capture publishes the closure.
                self.emit(Opcode::SetClosureUpval, &[fulfilled, 5, state_cell]);
                self.emit(Opcode::SetClosureUpval, &[fulfilled, 1, fulfilled]);
                self.emit(Opcode::SetClosureUpval, &[fulfilled, 3, 0]); // resolve
                self.emit(Opcode::SetClosureUpval, &[fulfilled, 4, 1]); // reject

                let rejected = self.alloc()?;
                let [ra, rb] = (self.fn_base + helpers.rejected).to_le_bytes();
                self.emit(Opcode::NewClosure1, &[rejected, ra, rb, fulfilled]);
                self.emit(Opcode::SetClosureUpval, &[fulfilled, 2, rejected]);

                let ign = self.alloc()?;
                self.call_builtin(ign, 572, &[first_val, fulfilled, rejected])?;
                self.emit(Opcode::RetUndef, &[]);
            }
            Unit::AsyncStep => {
                // fn(val: r0, mode?: r1), upvals: 0=driver, 1=fulfilled(self), 2=rejected, 3=resolve, 4=reject, 5=state_cell
                // Invoked directly as onFulfilled(val) (argc=1 -> r1=undefined -> mode=0) or by
                // AsyncRejected(e) as step(e, 1) (r1=1 -> mode=1), eliminating an entire wrapper
                // closure + JS call frame on every awaited microtask!
                let driver = self.alloc()?;
                let fulfilled = self.alloc()?;
                let rejected = self.alloc()?;
                let resolve = self.alloc()?;
                let reject = self.alloc()?;
                let state_cell = self.alloc()?;
                self.emit(Opcode::GetUpval, &[driver, 0]);
                self.emit(Opcode::GetUpval, &[fulfilled, 1]);
                self.emit(Opcode::GetUpval, &[rejected, 2]);
                self.emit(Opcode::GetUpval, &[resolve, 3]);
                self.emit(Opcode::GetUpval, &[reject, 4]);
                self.emit(Opcode::GetUpval, &[state_cell, 5]);

                let has_mode = self.ir.label();
                self.ir.branch(Opcode::JStrictEqI8, &[1, 1], has_mode);
                self.emit(Opcode::LoadZero, &[1]);
                self.ir.bind(has_mode);

                let try_start = self.ir.label();
                let try_end = self.ir.label();
                let caught = self.ir.label();
                let not_done = self.ir.label();
                let exc = self.alloc()?;

                self.ir.bind(try_start);
                // Keep the driver in capture zero for stack reconstruction.
                // Its register precedes the callbacks and is dead after the call.
                let val = driver;
                self.emit(Opcode::Call2, &[val, driver, 0, 1]);
                let state = self.alloc()?;
                self.emit(Opcode::LoadCell, &[state, state_cell]);
                self.ir.branch(Opcode::JStrictNeqI8, &[state, COMPLETED as u8], not_done);
                let ign = self.alloc()?;
                self.emit(Opcode::Call1, &[ign, resolve, val]);
                self.emit(Opcode::RetUndef, &[]);

                self.ir.bind(not_done);
                self.call_builtin(ign, 572, &[val, fulfilled, rejected])?;
                self.emit(Opcode::RetUndef, &[]);
                self.ir.bind(try_end);

                self.ir.bind(caught);
                self.ir.handler(try_start, try_end, caught, exc);
                self.emit(Opcode::Call1, &[ign, reject, exc]);
                self.emit(Opcode::RetUndef, &[]);
            }
            Unit::AsyncFulfilled | Unit::AsyncRejected => {
                // Both kinds of step take (value, mode). The fulfilled path
                // normally invokes the step directly with mode omitted.
                let step = self.alloc()?;
                self.emit(Opcode::GetUpval, &[step, 0]);
                let mode = self.alloc()?;
                if matches!(unit, Unit::AsyncFulfilled) {
                    self.emit(Opcode::LoadZero, &[mode]);
                } else {
                    self.number(mode, 1.0)?;
                }
                let ign = self.alloc()?;
                self.emit(Opcode::Call2, &[ign, step, 0, mode]);
                self.emit(Opcode::RetUndef, &[]);
            }
            _ => unreachable!(),
        }
        Ok(())
    }
}
