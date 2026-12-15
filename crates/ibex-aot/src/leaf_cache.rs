//! Hardened, fail-closed, content-addressed `.ibx.ts` leaf cache (`LLP 0026.003`).
//!
//! Security & soundness invariants:
//! - Private user cache root only (`$IBEX_LEAF_CACHE_DIR`, `$XDG_CACHE_HOME/ibex3/leaf-cache/v1`,
//!   `$HOME/.cache/ibex3/leaf-cache/v1`, or macOS `$HOME/Library/Caches/ibex3/leaf-cache/v1`);
//!   **never** falls back to shared `/tmp`.
//! - On Unix, holds an `fstat`-validated directory FD (`O_DIRECTORY | O_NOFOLLOW`, owned by
//!   `geteuid()`, mode `& 0o077 == 0`) and performs all reads, exclusive temp creates
//!   (`O_CREAT | O_EXCL | O_NOFOLLOW`, `0o600`), `renameat`, and `unlinkat` relative to `dirfd`.
//! - Once-per-process full cryptographic SHA-256 of `std::env::current_exe()` prevents stale
//!   cache reuse across local compiler rebuilds.
//! - Binary envelope validates magic, key SHA-256, payload length, and payload SHA-256 on every
//!   load; corrupt or mismatched entries are unlinked and treated as cache misses.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

const ENVELOPE_MAGIC: &[u8; 8] = b"IBXC0001";
const MAX_CACHE_FILE_BYTES: usize = 64 * 1024 * 1024;
const MAX_CACHE_ENTRIES: usize = 512;
const MAX_CACHE_TOTAL_BYTES: u64 = 256 * 1024 * 1024;

// @ref LLP 0019.003#6-source-loader — fingerprinting the executable is
// now on the startup path of tools like tsc. Use the same accelerated
// SHA-256 as the CLI, preserving the existing leaf key framing.
#[derive(Clone, Default)]
pub struct Sha256Hasher(sha2::Sha256);

impl Sha256Hasher {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn update(&mut self, data: &[u8]) {
        sha2::Digest::update(&mut self.0, data);
    }

    pub fn update_field(&mut self, field: &[u8]) {
        self.update(&(field.len() as u64).to_le_bytes());
        self.update(field);
    }

    pub fn finalize(self) -> [u8; 32] {
        sha2::Digest::finalize(self.0).into()
    }
}

pub fn sha256_bytes(data: &[u8]) -> [u8; 32] {
    let mut h = Sha256Hasher::new();
    h.update(data);
    h.finalize()
}

pub fn hex_encode(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Once-per-process cryptographic SHA-256 of the running executable (`LLP 0026.003` §2.2).
/// Returns `None` (disabling cache) if `current_exe()` cannot be read.
pub fn exe_fingerprint() -> Option<[u8; 32]> {
    static FP: OnceLock<Option<[u8; 32]>> = OnceLock::new();
    *FP.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        let mut f = std::fs::File::open(exe).ok()?;
        let mut h = Sha256Hasher::new();
        let mut buf = [0u8; 65536];
        loop {
            let n = std::io::Read::read(&mut f, &mut buf).ok()?;
            if n == 0 {
                break;
            }
            h.update(&buf[..n]);
        }
        Some(h.finalize())
    })
}

/// Resolve the default private user cache root (never `/tmp`).
pub fn resolve_cache_dir(no_cache: bool) -> Option<PathBuf> {
    if no_cache || std::env::var_os("IBEX_NO_CACHE").is_some_and(|v| v == "1" || v == "true") {
        return None;
    }
    if let Some(explicit) = std::env::var_os("IBEX_LEAF_CACHE_DIR") {
        let p = PathBuf::from(explicit);
        return if p.as_os_str().is_empty() { None } else { Some(p) };
    }
    #[cfg(target_os = "macos")]
    {
        let home = std::env::var_os("HOME")?;
        if home.is_empty() {
            return None;
        }
        Some(PathBuf::from(home).join("Library/Caches/ibex3/leaf-cache/v1"))
    }
    #[cfg(not(target_os = "macos"))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME")
            && !xdg.is_empty()
        {
            return Some(PathBuf::from(xdg).join("ibex3/leaf-cache/v1"));
        }
        let home = std::env::var_os("HOME")?;
        if home.is_empty() {
            return None;
        }
        Some(PathBuf::from(home).join(".cache/ibex3/leaf-cache/v1"))
    }
}

fn is_safe_entry_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 128
        && !name.starts_with('.')
        && name
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'z' | b'.' | b'_' | b'-'))
}

pub fn encode_envelope(key: &[u8; 32], payload: &[u8]) -> Vec<u8> {
    let payload_sha = sha256_bytes(payload);
    let mut out = Vec::with_capacity(8 + 32 + 32 + 8 + payload.len());
    out.extend_from_slice(ENVELOPE_MAGIC);
    out.extend_from_slice(key);
    out.extend_from_slice(&payload_sha);
    out.extend_from_slice(&(payload.len() as u64).to_le_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn decode_envelope<'a>(raw: &'a [u8], expected_key: &[u8; 32]) -> Option<&'a [u8]> {
    if raw.len() < 80 || &raw[..8] != ENVELOPE_MAGIC {
        return None;
    }
    if &raw[8..40] != expected_key {
        return None;
    }
    let expected_sha = &raw[40..72];
    let payload_len = u64::from_le_bytes(raw[72..80].try_into().ok()?) as usize;
    let payload = raw.get(80..80 + payload_len)?;
    if raw.len() != 80 + payload_len {
        return None;
    }
    if sha256_bytes(payload) != expected_sha {
        return None;
    }
    Some(payload)
}

/// Owner-validated, dirfd-pinned cache directory handle (`LLP 0026.003` §2.2).
pub struct TrustedCacheDir {
    #[cfg(unix)]
    dirfd: libc::c_int,
    root: PathBuf,
}

#[cfg(unix)]
impl Drop for TrustedCacheDir {
    fn drop(&mut self) {
        if self.dirfd >= 0 {
            unsafe {
                libc::close(self.dirfd);
            }
        }
    }
}

impl TrustedCacheDir {
    /// Open (creating if absent with `0o700`) and strictly validate ownership + non-symlink mode.
    pub fn open(no_cache: bool) -> Option<Self> {
        let root = resolve_cache_dir(no_cache)?;
        Self::open_at(&root)
    }

    pub fn open_at(root: &Path) -> Option<Self> {
        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::os::unix::ffi::OsStrExt;
            use std::os::unix::fs::DirBuilderExt;

            if !root.exists() {
                if let Some(parent) = root.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                let _ = std::fs::DirBuilder::new()
                    .recursive(true)
                    .mode(0o700)
                    .create(root);
            }
            let c_path = CString::new(root.as_os_str().as_bytes()).ok()?;
            let flags = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            let fd = unsafe { libc::open(c_path.as_ptr(), flags) };
            if fd < 0 {
                return None;
            }
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstat(fd, &mut st) } != 0 {
                unsafe { libc::close(fd) };
                return None;
            }
            let euid = unsafe { libc::geteuid() };
            let is_dir = (st.st_mode & libc::S_IFMT) == libc::S_IFDIR;
            let private_mode = (st.st_mode & 0o077) == 0;
            if !is_dir || st.st_uid != euid || !private_mode {
                unsafe { libc::close(fd) };
                return None;
            }
            Some(Self {
                dirfd: fd,
                root: root.to_path_buf(),
            })
        }
        #[cfg(not(unix))]
        {
            std::fs::create_dir_all(root).ok()?;
            Some(Self {
                root: root.to_path_buf(),
            })
        }
    }

    pub fn read_envelope(&self, entry_name: &str, expected_key: &[u8; 32]) -> Option<Vec<u8>> {
        let raw = self.read_raw(entry_name)?;
        match decode_envelope(&raw, expected_key) {
            Some(payload) => Some(payload.to_vec()),
            None => {
                self.remove(entry_name);
                None
            }
        }
    }

    pub fn write_envelope(&self, entry_name: &str, key: &[u8; 32], payload: &[u8]) -> bool {
        let env = encode_envelope(key, payload);
        let written = self.write_raw(entry_name, &env);
        if written {
            self.maybe_evict();
        }
        written
    }

    pub fn remove(&self, entry_name: &str) {
        if !is_safe_entry_name(entry_name) {
            return;
        }
        #[cfg(unix)]
        {
            if let Ok(c_name) = std::ffi::CString::new(entry_name) {
                unsafe {
                    libc::unlinkat(self.dirfd, c_name.as_ptr(), 0);
                }
            }
        }
        #[cfg(not(unix))]
        {
            let _ = std::fs::remove_file(self.root.join(entry_name));
        }
    }

    fn read_raw(&self, entry_name: &str) -> Option<Vec<u8>> {
        if !is_safe_entry_name(entry_name) {
            return None;
        }
        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::io::Read;
            use std::os::unix::io::FromRawFd;

            let c_name = CString::new(entry_name).ok()?;
            let fd = unsafe {
                libc::openat(
                    self.dirfd,
                    c_name.as_ptr(),
                    libc::O_RDONLY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                )
            };
            if fd < 0 {
                return None;
            }
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            if unsafe { libc::fstat(fd, &mut st) } != 0
                || (st.st_mode & libc::S_IFMT) != libc::S_IFREG
                || st.st_size < 0
                || (st.st_size as usize) > MAX_CACHE_FILE_BYTES
            {
                unsafe { libc::close(fd) };
                return None;
            }
            let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
            let mut buf = Vec::with_capacity(st.st_size as usize);
            f.read_to_end(&mut buf).ok()?;
            Some(buf)
        }
        #[cfg(not(unix))]
        {
            let p = self.root.join(entry_name);
            let meta = std::fs::symlink_metadata(&p).ok()?;
            if !meta.file_type().is_file() || meta.len() as usize > MAX_CACHE_FILE_BYTES {
                return None;
            }
            std::fs::read(&p).ok()
        }
    }

    fn write_raw(&self, entry_name: &str, bytes: &[u8]) -> bool {
        if !is_safe_entry_name(entry_name) || bytes.len() > MAX_CACHE_FILE_BYTES {
            return false;
        }
        #[cfg(unix)]
        {
            use std::ffi::CString;
            use std::io::Write;
            use std::os::unix::io::FromRawFd;
            use std::sync::atomic::{AtomicU64, Ordering};

            static TMP_SEQ: AtomicU64 = AtomicU64::new(0);
            let seq = TMP_SEQ.fetch_add(1, Ordering::Relaxed);
            let tmp_name = format!(
                "{:08x}_{:08x}.tmp",
                std::process::id(),
                seq as u32 ^ ((seq >> 32) as u32)
            );
            let Ok(c_tmp) = CString::new(tmp_name.as_str()) else {
                return false;
            };
            let Ok(c_dst) = CString::new(entry_name) else {
                return false;
            };
            let flags =
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC;
            let fd = unsafe { libc::openat(self.dirfd, c_tmp.as_ptr(), flags, 0o600 as libc::c_uint) };
            if fd < 0 {
                return false;
            }
            let mut f = unsafe { std::fs::File::from_raw_fd(fd) };
            if f.write_all(bytes).is_err() || f.flush().is_err() {
                drop(f);
                unsafe { libc::unlinkat(self.dirfd, c_tmp.as_ptr(), 0) };
                return false;
            }
            drop(f);
            let rc = unsafe { libc::renameat(self.dirfd, c_tmp.as_ptr(), self.dirfd, c_dst.as_ptr()) };
            if rc != 0 {
                unsafe { libc::unlinkat(self.dirfd, c_tmp.as_ptr(), 0) };
                return false;
            }
            true
        }
        #[cfg(not(unix))]
        {
            let tmp = self.root.join(format!("{}.tmp", std::process::id()));
            if std::fs::write(&tmp, bytes).is_err() {
                let _ = std::fs::remove_file(&tmp);
                return false;
            }
            std::fs::rename(&tmp, self.root.join(entry_name)).is_ok()
        }
    }

    fn maybe_evict(&self) {
        let Ok(rd) = std::fs::read_dir(&self.root) else {
            return;
        };
        let mut entries: Vec<(std::time::SystemTime, u64, String)> = Vec::new();
        let mut total_bytes = 0u64;
        for ent in rd.flatten() {
            let Some(name) = ent.file_name().to_str().map(str::to_owned) else {
                continue;
            };
            if !is_safe_entry_name(&name) {
                continue;
            }
            let Ok(meta) = ent.metadata() else { continue };
            if !meta.is_file() {
                continue;
            }
            let len = meta.len();
            let mtime = meta.modified().unwrap_or(std::time::UNIX_EPOCH);
            total_bytes = total_bytes.saturating_add(len);
            entries.push((mtime, len, name));
        }
        if entries.len() <= MAX_CACHE_ENTRIES && total_bytes <= MAX_CACHE_TOTAL_BYTES {
            return;
        }
        entries.sort_by_key(|e| e.0);
        let target_count = (MAX_CACHE_ENTRIES * 3) / 4;
        let target_bytes = (MAX_CACHE_TOTAL_BYTES * 3) / 4;
        let mut count = entries.len();
        for (_, len, name) in entries {
            if count <= target_count && total_bytes <= target_bytes {
                break;
            }
            self.remove(&name);
            count -= 1;
            total_bytes = total_bytes.saturating_sub(len);
        }
    }
}

/// Resolve the exact compiler identity (`resolved_path + cc --version stdout`) once per `cc` name.
pub fn resolve_cc_identity(cc: &str) -> Option<(String, String)> {
    use std::collections::HashMap;
    use std::sync::Mutex;
    type CcIdentityMap = HashMap<String, Option<(String, String)>>;
    static CC_CACHE: OnceLock<Mutex<CcIdentityMap>> = OnceLock::new();
    let map = CC_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = map.lock().ok()?.get(cc).cloned() {
        return hit;
    }
    let resolved = if Path::new(cc).is_absolute() || cc.contains(std::path::MAIN_SEPARATOR) {
        std::fs::canonicalize(cc)
            .unwrap_or_else(|_| PathBuf::from(cc))
            .display()
            .to_string()
    } else if let Some(path_var) = std::env::var_os("PATH") {
        std::env::split_paths(&path_var)
            .map(|d| d.join(cc))
            .find(|p| p.is_file())
            .and_then(|p| std::fs::canonicalize(&p).ok().or(Some(p)))
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| cc.to_owned())
    } else {
        cc.to_owned()
    };
    let out = std::process::Command::new(cc).arg("--version").output().ok()?;
    let ver = if out.status.success() {
        String::from_utf8_lossy(&out.stdout).into_owned()
    } else {
        return None;
    };
    let val = Some((resolved, ver));
    if let Ok(mut g) = map.lock() {
        g.insert(cc.to_owned(), val.clone());
    }
    val
}

/// Compute the complete Tier B leaf `.o` SHA-256 key (`LLP 0026.003` §2.2).
/// Returns `None` if caching is disallowed (e.g., `--target-cpu native` or unreadable executable).
pub fn tier_b_object_key(
    cc: &str,
    cc_flags: &[String],
    target_cpu: Option<&str>,
    leaf_c: &str,
) -> Option<[u8; 32]> {
    if target_cpu.is_some_and(|c| c.eq_ignore_ascii_case("native")) {
        return None;
    }
    let exe_fp = exe_fingerprint()?;
    let (resolved_cc, cc_ver) = resolve_cc_identity(cc)?;
    let mut h = Sha256Hasher::new();
    h.update_field(b"ibx-tier-b-v1");
    h.update_field(&exe_fp);
    h.update_field(resolved_cc.as_bytes());
    h.update_field(cc_ver.as_bytes());
    h.update_field(std::env::consts::ARCH.as_bytes());
    h.update_field(std::env::consts::OS.as_bytes());
    h.update_field(&(cc_flags.len() as u64).to_le_bytes());
    for f in cc_flags {
        h.update_field(f.as_bytes());
    }
    for env_key in ["SDKROOT", "MACOSX_DEPLOYMENT_TARGET", "CPATH", "C_INCLUDE_PATH"] {
        h.update_field(env_key.as_bytes());
        let val = std::env::var(env_key).unwrap_or_default();
        h.update_field(val.as_bytes());
    }
    h.update_field(leaf_c.as_bytes());
    Some(h.finalize())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sha256_matches_fips_abc_vector() {
        let got = hex_encode(&sha256_bytes(b"abc"));
        assert_eq!(
            got,
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn trusted_cache_roundtrip_corruption_and_world_writable_rejection() {
        let td = std::env::temp_dir().join(format!(
            "ibex_leaf_cache_test_{}_{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let priv_dir = td.join("priv");
        let cache = TrustedCacheDir::open_at(&priv_dir).expect("open private cache");
        let key = sha256_bytes(b"test-key");
        let name = format!("{}.o", hex_encode(&key));
        cache.write_envelope(&name, &key, b"hello object bytes");
        assert_eq!(
            cache.read_envelope(&name, &key).as_deref(),
            Some(b"hello object bytes".as_slice())
        );

        // Flip a bit in the stored entry -> must detect corruption, return None, and unlink!
        let entry_path = priv_dir.join(&name);
        let mut raw = std::fs::read(&entry_path).unwrap();
        let last = raw.len() - 1;
        raw[last] ^= 0x01;
        std::fs::write(&entry_path, &raw).unwrap();
        assert!(cache.read_envelope(&name, &key).is_none());
        assert!(!entry_path.exists());

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            // World-writable directory must be rejected!
            let bad_dir = td.join("world");
            std::fs::create_dir_all(&bad_dir).unwrap();
            std::fs::set_permissions(&bad_dir, std::fs::Permissions::from_mode(0o777)).unwrap();
            assert!(
                TrustedCacheDir::open_at(&bad_dir).is_none(),
                "0777 cache dir must be refused"
            );

            // Symlinked cache root must be rejected!
            let link_dir = td.join("link");
            std::os::unix::fs::symlink(&priv_dir, &link_dir).unwrap();
            assert!(
                TrustedCacheDir::open_at(&link_dir).is_none(),
                "symlinked cache root must be refused"
            );
        }

        let _ = std::fs::remove_dir_all(&td);
    }
}
