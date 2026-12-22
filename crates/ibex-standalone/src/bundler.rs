//! Reusable TypeScript/JS bundler & profile auto-detector for `ibex` and embedders
//! such as `exact tui build` (`LLP 0019`, `LLP 0019.001`).

use crate::native_resolver::{
    CompiledIbxLeaf, GraphMode, IbxLinkMode, NativeCompileError, NativeCompileResult, compile_graph,
};
use crate::{ALL_NODE_BARE, SUPPORTED_NODE_BUILTINS};
use ibex_compile::{CompileDiagnostic, CompileLimits, CompileOptions, compile_module};
use std::env;
use std::fs;
use std::path::Path;
use std::process::{self, Command};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

static BUNDLER_TMP_SEQ: AtomicU64 = AtomicU64::new(0);

/// Result of compiling an entry (and its transitive module graph) directly to `.ibc` bytecode.
pub struct CompiledEntry {
    pub source_files: Vec<ibex_vm::modules_rt::FunctionSourceFile>,
    pub ibc_bytes: Vec<u8>,
    pub used_node: Vec<String>,
    pub required_profile: StubProfile,
    pub bundler_used: &'static str,
    pub total_source_bytes: usize,
    pub module_count: usize,
    pub bundle_ms: f64,
    pub compile_ms: f64,
    pub ibx_leaves: Vec<CompiledIbxLeaf>,
}

/// Structured error returned by [`compile_entry_detailed`], preserving compiler diagnostics.
#[derive(Debug)]
pub struct BundleError {
    pub message: String,
    pub diagnostics: Vec<CompileDiagnostic>,
}

impl From<String> for BundleError {
    fn from(message: String) -> Self {
        Self {
            message,
            diagnostics: Vec::new(),
        }
    }
}

impl From<NativeCompileError> for BundleError {
    fn from(e: NativeCompileError) -> Self {
        Self {
            message: e.message,
            diagnostics: e.diagnostics,
        }
    }
}

/// Compile an entry module directly to `.ibc` bytecode using `mode`:
/// - `Auto`: uses the zero-`bun` Oxc multi-file native resolver first, falling back to `Bun.build`
///   only for bare `node_modules` packages or cyclic ESM imports.
/// - `Native`: forces zero-`bun` native multi-file compilation (no `bun` subprocess ever).
/// - `Bun`: forces `Bun.build` followed by `ibex_compile::compile_module`.
pub fn compile_entry(
    entry: &Path,
    minify: bool,
    mode: BundlerMode,
    return_module_namespace: bool,
) -> Result<CompiledEntry, String> {
    compile_entry_detailed(entry, minify, mode, return_module_namespace).map_err(|e| e.message)
}

/// Same as [`compile_entry`], preserving structured [`CompileDiagnostic`] spans on error.
pub fn compile_entry_detailed(
    entry: &Path,
    minify: bool,
    mode: BundlerMode,
    return_module_namespace: bool,
) -> Result<CompiledEntry, BundleError> {
    compile_entry_detailed_with_mode(
        entry,
        minify,
        mode,
        return_module_namespace,
        IbxLinkMode::Js,
    )
}

/// Same as [`compile_entry_detailed`], explicitly configuring how `.ibx.ts` kernel imports are lowered.
/// @ref LLP 0020.027#21-feature-gating--bundler-safety — fail-closed Bun `.ibx.ts` rejection
pub fn compile_entry_detailed_with_mode(
    entry: &Path,
    minify: bool,
    mode: BundlerMode,
    return_module_namespace: bool,
    ibx_mode: IbxLinkMode,
) -> Result<CompiledEntry, BundleError> {
    compile_entry_detailed_with_opts(
        entry,
        minify,
        mode,
        return_module_namespace,
        ibx_mode,
        false,
    )
}

/// Same as [`compile_entry_detailed_with_mode`], additionally forwarding `no_cache` (`LLP 0026.003`).
pub fn compile_entry_detailed_with_opts(
    entry: &Path,
    minify: bool,
    mode: BundlerMode,
    return_module_namespace: bool,
    ibx_mode: IbxLinkMode,
    no_cache: bool,
) -> Result<CompiledEntry, BundleError> {
    compile_for_build(
        entry, minify, mode, return_module_namespace, ibx_mode, no_cache, false,
    )
}

/// @ref LLP 0019.003#6-source-loader — only the native graph records original function spans.
pub fn compile_for_build(
    entry: &Path,
    minify: bool,
    mode: BundlerMode,
    snapshot: bool,
    ibx_mode: IbxLinkMode,
    no_cache: bool,
    keep_source: bool,
) -> Result<CompiledEntry, BundleError> {
    if keep_source && (snapshot || mode == BundlerMode::Bun) {
        return Err(BundleError::from(
            "--keep-function-source requires the native bundler and cannot be used with --snapshot".to_owned(),
        ));
    }
    compile_with_mode(
        entry,
        minify,
        if keep_source {
            BundlerMode::Native
        } else {
            mode
        },
        snapshot,
        ibx_mode,
        no_cache,
        GraphMode::Closed { keep_source },
    )
}

/// Compile a trusted source file for immediate execution with the standalone loader.
pub fn compile_for_run(entry: &Path, mode: BundlerMode) -> Result<CompiledEntry, BundleError> {
    compile_with_mode(
        entry,
        false,
        mode,
        false,
        IbxLinkMode::Js,
        false,
        GraphMode::Source { typescript: true },
    )
}

fn compile_with_mode(
    entry: &Path,
    minify: bool,
    mode: BundlerMode,
    return_module_namespace: bool,
    ibx_mode: IbxLinkMode,
    no_cache: bool,
    graph_mode: GraphMode,
) -> Result<CompiledEntry, BundleError> {
    if mode != BundlerMode::Bun {
        let t0 = Instant::now();
        match compile_graph(
            entry,
            return_module_namespace,
            ibx_mode,
            no_cache,
            graph_mode,
            None,
        )? {
            NativeCompileResult::Compiled(out) => {
                let elapsed = t0.elapsed().as_secs_f64() * 1000.0;
                return Ok(CompiledEntry {
                    source_files: out.source_files,
                    ibc_bytes: out.ibc_bytes,
                    used_node: out.used_node,
                    required_profile: out.required_profile,
                    bundler_used: "native",
                    total_source_bytes: out.total_source_bytes,
                    module_count: out.module_count,
                    bundle_ms: 0.0,
                    compile_ms: elapsed,
                    ibx_leaves: out.ibx_leaves,
                });
            }
            NativeCompileResult::NeedsBun(reason) => {
                if crate::capabilities::restricted() {
                    return Err(BundleError::from(format!(
                        "restricted native compilation failed: {reason}"
                    )));
                }
                if mode == BundlerMode::Native {
                    return Err(BundleError::from(format!(
                        "native bundler cannot handle {} ({reason}); use `--bundler auto` or `--bundler bun`",
                        entry.display()
                    )));
                }
            }
        }
    }

    let t_bundle = Instant::now();
    let (bundle_src, used_node) = bundle_with_bun_mode(entry, minify, mode)?;
    let bundle_ms = t_bundle.elapsed().as_secs_f64() * 1000.0;
    let required_profile = detect_required_profile(&bundle_src, &used_node);

    let t_compile = Instant::now();
    let compile_opts = CompileOptions {
        // Bun emits ESM even for a .cjs entry. Parse the output in module mode.
        filename: entry.with_extension("mjs").to_string_lossy().into_owned(),
        return_module_namespace,
        limits: CompileLimits {
            max_source_bytes: 16 * 1024 * 1024,
            max_functions: 65_536,
            ..CompileLimits::default()
        },
        ..CompileOptions::default()
    };
    // Bun lowers even unused built-in exports to top-level var declarations.
    // Keep them module-local so TextEncoder, URL, etc. cannot overwrite host globals.
    let ibc_bytes = compile_module(&bundle_src, &compile_opts).map_err(|e| BundleError {
        message: format!("ibex: compile error: {e}"),
        diagnostics: e.diagnostics,
    })?;
    let compile_ms = t_compile.elapsed().as_secs_f64() * 1000.0;

    Ok(CompiledEntry {
        source_files: Vec::new(),
        ibc_bytes,
        used_node,
        required_profile,
        bundler_used: "bun",
        total_source_bytes: bundle_src.len(),
        module_count: 1,
        bundle_ms,
        compile_ms,
        ibx_leaves: Vec::new(),
    })
}

/// Bundler selection mode for `ibex-build` and `exact-tui-build`.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum BundlerMode {
    /// Try the native module graph first, then Bun for unsupported graphs.
    Auto,
    /// Require native compilation without a Bun subprocess.
    Native,
    /// Always use `Bun.build`.
    Bun,
}

impl BundlerMode {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "auto" => Ok(Self::Auto),
            "native" => Ok(Self::Native),
            "bun" => Ok(Self::Bun),
            other => Err(format!(
                "invalid --bundler {other:?}: expected auto, native, or bun"
            )),
        }
    }
}

/// Detect executable container format of a prebuilt stub (`Mach-O`, `ELF`, `PE`, or `unknown`).
pub fn detect_stub_format(stub_path: &Path) -> &'static str {
    let Ok(bytes) = fs::read(stub_path) else {
        return "unknown";
    };
    if bytes.len() >= 4 {
        if &bytes[0..4] == b"\x7fELF" {
            return "ELF";
        }
        if matches!(
            &bytes[0..4],
            [0xcf, 0xfa, 0xed, 0xfe]
                | [0xfe, 0xed, 0xfa, 0xcf]
                | [0xca, 0xfe, 0xba, 0xbe]
                | [0xbe, 0xba, 0xfe, 0xca]
        ) {
            return "Mach-O";
        }
        if &bytes[0..2] == b"MZ" {
            return "PE";
        }
    }
    "unknown"
}

/// Target prebuilt runtime profile for standalone single-file packaging.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum StubProfile {
    Auto,
    Cli,
    Crypto,
    Net,
    Sqlite,
}

impl StubProfile {
    pub fn parse(s: &str) -> Result<Self, String> {
        match s {
            "auto" => Ok(Self::Auto),
            "cli" => Ok(Self::Cli),
            "crypto" => Ok(Self::Crypto),
            "net" => Ok(Self::Net),
            "sqlite" => Ok(Self::Sqlite),
            other => Err(format!(
                "invalid --profile {other:?}: expected auto, cli, crypto, net, or sqlite"
            )),
        }
    }

    pub fn stub_filename(self) -> &'static str {
        match self {
            Self::Cli | Self::Auto => "ibex-stub-cli",
            Self::Crypto => "ibex-stub-crypto",
            Self::Net => "ibex-stub-net",
            Self::Sqlite => "ibex-stub-sqlite",
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Cli => "cli",
            Self::Crypto => "crypto",
            Self::Net => "net",
            Self::Sqlite => "sqlite",
        }
    }
}

pub(crate) fn needs_network(name: &str) -> bool {
    matches!(
        name,
        "node:_http_agent"
            | "node:_http_common"
            | "node:dgram"
            | "node:http"
            | "node:http2"
            | "node:https"
            | "node:net"
            | "node:tls"
            | "node:dns"
            | "node:dns/promises"
    )
}

/// Detect the minimum prebuilt profile required by `bundle_src` and `used_node`.
pub fn detect_required_profile(bundle_src: &str, used_node: &[String]) -> StubProfile {
    if used_node.iter().any(|m| m == "node:sqlite") {
        return StubProfile::Sqlite;
    }
    let needs_net = used_node.iter().any(|m| needs_network(m))
        || bundle_src.contains("fetch(")
        || bundle_src.contains("globalThis.fetch")
        || bundle_src.contains("new WebSocket")
        || bundle_src.contains("globalThis.WebSocket")
        || bundle_src.contains("Ibex.serve")
        || bundle_src.contains("globalThis.Ibex");
    if needs_net {
        return StubProfile::Net;
    }
    let needs_crypto = used_node.iter().any(|m| m == "node:crypto")
        || bundle_src.contains("crypto.subtle")
        || bundle_src.contains("globalThis.crypto");
    if needs_crypto {
        return StubProfile::Crypto;
    }
    StubProfile::Cli
}

#[rustfmt::skip]
const PATH_EXPORTS: &[&str] = &["sep","delimiter","normalize","join","resolve","isAbsolute","dirname","basename","extname","relative","parse","format","posix","win32","toNamespacedPath","_makeLong","matchesGlob"];

#[rustfmt::skip]
const NODE_NAMED_EXPORTS: &[(&str, &[&str])] = &[
    ("node:assert", &["Assert","deepEqual","notDeepEqual","partialDeepStrictEqual","ok","ifError","match","doesNotMatch","equal","notEqual","strictEqual","notStrictEqual","deepStrictEqual","notDeepStrictEqual","throws","rejects","doesNotThrow","doesNotReject","AssertionError","fail","strict"]),
    ("node:assert/strict", &["Assert","partialDeepStrictEqual","strict","ifError","match","doesNotMatch","equal","notEqual","deepEqual","notDeepEqual","ok","strictEqual","notStrictEqual","deepStrictEqual","notDeepStrictEqual","throws","rejects","doesNotThrow","doesNotReject","AssertionError","fail"]),
    ("node:buffer", &["Buffer","atob","btoa","isUtf8","isAscii","transcode","kMaxLength","kStringMaxLength","INSPECT_MAX_BYTES","constants","Blob","File","resolveObjectURL"]),
    ("node:child_process", &["ChildProcess","spawnSync","execFileSync","execSync","spawn","execFile","exec","fork"]),
    ("node:cluster", &["Worker","isPrimary","isMaster","isWorker","worker","workers","settings","schedulingPolicy","SCHED_RR","SCHED_NONE","setupPrimary","setupMaster","fork","disconnect","_events","_eventsCount","_maxListeners"]),
    ("node:console", &["Console","log","info","warn","error","debug","dir","dirxml","trace","assert","time","timeEnd","timeLog","count","countReset","clear","group","groupCollapsed","groupEnd","table"]),
    ("node:crypto", &["hash","getRandomValues","randomBytes","randomFill","randomFillSync","randomUUID","randomUUIDv7","randomInt","timingSafeEqual",
        "generateKey","generateKeySync","constants","publicEncrypt","privateDecrypt","diffieHellman",
        "createHash","createHmac","Hash","Hmac","KeyObject","createSecretKey","pbkdf2Sync","pbkdf2","hkdfSync","hkdf",
        "scrypt","scryptSync",
        "createCipheriv","createDecipheriv","Cipheriv","Decipheriv","getCiphers","getCipherInfo",
        "createPublicKey","createPrivateKey","generateKeyPair","generateKeyPairSync","sign","verify","createSign","createVerify","Sign","Verify",
        "webcrypto","subtle","X509Certificate","getHashes","getFips"]),
    ("node:async_hooks", &["AsyncLocalStorage","AsyncResource","createHook","executionAsyncId","triggerAsyncId","executionAsyncResource"]),
    ("node:diagnostics_channel", &["Channel","channel","subscribe","unsubscribe","hasSubscribers","BoundedChannel","boundedChannel","tracingChannel"]),
    ("node:dns/promises", &["lookup","lookupService","Resolver","getServers","setServers","reverse","resolve",
        "resolveAny","resolve4","resolve6","resolveCaa","resolveCname","resolveMx","resolveNs","resolveTlsa",
        "resolveTxt","resolveSrv","resolvePtr","resolveNaptr","resolveSoa","getDefaultResultOrder","setDefaultResultOrder","NODATA","FORMERR","SERVFAIL","NOTFOUND","NOTIMP","REFUSED","BADQUERY","BADNAME","BADFAMILY","BADRESP","CONNREFUSED","TIMEOUT","EOF","FILE","NOMEM","DESTRUCTION","BADSTR","BADFLAGS","NONAME","BADHINTS","NOTINITIALIZED","LOADIPHLPAPI","ADDRGETNETWORKPARAMS","CANCELLED"]),
    ("node:dgram", &["Socket","createSocket"]),
    ("node:domain", &["_stack","Domain","createDomain","create","active"]),
    ("node:events", &["EventEmitter","init","usingDomains","once","on","EventEmitterAsyncResource","listenerCount","getEventListeners","addAbortListener","getMaxListeners","setMaxListeners","defaultMaxListeners","captureRejections","captureRejectionSymbol","errorMonitor"]),
    ("node:fs", &["FileReadStream","FileWriteStream","_toUnixTimestamp",
        "constants","watch","watchFile","unwatchFile","Stats","Dir","Dirent","ReadStream","WriteStream","readFile","writeFile","appendFile","exists","stat","statfs","lstat","readdir","opendir","mkdir","mkdtemp","rm","rmdir","unlink","realpath","rename","copyFile","cp","glob","access","chmod","lchmod","chown","lchown","utimes","lutimes","link","symlink","readlink","truncate","open","openAsBlob","read","write","readv","writev","close","fstat","fsync","fdatasync","fchmod","fchown","futimes","ftruncate","readFileSync","writeFileSync","appendFileSync","existsSync","statSync","statfsSync","lstatSync","readdirSync","opendirSync","mkdirSync","mkdtempSync","mkdtempDisposableSync","rmSync","rmdirSync","unlinkSync","realpathSync","renameSync","copyFileSync","cpSync","globSync","accessSync","chmodSync","lchmodSync","chownSync","lchownSync","utimesSync","lutimesSync","linkSync","symlinkSync","readlinkSync","truncateSync","openSync","readSync","writeSync","readvSync","writevSync","closeSync","fstatSync","fsyncSync","fdatasyncSync","fchmodSync","fchownSync","futimesSync","ftruncateSync","createReadStream","createWriteStream","promises"]),
    ("node:fs/promises", &["constants","watch","mkdtempDisposable","readFile","writeFile","appendFile","stat","statfs","lstat","readdir","opendir","mkdir","mkdtemp","rm","rmdir","unlink","realpath","rename","copyFile","cp","glob","access","chmod","lchmod","chown","lchown","utimes","lutimes","link","symlink","readlink","truncate","open"]),
    ("node:http2", &["connect","createServer","createSecureServer","constants","sensitiveHeaders","Http2ServerRequest",
        "Http2ServerResponse","getDefaultSettings","getPackedSettings","getUnpackedSettings"]),
    ("node:_http_agent", &["Agent","globalAgent"]),
    ("node:_http_common", &["HTTPParser","methods","CRLF","chunkExpression","continueExpression","_checkIsHttpToken","_checkInvalidHeaderChar"]),
    ("node:http", &["METHODS","STATUS_CODES","Agent","ClientRequest","OutgoingMessage","get","request","globalAgent","maxHeaderSize","validateHeaderName","validateHeaderValue","createServer","Server","IncomingMessage","ServerResponse",
        "WebSocket","CloseEvent","MessageEvent"]),
    ("node:https", &["Agent","request","get","globalAgent","Server","createServer"]),
    ("node:module", &["Module","createRequire","builtinModules","isBuiltin","syncBuiltinESMExports","SourceMap","_nodeModulePaths",
        "_resolveFilename","_resolveLookupPaths","_findPath","_load","_initPaths","_extensions","_cache","globalPaths",
        "findPackageJSON","findSourceMap","getSourceMapsSupport","setSourceMapsSupport","runMain","_preloadModules"]),
    ("node:net", &["Server","Socket","Stream","SocketAddress","BlockList","createServer","createConnection","connect","isIP","isIPv4","isIPv6","getDefaultAutoSelectFamily","setDefaultAutoSelectFamily","getDefaultAutoSelectFamilyAttemptTimeout","setDefaultAutoSelectFamilyAttemptTimeout"]),
    ("node:os", &["constants","EOL","devNull","platform","arch","endianness","availableParallelism","homedir","tmpdir","hostname","type","cpus","machine","release","version","totalmem","freemem","uptime","loadavg","networkInterfaces","userInfo","getPriority","setPriority"]),
    ("node:path", PATH_EXPORTS),
    ("node:path/posix", PATH_EXPORTS),
    ("node:path/win32", PATH_EXPORTS),
    ("node:perf_hooks", &["timerify","eventLoopUtilization","constants","performance","Performance","createHistogram","monitorEventLoopDelay","PerformanceEntry","PerformanceMark","PerformanceMeasure","PerformanceObserver","PerformanceObserverEntryList","PerformanceResourceTiming"]),
    ("node:process", &["domain","addUncaughtExceptionCaptureCallback","setUncaughtExceptionCaptureCallback",
        "hasUncaughtExceptionCaptureCallback","report","cpuUsage","threadCpuUsage","resourceUsage","constrainedMemory","availableMemory","kill","ref","unref",
        "allowedNodeEnvironmentFlags","setSourceMapsEnabled","sourceMapsEnabled","_kill","_events","_eventsCount","_maxListeners",
        "addListener","prependListener","removeAllListeners","removeListener",
        "getActiveResourcesInfo","loadEnvFile","getBuiltinModule","getuid","geteuid","getgid","getegid","getgroups","umask","config","features","argv","argv0","execPath","execArgv","env","pid","ppid","platform","arch","version","versions","release","title","exitCode","stdin","stdout","stderr","openStdin","cwd","chdir","uptime","memoryUsage","exit","nextTick","emitWarning","hrtime","on","once","off","emit"]),
    ("node:punycode", &["version","ucs2","encode","decode","toASCII","toUnicode"]),
    ("node:querystring", &["unescapeBuffer","unescape","escape","stringify","encode","parse","decode"]),
    ("node:readline", &["Interface","createInterface","emitKeypressEvents","cursorTo","moveCursor","clearLine","clearScreenDown","promises"]),
    ("node:readline/promises", &["Interface","createInterface","Readline"]),
    ("node:repl", &["start","writer","REPLServer","REPL_MODE_SLOPPY","REPL_MODE_STRICT","Recoverable","isValidSyntax"]),
    ("node:sqlite", &["DatabaseSync","StatementSync"]),
    ("node:test", &["test","it","describe","suite","skip","todo","only","expectFailure","before","after","beforeEach","afterEach","getTestContext","assert","mock","snapshot","run"]),
    ("node:test/reporters", &["dot","junit","spec","tap","lcov"]),
    ("node:stream", &["promises","finished","pipeline","compose","duplexPair","destroy","Stream","Readable","Writable","Duplex","Transform","PassThrough","getDefaultHighWaterMark","setDefaultHighWaterMark","isDisturbed","isReadable","isWritable","isErrored","isDestroyed","addAbortSignal"]),
    ("node:stream/consumers", &["arrayBuffer","blob","buffer","bytes","json","text"]),
    ("node:stream/promises", &["pipeline","finished"]),
    ("node:stream/web", &["ReadableStreamTee","ReadableStream","ReadableStreamDefaultReader","ReadableStreamDefaultController","ReadableStreamBYOBReader","ReadableStreamBYOBRequest","ReadableByteStreamController","WritableStream","WritableStreamDefaultController","WritableStreamDefaultWriter","TransformStream","TransformStreamDefaultController","TextDecoderStream","TextEncoderStream","CompressionStream","DecompressionStream","ByteLengthQueuingStrategy","CountQueuingStrategy"]),
    ("node:string_decoder", &["StringDecoder"]),
    ("node:timers", &["setTimeout","clearTimeout","setInterval","clearInterval","setImmediate","clearImmediate","promises"]),
    ("node:timers/promises", &["setTimeout","setImmediate","setInterval","scheduler"]),
    ("node:tls", &["TLSSocket","connect","Server","createServer","convertALPNProtocols",
        "SecureContext","createSecureContext","DEFAULT_MIN_VERSION","DEFAULT_MAX_VERSION"]),
    ("node:tty", &["isatty","ReadStream","WriteStream"]),
    ("node:url", &["URL","URLSearchParams","Url","parse","format","resolve","resolveObject","urlToHttpOptions",
        "domainToASCII","domainToUnicode","fileURLToPath","fileURLToPathBuffer","pathToFileURL"]),
    ("node:util", &["getSystemErrorMap","getSystemErrorMessage","diff","MIMEType","MIMEParams","convertProcessSignalToExitCode","isArray","toUSVString","parseEnv","getSystemErrorName","debuglog","debug","format","formatWithOptions","inspect","getCallSites","promisify","callbackify","aborted","transferableAbortController","transferableAbortSignal","deprecate","stripVTControlCharacters","styleText","parseArgs","isDeepStrictEqual","inherits","TextEncoder","TextDecoder","types"]),
    ("node:util/types", &[
        "isArgumentsObject","isAsyncFunction","isGeneratorFunction","isGeneratorObject","isExternal",
        "isBoxedPrimitive","isBooleanObject","isNumberObject","isStringObject","isSymbolObject","isBigIntObject",
        "isModuleNamespaceObject","isNativeError","isProxy","isDate","isRegExp","isPromise","isArrayBuffer","isSharedArrayBuffer",
        "isAnyArrayBuffer","isArrayBufferView","isDataView","isTypedArray","isKeyObject","isCryptoKey",
        "isMap","isSet","isWeakMap","isWeakSet","isMapIterator","isSetIterator",
        "isInt8Array","isUint8Array","isUint8ClampedArray","isInt16Array","isUint16Array",
        "isInt32Array","isUint32Array","isFloat16Array","isFloat32Array","isFloat64Array",
        "isBigInt64Array","isBigUint64Array",
    ]),
    ("node:v8", &["getHeapStatistics", "getHeapSpaceStatistics", "serialize", "deserialize"]),
    ("node:vm", &["constants","Script","createScript","createContext","isContext","runInContext","runInNewContext","runInThisContext","compileFunction"]),
    ("node:worker_threads", &["isMainThread","isInternalThread","threadName","threadId","resourceLimits","parentPort","workerData","SHARE_ENV","getEnvironmentData","setEnvironmentData",
        "MessageChannel","MessagePort","BroadcastChannel","receiveMessageOnPort","markAsUncloneable","markAsUntransferable","isMarkedAsUntransferable"]),
    ("node:zlib", &["constants","crc32","codes","Gzip","Gunzip","Deflate","DeflateRaw","Inflate","InflateRaw","Unzip","unzipSync","unzip","createUnzip","gzipSync","gunzipSync","deflateSync","inflateSync","deflateRawSync","inflateRawSync","gzip","gunzip","deflate","inflate","deflateRaw","inflateRaw","createGzip","createGunzip","createDeflate","createInflate","createDeflateRaw","createInflateRaw","BrotliCompress","createBrotliCompress","brotliCompress","brotliCompressSync","BrotliDecompress","createBrotliDecompress","brotliDecompress","brotliDecompressSync","ZstdCompress","createZstdCompress","zstdCompress","zstdCompressSync","ZstdDecompress","createZstdDecompress","zstdDecompress","zstdDecompressSync"]),
];

/// @ref LLP 0019.003#3-built-in-identity-and-discovery — require returns the value, never its namespace.
pub(crate) fn node_bridge(name: &str, commonjs: bool, source_loader: bool) -> String {
    let mut src = format!("const __m = globalThis.__ibex_node_modules[{name:?}];\n");
    // @ref LLP 0019.003#63-script-contexts — inline programs share the file
    // resolver but have no script compiler. Fail like a computed require.
    if matches!(name, "node:vm" | "node:repl") {
        src.push_str(&format!(
            "if (__m === undefined) throw new Error('ibex: unsupported Node built-in {name}');\n"
        ));
    }
    if needs_network(name) || matches!(name, "node:sqlite" | "node:crypto" | "node:zlib") {
        src.push_str(&format!(
            "if (__m === undefined) throw new Error('ibex: {name} is disabled in this host');\n"
        ));
    }
    if commonjs {
        src.push_str("module.exports = __m;");
        return src;
    }
    src.push_str("export default __m;\n");
    let mut exports = Vec::new();
    if name == "node:constants" {
        exports.extend(crate::host::constants::exports());
    } else {
        let key = match name {
            "node:sys" => "node:util",
            "node:dns" => {
                exports.extend(["promises", "ADDRCONFIG", "ALL", "V4MAPPED"]);
                "node:dns/promises"
            }
            _ => name,
        };
        let (_, names) = NODE_NAMED_EXPORTS
            .iter()
            .find(|(id, _)| *id == key)
            .expect("supported Node built-in needs export metadata");
        exports.extend_from_slice(names);
    }
    if source_loader {
        match name {
            "node:process" => {
                exports.extend(["moduleLoadList", "mainModule"]);
                if cfg!(feature = "node-api") {
                    exports.push("dlopen");
                }
            }
            "node:module" => {
                exports.extend(["registerHooks", "stripTypeScriptTypes", "constants", "enableCompileCache",
                    "getCompileCacheDir", "flushCompileCache"]);
                if cfg!(feature = "workers") {
                    exports.push("register");
                }
            }
            "node:worker_threads" => {
                exports.push("moveMessagePortToContext");
                if cfg!(feature = "workers") {
                    exports.push("Worker");
                }
            }
            _ => {}
        }
    } else if name == "node:worker_threads" {
        // @ref LLP 0019.003#45-worker-threads — permit optional imports in a
        // compiler-free package. Like the CJS property, the value is undefined.
        exports.push("Worker");
    }
    // Keep the exported names fixed while allowing an explicit refresh to
    // update their values, including bindings already re-exported elsewhere.
    src.push_str(&format!("export let {};\n", exports.join(",")));
    src.push_str("globalThis.__ibex_cli_handle._ctx.bindBuiltin(__m, __read => {\n");
    for key in exports {
        src.push_str(&format!("{key} = __read({key:?});\n"));
    }
    src.push_str("});\n");
    src
}

/// Bundle an entrypoint TypeScript/JS module via `Bun.build`, bridging all supported Tier 1
/// `node:*` imports to `globalThis.__ibex_node_modules` and failing closed on unsupported built-ins.
pub fn bundle_with_bun(entry: &Path, minify: bool) -> Result<(String, Vec<String>), String> {
    bundle_with_bun_mode(entry, minify, BundlerMode::Bun)
}

fn bundle_with_bun_mode(
    entry: &Path,
    minify: bool,
    mode: BundlerMode,
) -> Result<(String, Vec<String>), String> {
    let abs_entry = fs::canonicalize(entry)
        .map_err(|e| format!("cannot resolve entry {}: {e}", entry.display()))?;
    let tmp_dir = {
        let base = env::temp_dir();
        let mut created = None;
        for _ in 0..32 {
            let seq = BUNDLER_TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let ns = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let cand = base.join(format!("ibex-build-{}-{ns:x}-{seq}", process::id()));
            let db = fs::DirBuilder::new();
            #[cfg(unix)]
            let db = {
                let mut db = db;
                use std::os::unix::fs::DirBuilderExt;
                db.mode(0o700);
                db
            };
            match db.create(&cand) {
                Ok(()) => {
                    created = Some(cand);
                    break;
                }
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("failed to create temp dir: {e}")),
            }
        }
        created.ok_or_else(|| "failed to allocate unique temp dir".to_string())?
    };

    let bundle_out = tmp_dir.join("bundle.mjs");
    let imports_out = tmp_dir.join("imports.json");
    let driver = tmp_dir.join("driver.mjs");

    // Emit the same bridge sources for Bun and the native resolver. All keys are constants.
    let bridges = SUPPORTED_NODE_BUILTINS
        .iter()
        .map(|name| {
            let esm = node_bridge(name, false, false);
            let cjs = node_bridge(name, true, false);
            format!("[{name:?}, {{esm: {esm:?}, cjs: {cjs:?}}}]")
        })
        .collect::<Vec<_>>()
        .join(",\n");

    let driver_src = format!(
        r#"import {{ readFileSync, writeFileSync }} from "node:fs";
import {{ basename }} from "node:path";
const ENTRY_ABS = {entry_path:?};
const BRIDGES = new Map([{bridges}]);
const ALL_NODE_BUILTINS = new Set({ALL_NODE_BARE:?});

const usedNode = new Set();
const unsupported = [];

const res = await Bun.build({{
  entrypoints: [{entry_path:?}],
  target: "node",
  format: "esm",
  minify: {minify},
  define: {{
    "import.meta.url": "globalThis.__ibex_main_url",
  }},
  plugins: [
    {{
      name: "ibex-node-bridge",
      setup(build) {{
        build.onLoad({{ filter: /\.(m?[jt]s|cjs|tsx|jsx)$/, namespace: "file" }}, (args) => {{
          if (args.path.endsWith(".ibx.ts")) {{
            throw new Error(
              `ibex: cannot bundle certified kernel '${{args.path}}' with \`--bundler bun\`; use \`--bundler native\` or \`--bundler auto\` with acyclic imports`
            );
          }}
          let src = readFileSync(args.path, "utf8");
          let changed = false;
          if (src.charCodeAt(0) === 35 && src.charCodeAt(1) === 33) {{
            const nl = src.indexOf("\n");
            src = nl === -1 ? "" : src.slice(nl);
            changed = true;
          }}
          if (args.path !== ENTRY_ABS && src.includes("import.meta.url")) {{
            const modUrl = JSON.stringify("file:///$ibex/mod/" + basename(args.path));
            src = src.replace(/(?<![\w$])import\.meta\.url(?![\w$])/g, modUrl);
            changed = true;
          }}
          if (!changed) return;
          const p = args.path;
          const loader = p.endsWith(".tsx") ? "tsx" : p.endsWith(".ts") ? "ts" : p.endsWith(".jsx") ? "jsx" : "js";
          return {{ contents: src, loader }};
        }});

        const dynamicSubgraph = new Set();
        build.onResolve({{ filter: /.*/ }}, (args) => {{
          // Bun loads its own createRequire before declaring __esm/__commonJS.
          // Give that import a separate, dependency-free module.
          if (args.importer === "runtime" && args.path === "node:module") {{
            return {{ path: "runtime-module", namespace: "ibex-runtime" }};
          }}
          const inDyn = args.kind === "dynamic-import" || (args.importer && dynamicSubgraph.has(args.importer));
          let norm = null;
          if (args.path.startsWith("node:")) norm = args.path;
          else if (ALL_NODE_BUILTINS.has(args.path)) norm = "node:" + args.path;
          if (!norm) {{
            if (inDyn && (args.path.startsWith(".") || args.path.startsWith("/"))) {{
              const base = args.resolveDir || "";
              const abs = args.path.startsWith("/") ? args.path : (base + "/" + args.path);
              try {{
                const r = Bun.resolveSync(args.path, base);
                dynamicSubgraph.add(r);
              }} catch {{}}
            }}
            return;
          }}

          if (!BRIDGES.has(norm)) {{
            if (inDyn) {{
              return {{ path: norm, namespace: "ibex-unsupported-dynamic" }};
            }}
            unsupported.push(`${{norm}} (imported by ${{args.importer || "entry"}})`);
            return {{ path: norm, external: true }};
          }}
          usedNode.add(norm);
          const kind = args.kind === "require-call" ? "cjs" : "esm";
          return {{ path: kind + ":" + norm, namespace: "ibex-node" }};
        }});

        build.onLoad({{ filter: /.*/, namespace: "ibex-unsupported-dynamic" }}, (args) => {{
          const msg = `ibex: unsupported Node built-in ${{args.path}} (dynamically imported; fail-closed per LLP 0019)`;
          return {{ contents: `module.exports = new Proxy({{}}, {{ get() {{ throw new Error(${{JSON.stringify(msg)}}); }} }}); throw new Error(${{JSON.stringify(msg)}});\n`, loader: "js" }};
        }});

        build.onLoad({{ filter: /.*/, namespace: "ibex-runtime" }}, () => ({{
          contents: 'export const createRequire = globalThis.__ibex_node_modules["node:module"].createRequire;',
          loader: "js",
        }}));
        build.onLoad({{ filter: /.*/, namespace: "ibex-node" }}, (args) => {{
          const kind = args.path.slice(0, 3);
          const name = args.path.slice(4);
          return {{ contents: BRIDGES.get(name)[kind], loader: "js" }};
        }});
      }},
    }},
  ],
}});

if (unsupported.length > 0) {{
  console.error("ibex-build: unsupported Node built-in(s) imported (fail-closed per LLP 0019):");
  for (const u of unsupported) console.error("  - " + u);
  process.exit(3);
}}
if (!res.success) {{
  for (const l of res.logs) console.error(l.message || String(l));
  process.exit(1);
}}
const code = await res.outputs[0].text();
writeFileSync({bundle_out:?}, code);
writeFileSync({imports_out:?}, JSON.stringify([...usedNode].sort()));
"#,
        entry_path = abs_entry.to_string_lossy(),
        minify = if minify { "true" } else { "false" },
        bundle_out = bundle_out.to_string_lossy(),
        imports_out = imports_out.to_string_lossy(),
    );

    fs::write(&driver, driver_src).map_err(|e| format!("failed to write bundler driver: {e}"))?;

    let mut driver_cmd = Command::new("bun");
    if mode == BundlerMode::Auto {
        // @ref LLP 0019.003#6-source-loader — Bun also uses NODE_PATH for
        // static imports. Do not reintroduce it on an automatic retry.
        driver_cmd.env_remove("NODE_PATH");
    }
    let out = driver_cmd
        .arg("run")
        .arg(&driver)
        .output()
        .map_err(|e| format!("failed to invoke `bun` bundler: {e}"))?;

    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr);
        let stdout = String::from_utf8_lossy(&out.stdout);
        let _ = fs::remove_dir_all(&tmp_dir);
        return Err(format!(
            "bundle failed:\n{}{}",
            stderr.trim(),
            if stdout.trim().is_empty() {
                String::new()
            } else {
                format!("\n{}", stdout.trim())
            }
        ));
    }

    let code = fs::read_to_string(&bundle_out)
        .map_err(|e| format!("failed to read bundled output: {e}"))?;
    let imports_raw = fs::read_to_string(&imports_out).unwrap_or_else(|_| "[]".to_string());
    let _ = fs::remove_dir_all(&tmp_dir);

    let imports: Vec<String> = imports_raw
        .trim()
        .trim_start_matches('[')
        .trim_end_matches(']')
        .split(',')
        .filter_map(|s| {
            let t = s.trim().trim_matches('"');
            if t.is_empty() { None } else { Some(t.to_string()) }
        })
        .collect();

    Ok((code, imports))
}
