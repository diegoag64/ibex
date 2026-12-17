//! The optional standalone SQLite host. No VM pointers survive a host call.
//! @ref LLP 0019.003#41-file-io — a prepared statement owns a single live SQLite cursor.

use super::{alloc_str_val, alloc_u8_array, extract_bytes, set_prop, throw_io};
use ibex_heap::{CellHeader, CellKind, ElementsKind};
use ibex_value::Value;
use ibex_vm::{
    Vm,
    array::{alloc_array, array_get, array_len, array_push},
    bigint::{BigIntVal, alloc_bigint, read_bigint},
    coerce::to_string_val,
    stack_trace::make_error_with_proto,
};
use rusqlite::{Connection, OpenFlags, config::DbConfig, ffi, types::Value as Sql};
use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    ffi::{CStr, CString, c_char},
    ptr::{self, NonNull},
    time::Duration,
};

const OPEN: u16 = 70;
const CLOSE: u16 = 71;
const EXEC: u16 = 72;
const PREPARE: u16 = 73;
const INFO: u16 = 74;
const BIND: u16 = 75;
const RUN: u16 = 76;
const NEXT: u16 = 77;
const RESET: u16 = 78;
const CONFIG: u16 = 79;

pub(super) const OPS: &[(&str, u16)] = &[
    ("sqliteOpen", OPEN),
    ("sqliteClose", CLOSE),
    ("sqliteExec", EXEC),
    ("sqlitePrepare", PREPARE),
    ("sqliteInfo", INFO),
    ("sqliteBind", BIND),
    ("sqliteRun", RUN),
    ("sqliteNext", NEXT),
    ("sqliteReset", RESET),
    ("sqliteConfig", CONFIG),
];

thread_local! {
    static DBS: RefCell<HashMap<u32, Database>> = RefCell::new(HashMap::new());
    static NEXT_ID: Cell<u32> = const { Cell::new(1) };
}

pub fn reset_sqlite_conns() {
    DBS.with_borrow_mut(HashMap::clear);
}

pub(super) fn has_open_databases() -> bool {
    DBS.with_borrow(|dbs| !dbs.is_empty())
}

fn new_id() -> Result<u32, Failure> {
    NEXT_ID.with(|next| {
        let id = next.get();
        next.set(
            id.checked_add(1)
                .ok_or_else(|| Failure::state("SQLite handles exhausted"))?,
        );
        Ok(id)
    })
}

struct Database {
    // Fields drop in declaration order. Finalize every cursor before closing its connection.
    statements: HashMap<u32, Statement>,
    conn: Connection,
}

// rusqlite::Rows borrows its Statement for one Rust call. Here repeated JS next()
// calls must step the same cursor. Only Database owns these, on its creating thread.
struct Statement(NonNull<ffi::sqlite3_stmt>);

impl Drop for Statement {
    fn drop(&mut self) {
        // SAFETY: unique handle returned by prepare_v2, connection still alive.
        unsafe {
            ffi::sqlite3_finalize(self.0.as_ptr());
        }
    }
}

struct Failure {
    message: String,
    errno: Option<i32>,
}

impl Failure {
    fn state(message: &str) -> Self {
        Self {
            message: message.into(),
            errno: None,
        }
    }

    fn throw(self, vm: &mut Vm) -> Value {
        let err = throw_io(vm, &self.message);
        let mut scope = vm.root_scope();
        let root = scope.vm().push_root(err);
        let code = if let Some(n) = self.errno {
            let _ = set_prop(scope.vm(), root, "errcode", Value::from_i32(n));
            // SAFETY: sqlite3_errstr returns a static NUL-terminated string.
            let desc = unsafe { CStr::from_ptr(ffi::sqlite3_errstr(n)) }.to_string_lossy();
            if let Ok(value) = alloc_str_val(scope.vm(), &desc) {
                let _ = set_prop(scope.vm(), root, "errstr", value);
            }
            "ERR_SQLITE_ERROR"
        } else {
            "ERR_INVALID_STATE"
        };
        if let Ok(value) = alloc_str_val(scope.vm(), code) {
            let _ = set_prop(scope.vm(), root, "code", value);
        }
        scope.vm().root_at(root)
    }
}

impl From<rusqlite::Error> for Failure {
    fn from(err: rusqlite::Error) -> Self {
        Self {
            errno: err.sqlite_error().map(|e| e.extended_code),
            message: err.to_string(),
        }
    }
}

// SAFETY: non-null pointers must refer to SQLite C strings valid through this copy.
unsafe fn text(ptr: *const c_char) -> Sql {
    if ptr.is_null() {
        Sql::Null
    } else {
        Sql::Text(
            unsafe { CStr::from_ptr(ptr) }
                .to_string_lossy()
                .into_owned(),
        )
    }
}

impl Database {
    fn open(
        path: &str,
        readonly: bool,
        foreign_keys: bool,
        double_quotes: bool,
        timeout: u32,
        defensive: bool,
    ) -> Result<Self, Failure> {
        let flags = if readonly {
            OpenFlags::SQLITE_OPEN_READ_ONLY
        } else {
            OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_CREATE
        };
        let conn = Connection::open_with_flags(
            path,
            flags | OpenFlags::SQLITE_OPEN_NO_MUTEX | OpenFlags::SQLITE_OPEN_URI,
        )?;
        conn.busy_timeout(Duration::from_millis(timeout.min(i32::MAX as u32) as u64))?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_ENABLE_FKEY, foreign_keys)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DML, double_quotes)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DQS_DDL, double_quotes)?;
        conn.set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, defensive)?;
        Ok(Self {
            statements: HashMap::new(),
            conn,
        })
    }

    fn config(&self, name: &str, value: Option<f64>) -> Result<Reply, Failure> {
        let key = match name {
            "defensive" => {
                self.conn
                    .set_db_config(DbConfig::SQLITE_DBCONFIG_DEFENSIVE, value == Some(1.0))?;
                return Ok(Reply::Empty);
            }
            "length" => ffi::SQLITE_LIMIT_LENGTH,
            "sqlLength" => ffi::SQLITE_LIMIT_SQL_LENGTH,
            "column" => ffi::SQLITE_LIMIT_COLUMN,
            "exprDepth" => ffi::SQLITE_LIMIT_EXPR_DEPTH,
            "compoundSelect" => ffi::SQLITE_LIMIT_COMPOUND_SELECT,
            "vdbeOp" => ffi::SQLITE_LIMIT_VDBE_OP,
            "functionArg" => ffi::SQLITE_LIMIT_FUNCTION_ARG,
            "attach" => ffi::SQLITE_LIMIT_ATTACHED,
            "likePatternLength" => ffi::SQLITE_LIMIT_LIKE_PATTERN_LENGTH,
            "variableNumber" => ffi::SQLITE_LIMIT_VARIABLE_NUMBER,
            "triggerDepth" => ffi::SQLITE_LIMIT_TRIGGER_DEPTH,
            _ => return Err(Failure::state("Unknown SQLite limit")),
        };
        // SAFETY: SQLite applies the limit on the borrowed connection. A
        // negative argument only reads it, oversized values clamp to the cap.
        let previous =
            unsafe { ffi::sqlite3_limit(self.conn.handle(), key, value.map_or(-1, |n| n as i32)) };
        Ok(Reply::Scalar(Sql::Integer(previous.into())))
    }

    fn check(&self, rc: i32) -> Result<(), Failure> {
        if rc == ffi::SQLITE_OK {
            return Ok(());
        }
        // SAFETY: read and copy the error before any further use of this connection.
        unsafe {
            let db = self.conn.handle();
            Err(Failure {
                errno: Some(ffi::sqlite3_extended_errcode(db)),
                message: CStr::from_ptr(ffi::sqlite3_errmsg(db))
                    .to_string_lossy()
                    .into_owned(),
            })
        }
    }

    fn exec(&self, sql: &str) -> Result<(), Failure> {
        let sql = CString::new(sql).map_err(|_| Failure::state("NUL byte in SQL"))?;
        // SAFETY: connection and SQL live through exec, no callback into JS.
        self.check(unsafe {
            ffi::sqlite3_exec(
                self.conn.handle(),
                sql.as_ptr(),
                None,
                ptr::null_mut(),
                ptr::null_mut(),
            )
        })
    }

    fn prepare(&mut self, sql: &str) -> Result<Vec<Sql>, Failure> {
        let id = new_id()?;
        let len = i32::try_from(sql.len()).map_err(|_| Failure::state("SQL too long"))?;
        let mut raw = ptr::null_mut();
        // SAFETY: explicit byte count. SQLite owns the statement's SQL after prepare_v2.
        self.check(unsafe {
            ffi::sqlite3_prepare_v2(
                self.conn.handle(),
                sql.as_ptr().cast(),
                len,
                &mut raw,
                ptr::null_mut(),
            )
        })?;
        let stmt = Statement(
            NonNull::new(raw).ok_or_else(|| Failure::state("statement has been finalized"))?,
        );
        let mut result = vec![Sql::Integer(id.into())];
        // SAFETY: one-based SQLite parameter indices, names copied while stmt is live.
        unsafe {
            for i in 1..=ffi::sqlite3_bind_parameter_count(raw) {
                result.push(text(ffi::sqlite3_bind_parameter_name(raw, i)));
            }
        }
        self.statements.insert(id, stmt);
        Ok(result)
    }

    fn info(&self, id: u32, key: &str) -> Result<Reply, Failure> {
        if id == 0 && key == "transaction" {
            return Ok(Reply::Flag(!self.conn.is_autocommit()));
        }
        if id == 0 {
            let name = CString::new(key.strip_prefix("location:").unwrap_or(key))
                .map_err(|_| Failure::state("Invalid database name"))?;
            // SAFETY: copy before another SQLite call can change attached databases.
            let path = unsafe { text(ffi::sqlite3_db_filename(self.conn.handle(), name.as_ptr())) };
            return Ok(Reply::Scalar(match path {
                Sql::Text(s) if s.is_empty() => Sql::Null,
                path => path,
            }));
        }
        let raw = self.statement(id)?;
        // SAFETY: the statement is live for this borrow. Copy SQLite metadata before
        // any step/reset and release the one caller-owned expanded SQL string.
        unsafe {
            match key {
                "source" => Ok(Reply::Scalar(text(ffi::sqlite3_sql(raw)))),
                "expanded" => {
                    let s = ffi::sqlite3_expanded_sql(raw);
                    let value = text(s);
                    ffi::sqlite3_free(s.cast());
                    Ok(Reply::Scalar(value))
                }
                _ => {
                    let mut fields = Vec::new();
                    for i in 0..ffi::sqlite3_column_count(raw) {
                        fields.push(text(ffi::sqlite3_column_name(raw, i)));
                        if key == "columns" {
                            fields.push(text(ffi::sqlite3_column_origin_name(raw, i)));
                            fields.push(text(ffi::sqlite3_column_database_name(raw, i)));
                            fields.push(text(ffi::sqlite3_column_table_name(raw, i)));
                            fields.push(text(ffi::sqlite3_column_decltype(raw, i)));
                        }
                    }
                    Ok(Reply::List(fields))
                }
            }
        }
    }

    fn statement(&self, id: u32) -> Result<*mut ffi::sqlite3_stmt, Failure> {
        self.statements
            .get(&id)
            .map(|stmt| stmt.0.as_ptr())
            .ok_or_else(|| Failure::state("statement has been finalized"))
    }

    fn bind(&self, id: u32, params: &[Sql]) -> Result<(), Failure> {
        let stmt = self.statement(id)?;
        // SAFETY: stmt stays in self throughout. TRANSIENT asks SQLite to copy
        // inputs now, including views with a byte offset and empty blobs.
        unsafe {
            ffi::sqlite3_reset(stmt);
            self.check(ffi::sqlite3_clear_bindings(stmt))?;
            for (index, val) in params.iter().enumerate() {
                let i = (index + 1) as i32;
                self.check(match val {
                    Sql::Null => ffi::sqlite3_bind_null(stmt, i),
                    Sql::Integer(n) => ffi::sqlite3_bind_int64(stmt, i, *n),
                    Sql::Real(n) => ffi::sqlite3_bind_double(stmt, i, *n),
                    Sql::Text(s) => ffi::sqlite3_bind_text64(
                        stmt,
                        i,
                        s.as_ptr().cast(),
                        s.len() as u64,
                        ffi::SQLITE_TRANSIENT(),
                        ffi::SQLITE_UTF8 as u8,
                    ),
                    Sql::Blob(b) => ffi::sqlite3_bind_blob64(
                        stmt,
                        i,
                        b.as_ptr().cast(),
                        b.len() as u64,
                        ffi::SQLITE_TRANSIENT(),
                    ),
                })?;
            }
        }
        Ok(())
    }

    fn step(&self, id: u32, op: u16) -> Result<Reply, Failure> {
        let stmt = self.statement(id)?;
        // SAFETY: stmt stays live under this connection borrow. No JS calls
        // until the row has been copied and all SQLite borrows have ended.
        unsafe {
            if op == RESET {
                self.check(ffi::sqlite3_reset(stmt))?;
                return Ok(Reply::Empty);
            }
            let rc = ffi::sqlite3_step(stmt);
            if !matches!(rc, ffi::SQLITE_ROW | ffi::SQLITE_DONE) {
                let error = self.check(rc);
                ffi::sqlite3_reset(stmt);
                error?;
            }
            if op == RUN {
                // Reset completes writes with RETURNING before reading changes.
                self.check(ffi::sqlite3_reset(stmt))?;
                return Ok(Reply::List(vec![
                    Sql::Integer(self.conn.changes() as i64),
                    Sql::Integer(self.conn.last_insert_rowid()),
                ]));
            }
            if rc == ffi::SQLITE_DONE {
                self.check(ffi::sqlite3_reset(stmt))?;
                return Ok(Reply::Empty);
            }
            let mut row = Vec::new();
            for i in 0..ffi::sqlite3_column_count(stmt) {
                let kind = ffi::sqlite3_column_type(stmt, i);
                row.push(match kind {
                    ffi::SQLITE_INTEGER => Sql::Integer(ffi::sqlite3_column_int64(stmt, i)),
                    ffi::SQLITE_FLOAT => Sql::Real(ffi::sqlite3_column_double(stmt, i)),
                    ffi::SQLITE_TEXT | ffi::SQLITE_BLOB => {
                        let data = if kind == ffi::SQLITE_TEXT {
                            ffi::sqlite3_column_text(stmt, i)
                        } else {
                            ffi::sqlite3_column_blob(stmt, i).cast()
                        };
                        let size = ffi::sqlite3_column_bytes(stmt, i) as usize;
                        // SQLite can return a null pointer for a zero-length blob.
                        let bytes = if size == 0 {
                            &[][..]
                        } else if data.is_null() {
                            return Err(Failure::state("Cannot read SQLite column"));
                        } else {
                            std::slice::from_raw_parts(data, size)
                        };
                        if kind == ffi::SQLITE_TEXT {
                            Sql::Text(String::from_utf8_lossy(bytes).into_owned())
                        } else {
                            Sql::Blob(bytes.to_vec())
                        }
                    }
                    _ => Sql::Null,
                });
            }
            Ok(Reply::List(row))
        }
    }
}

fn params(vm: &mut Vm, values: Value) -> Result<Vec<Sql>, Value> {
    let Some(ptr) = values.as_ptr().filter(|_| values.is_object()) else {
        return Err(throw_io(vm, "Expected SQLite parameter array"));
    };
    // SAFETY: check kind before accessing array storage.
    if unsafe { (*(vm.heap.ptr_to_raw(ptr) as *const CellHeader)).kind() } != Some(CellKind::Array)
    {
        return Err(throw_io(vm, "Expected SQLite parameter array"));
    }
    let len = array_len(vm, ptr);
    if len > 32_767 {
        return Err(throw_io(vm, "Too many SQLite parameters"));
    }
    let mut scope = vm.root_scope();
    let root = scope.root(values);
    let mut result = Vec::with_capacity(len);
    for i in 0..len {
        let ptr = scope.get(root).as_ptr().unwrap();
        let vm = scope.vm();
        let val = array_get(vm, ptr, i);
        result.push(if val.is_null() {
            Sql::Null
        } else if val.is_bigint() {
            Sql::Integer(
                read_bigint(vm, val.as_ptr().unwrap())
                    .to_i64_exact()
                    .ok_or_else(|| throw_io(vm, "BigInt value is too large to bind"))?,
            )
        } else if let Some(n) = val.as_f64() {
            Sql::Real(n)
        } else if val.is_string() {
            Sql::Text(to_string_val(vm, val)?)
        } else {
            Sql::Blob(extract_bytes(vm, val)?)
        });
    }
    Ok(result)
}

fn js_value(vm: &mut Vm, val: Sql, big: bool, check_range: bool) -> Result<Value, Value> {
    match val {
        Sql::Null => Ok(Value::NULL),
        Sql::Text(s) => alloc_str_val(vm, &s),
        Sql::Blob(bytes) => alloc_u8_array(vm, bytes),
        Sql::Real(n) => Ok(Value::from_f64(n)),
        Sql::Integer(n) if big => alloc_bigint(vm, &BigIntVal::from_i64(n))
            .map_err(|_| throw_io(vm, "Cannot allocate SQLite integer")),
        Sql::Integer(n) if check_range && n.unsigned_abs() >= (1 << 53) => {
            let err = make_error_with_proto(
                vm,
                vm.roots.intrinsics.range_error_proto,
                "RangeError",
                &format!("Value is too large to be represented as a JavaScript number: {n}"),
            );
            let mut scope = vm.root_scope();
            let root = scope.vm().push_root(err);
            let code = alloc_str_val(scope.vm(), "ERR_OUT_OF_RANGE")?;
            set_prop(scope.vm(), root, "code", code)?;
            Err(scope.vm().root_at(root))
        }
        Sql::Integer(n) => Ok(Value::from_f64(n as f64)),
    }
}

enum Reply {
    Empty,
    Flag(bool),
    Scalar(Sql),
    List(Vec<Sql>),
}

impl Reply {
    fn into_js(self, vm: &mut Vm, big: bool, check_range: bool) -> Result<Value, Value> {
        match self {
            Self::Empty => Ok(Value::UNDEFINED),
            Self::Flag(b) => Ok(if b { Value::TRUE } else { Value::FALSE }),
            Self::Scalar(val) => js_value(vm, val, false, false),
            Self::List(items) => {
                let arr = alloc_array(vm, items.len(), ElementsKind::PackedValues)
                    .map_err(|_| throw_io(vm, "Cannot allocate SQLite result"))?;
                let mut scope = vm.root_scope();
                let root = scope.root(Value::from_object(arr));
                for val in items {
                    let v = js_value(scope.vm(), val, big, check_range)?;
                    let p = scope.get(root).as_ptr().unwrap();
                    array_push(scope.vm(), p, v)
                        .map_err(|_| throw_io(scope.vm(), "Cannot append SQLite result"))?;
                }
                Ok(scope.get(root))
            }
        }
    }
}

pub fn dispatch_sqlite(vm: &mut Vm, args: &[Value], op: u16) -> Result<Value, Value> {
    let arg = |i: usize| args.get(i).copied().unwrap_or(Value::UNDEFINED);
    let number = |i| arg(i).as_f64().unwrap_or_default() as u32;
    let flag = |i| arg(i) == Value::TRUE;
    let (id, stmt) = (number(0), number(1));
    if op == OPEN {
        let path = to_string_val(vm, arg(0))?;
        let db = Database::open(&path, flag(1), flag(2), flag(3), number(4), flag(5))
            .map_err(|e| e.throw(vm))?;
        let id = new_id().map_err(|e| e.throw(vm))?;
        DBS.with_borrow_mut(|dbs| dbs.insert(id, db));
        return Ok(Value::from_f64(id.into()));
    }
    if op == INFO && id == 0 {
        return alloc_str_val(vm, rusqlite::version());
    }
    let text = match op {
        EXEC | PREPARE | CONFIG => to_string_val(vm, arg(1))?,
        INFO => to_string_val(vm, arg(2))?,
        _ => String::new(),
    };
    let values = if op == BIND {
        params(vm, arg(2))?
    } else {
        Vec::new()
    };
    let reply = DBS
        .with_borrow_mut(|dbs| {
            if op == CLOSE {
                if stmt == 0 {
                    dbs.remove(&id);
                } else if let Some(db) = dbs.get_mut(&id) {
                    db.statements.remove(&stmt);
                }
                return Ok(Reply::Empty);
            }
            let db = dbs
                .get_mut(&id)
                .ok_or_else(|| Failure::state("database is not open"))?;
            match op {
                EXEC => db.exec(&text).map(|_| Reply::Empty),
                CONFIG => db.config(&text, arg(2).as_f64()),
                PREPARE => db.prepare(&text).map(Reply::List),
                INFO => db.info(stmt, &text),
                BIND => db.bind(stmt, &values).map(|_| Reply::Empty),
                RUN | NEXT | RESET => db.step(stmt, op),
                _ => Err(Failure::state("Unknown SQLite operation")),
            }
        })
        .map_err(|e| e.throw(vm))?;
    reply.into_js(vm, flag(2), op == NEXT)
}
