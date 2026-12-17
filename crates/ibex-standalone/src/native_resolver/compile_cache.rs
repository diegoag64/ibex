//! @ref LLP 0019.003#6-source-loader — cache a compiled unit, never its
//! evaluated exports. Replay resolution against today's files and hooks.
use super::{
    CompileOptions, ImportKind, ModuleResolver, ResolveError, ResolveRequest, ResolvedModule,
    Sha256Hasher, StandaloneResolver, TrustedCacheDir, leaf_cache,
};
use ibex_vm::modules_rt::FunctionSourceFile;
use std::{
    collections::HashMap,
    hash::{BuildHasher, RandomState},
    ops::Range,
    path::{Path, PathBuf},
};

type Digest = [u8; 32];
type Input = (
    u8,
    String,
    Option<String>,
    Option<String>,
    bool,
    Option<u32>,
);
pub(super) type Trace = Vec<(Input, Digest)>;
type File = (u16, Digest, Vec<Range<u32>>, Option<Range<u32>>, Vec<bool>);

fn kind(tag: u8) -> Option<ImportKind> {
    [
        ImportKind::Esm,
        ImportKind::CjsRequire,
        ImportKind::DynamicImport,
        ImportKind::Asset,
    ]
    .into_iter()
    .find(|k| *k as u8 == tag)
}

// Give only compiler-generated filenames a fresh prefix. A literal in
// user code equal to the old absolute path must never be relocated.
pub(super) struct Portable {
    root: PathBuf,
    token: String,
}

impl Portable {
    fn new(root: &Path, nonce: u64) -> Self {
        Self {
            root: root.to_owned(),
            token: format!("/__ibex_{nonce:016x}"),
        }
    }

    fn bind(&self, bytes: &[u8]) -> Option<Vec<u8>> {
        let from_url = format!("file://{}", self.token);
        let to_url = ibex_compile::path_to_file_url(&self.root);
        let root = self.root.to_str()?;
        let view = ibex_bc::verify_module_header(bytes).ok()?;
        let result = view.rewrite_strings(
            |s| {
                if let Some(tail) = s.strip_prefix(&from_url) {
                    Some(format!("{to_url}{tail}"))
                } else {
                    s.strip_prefix(&self.token)
                        .map(|tail| format!("{root}{tail}"))
                }
            },
            64 * 1024 * 1024,
        )?;
        ibex_bc::verify_module_header(&result).ok()?;
        Some(result)
    }
}

impl StandaloneResolver {
    pub(super) fn cache_input(
        &mut self,
        req: ResolveRequest<'_>,
        guarded: bool,
        offset: Option<u32>,
    ) -> Result<ResolvedModule, ResolveError> {
        let parent = self.portable.as_ref().and_then(|p| {
            let tail = Path::new(req.importer_id?).strip_prefix(&p.token).ok()?;
            Some(p.root.join(tail).to_string_lossy().into_owned())
        });
        let entry = req.importer_id.is_none();
        let req = ResolveRequest {
            importer_id: parent.as_deref().or(req.importer_id),
            ..req
        };
        let mut m = self.resolve_input(req, guarded, offset)?;
        if entry && let Some(file) = self.cache_read.take() {
            let label = match m.format {
                super::ModuleFormat::Esm => "ESM",
                super::ModuleFormat::Json => "JSON",
                _ => "CommonJS",
            };
            eprintln!(
                "COMPILE_CACHE: reading cache from {} for {label} {}",
                file.display(),
                m.id
            );
        }
        if let Some(p) = &self.portable
            && let Ok(tail) = Path::new(&m.id).strip_prefix(&p.root)
        {
            m.id = Path::new(&p.token)
                .join(tail)
                .to_string_lossy()
                .into_owned();
        }
        Ok(m)
    }

    // Include the resolved identity, package metadata and syntax decisions.
    // Hashing mtimes or even just file contents misses retargeted imports.
    fn signature(&self, result: &Result<ResolvedModule, ResolveError>) -> (Digest, Option<Digest>) {
        let mut h = Sha256Hasher::new();
        let mut text = None;
        match result {
            Ok(m) => {
                let typescript = self.typescript_syntax(&m.id).map_or(2, u8::from);
                h.update(&[1, m.format as u8, m.side_effects as u8, typescript]);
                for field in [&m.id[..], self.commonjs_filename(&m.id), &m.package_id] {
                    h.update_field(field.as_bytes());
                }
                for name in &m.inject_globals {
                    h.update_field(name.as_bytes());
                }
                let digest = leaf_cache::sha256_bytes(m.source.as_bytes());
                h.update(&digest);
                text = Some(digest);
            }
            Err(e) => {
                let deferred = *e == ResolveError::deferred_load(&e.message);
                h.update(&[0, deferred as u8]);
                h.update_field(e.message.as_bytes());
            }
        }
        (h.finalize(), text)
    }

    pub(super) fn record_edge(
        &mut self,
        req: ResolveRequest<'_>,
        guarded: bool,
        offset: Option<u32>,
        result: &Result<ResolvedModule, ResolveError>,
    ) {
        let digest = self.signature(result).0;
        let input = (
            req.import_kind as u8,
            if req.importer_id.is_some() {
                req.specifier.to_owned()
            } else {
                String::new()
            },
            req.importer_id.map(str::to_owned),
            req.importer_package.map(str::to_owned),
            guarded,
            offset,
        );
        if let Some(trace) = &mut self.trace {
            trace.push((input, digest));
        }
    }

    fn restore(&mut self, mut payload: Vec<u8>, root: Option<&Path>) -> Option<Vec<u8>> {
        let len = u32::from_le_bytes(payload.get(..4)?.try_into().ok()?) as usize;
        let start = len.checked_add(4)?;
        let (nonce, trace, files): (u64, Trace, Vec<File>) =
            serde_json::from_slice(payload.get(4..start)?).ok()?;
        ibex_bc::verify_module_header(payload.get(start..)?).ok()?;
        if trace.is_empty() {
            return None;
        }
        self.portable = root.map(|path| Portable::new(path, nonce));
        self.trace = Some(Vec::new());
        let entry = self.entry_canon.to_str()?.to_owned();
        let mut sources = HashMap::new();
        for (i, ((tag, spec, parent, package, guarded, offset), expected)) in
            trace.into_iter().enumerate()
        {
            if (i == 0) != parent.is_none() {
                return None;
            }
            let req = ResolveRequest {
                specifier: if i == 0 { &entry } else { &spec },
                importer_id: parent.as_deref(),
                importer_package: package.as_deref(),
                import_kind: kind(tag)?,
                import_type: None,
            };
            let result = self.cache_input(req, guarded, offset);
            let (actual, text) = self.signature(&result);
            if expected != actual {
                return None;
            }
            if let (Some(key), Ok(m)) = (text, result) {
                sources.entry(key).or_insert(m.source);
            }
        }
        // Reattach ranges only to the original, newly read text. Do not
        // serialize a second copy of the source or any VM-specific objects.
        for (base, digest, ranges, source_map, sloppy) in files {
            let text = sources.get(&digest)?;
            if (!sloppy.is_empty() && sloppy.len() != ranges.len())
                || ranges
                    .iter()
                    .chain(&source_map)
                    .any(|r| text.get(r.start as usize..r.end as usize).is_none())
            {
                return None;
            }
            self.source_files.push(FunctionSourceFile {
                base,
                text: text.clone(),
                ranges,
                source_map,
                sloppy,
            });
        }
        if let Some(p) = &self.portable {
            return p.bind(payload.get(start..)?);
        }
        payload.drain(..start);
        Some(payload)
    }

    fn encode(&self, nonce: u64, trace: Trace, bytes: &[u8]) -> Option<Vec<u8>> {
        let files: Vec<_> = self
            .source_files
            .iter()
            .map(|f| {
                (
                    f.base,
                    leaf_cache::sha256_bytes(f.text.as_bytes()),
                    &f.ranges,
                    &f.source_map,
                    &f.sloppy,
                )
            })
            .collect();
        let mut blob = vec![0; 4];
        serde_json::to_writer(&mut blob, &(nonce, trace, files)).ok()?;
        let len = u32::try_from(blob.len() - 4).ok()?;
        blob[..4].copy_from_slice(&len.to_le_bytes());
        blob.extend_from_slice(bytes);
        Some(blob)
    }
}

struct Pending {
    path: String,
    payload: Vec<u8>,
}

pub(crate) struct CompileCache {
    storage: TrustedCacheDir,
    pub(crate) directory: std::path::PathBuf,
    debug: bool,
    portable: bool,
    queued: HashMap<Digest, Pending>,
    bytes: usize,
}

impl CompileCache {
    pub(crate) fn open(root: &Path, debug: bool, portable: bool) -> Option<Self> {
        // Keep Ibex entries and eviction separate from V8's cache and
        // from other users when the parent's location is shared.
        #[cfg(unix)]
        // SAFETY: geteuid takes no arguments and has no preconditions.
        let uid = unsafe { libc::geteuid() };
        #[cfg(not(unix))]
        let uid = 0;
        let directory = root.join(format!(
            "ibex-{}-{}-{uid}",
            env!("CARGO_PKG_VERSION"),
            std::env::consts::ARCH
        ));
        let storage = TrustedCacheDir::open_at(&directory)?;
        Some(Self {
            storage,
            directory,
            debug,
            portable,
            queued: HashMap::new(),
            bytes: 0,
        })
    }

    fn key(
        &self,
        resolver: &StandaloneResolver,
        opts: &CompileOptions,
    ) -> Option<(Digest, Option<PathBuf>)> {
        if !resolver.entry_canon.is_absolute() {
            return None;
        }
        let mut h = Sha256Hasher::new();
        h.update_field(b"ibex/node/compile-cache");
        h.update(&leaf_cache::exe_fingerprint()?);
        // Match a move only if entry and cache keep their relative layout.
        // Hooks own their module identifiers and may use arbitrary URLs.
        let root = if self.portable && matches!(resolver.mode, super::GraphMode::Runtime { .. }) {
            let dir = dunce::canonicalize(self.directory.parent()?).ok()?;
            let base = dir
                .ancestors()
                .find(|p| resolver.entry_canon.starts_with(p))?;
            h.update_field(dir.strip_prefix(base).ok()?.to_str()?.as_bytes());
            Some(base.to_owned()).filter(|p| p.parent().is_some())
        } else {
            None
        };
        if let Some(base) = &root {
            h.update_field(
                resolver
                    .entry_canon
                    .strip_prefix(base)
                    .ok()?
                    .to_str()?
                    .as_bytes(),
            );
        } else {
            h.update_field(opts.filename.as_bytes());
        }
        h.update(&[
            opts.return_module_namespace as u8,
            resolver.check_node_attributes() as u8,
        ]);
        Some((h.finalize(), root))
    }

    pub(super) fn compile(
        &mut self,
        mut resolver: StandaloneResolver,
        opts: &CompileOptions,
    ) -> (
        StandaloneResolver,
        Result<Vec<u8>, ibex_compile::CompileError>,
    ) {
        let Some((key, root)) = self.key(&resolver, opts) else {
            return resolver.compile(opts);
        };
        let path = &opts.filename;
        let name = leaf_cache::hex_encode(&key);
        if self.debug {
            resolver.cache_read = Some(self.directory.join(&name));
        }
        let saved = self
            .queued
            .get(&key)
            .map(|p| p.payload.clone())
            .or_else(|| self.storage.read_envelope(&name, &key));
        if let Some(saved) = saved {
            if let Some(bytes) = resolver.restore(saved, root.as_deref()) {
                if self.debug {
                    eprintln!(
                        "COMPILE_CACHE: cache for {path} was accepted, keeping the in-memory entry"
                    );
                    eprintln!("COMPILE_CACHE: skip {path} because cache was the same");
                }
                return (resolver, Ok(bytes));
            }
            if self.debug {
                eprintln!(
                    "COMPILE_CACHE: reading cache from {} for {path}: code hash mismatch: resolved graph changed",
                    self.directory.display()
                );
            }
            // Resolution changes counters, pending slots and diagnostics.
            // No partially replayed state may reach compilation on a miss.
            resolver = StandaloneResolver::new(
                resolver.entry_canon,
                resolver.ibx_mode,
                resolver.no_cache,
                resolver.mode,
            );
        }
        if self.debug {
            eprintln!(
                "COMPILE_CACHE: {path} was not initialized, initializing the in-memory entry"
            );
        }
        let nonce = RandomState::new().hash_one(key);
        resolver.portable = root.as_deref().map(|p| Portable::new(p, nonce));
        resolver.trace = Some(Vec::new());
        let (mut resolver, mut result) = resolver.compile(opts);
        let bound = if let Some(p) = &resolver.portable {
            let Some(bytes) = result.as_ref().ok().and_then(|bytes| p.bind(bytes)) else {
                // Report real source paths on errors, and keep the normal
                // compiler path available for unusually large string pools.
                return StandaloneResolver::new(
                    resolver.entry_canon,
                    resolver.ibx_mode,
                    resolver.no_cache,
                    resolver.mode,
                )
                .compile(opts);
            };
            Some(bytes)
        } else {
            None
        };
        if let (Ok(bytes), Some(trace)) = (&result, resolver.trace.take())
            && resolver.fatal_error.is_none()
            && resolver.unsupported_node.is_empty()
            && let Some(payload) = resolver.encode(nonce, trace, bytes)
        {
            if let Some(old) = self.queued.remove(&key) {
                self.bytes -= old.payload.len();
            }
            self.bytes += payload.len();
            self.queued.insert(
                key,
                Pending {
                    path: path.clone(),
                    payload,
                },
            );
            // Bound memory even for a long-running server without a flush.
            if self.bytes >= 16 * 1024 * 1024 || self.queued.len() >= 512 {
                self.flush();
            }
        }
        if self.debug && result.is_err() {
            eprintln!("COMPILE_CACHE: skip {path} because the cache was not initialized");
        }
        if let Some(bytes) = bound {
            result = Ok(bytes);
        }
        (resolver, result)
    }

    pub(crate) fn flush(&mut self) {
        for (key, pending) in self.queued.drain() {
            let name = leaf_cache::hex_encode(&key);
            let written = self.storage.write_envelope(&name, &key, &pending.payload);
            if self.debug {
                let status = if written { "success" } else { "failed" };
                eprintln!(
                    "COMPILE_CACHE: writing cache for {}: {status}",
                    pending.path
                );
            }
        }
        self.bytes = 0;
    }
}

impl Drop for CompileCache {
    fn drop(&mut self) {
        self.flush();
    }
}
