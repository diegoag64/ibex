//! @ref LLP 0019.003#3-built-in-identity-and-discovery — query the live host on demand.
//! No system addresses, account records or counters go into startup snapshots.
use super::{alloc_str_val, alloc_u8_array, throw_errno, throw_io};
use ibex_heap::ElementsKind;
use ibex_value::Value;
use ibex_vm::Vm;
use ibex_vm::array::{alloc_array, array_push};
use ibex_vm::coerce::to_string_val;
use std::ffi::CStr;
use std::io;
use std::mem::{MaybeUninit, offset_of};
use std::net::{Ipv4Addr, Ipv6Addr};
use std::ptr;

pub(super) const QUERY: u16 = 135;

// Keep variable-length records flat across the host boundary. Allocate
// after releasing the OS resources, with a single GC root for the result.
enum Field {
    Text(String),
    Number(f64),
    Bytes(Vec<u8>),
    Bool(bool),
    Null,
}
use Field::{Bytes, Number, Text};

fn array(vm: &mut Vm, values: Vec<Field>) -> Result<Value, Value> {
    let arr = alloc_array(vm, values.len(), ElementsKind::PackedValues)
        .map_err(|_| throw_io(vm, "Out of memory allocating OS result"))?;
    let mut scope = vm.root_scope();
    let root = scope.root(Value::from_object(arr));
    for field in values {
        let value = match field {
            Text(s) => alloc_str_val(scope.vm(), &s)?,
            Number(n) => Value::from_f64(n),
            Field::Bool(b) => Value::from_bool(b),
            Field::Null => Value::NULL,
            Bytes(b) => alloc_u8_array(scope.vm(), b)?,
        };
        let ptr = scope.get(root).as_ptr().unwrap();
        array_push(scope.vm(), ptr, value)
            .map_err(|_| throw_io(scope.vm(), "Out of memory building OS result"))?;
    }
    Ok(scope.get(root))
}

fn sysconf(key: libc::c_int) -> io::Result<u64> {
    // SAFETY: callers use fixed integer system parameters.
    let n = unsafe { libc::sysconf(key) };
    if n <= 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(n as u64)
    }
}

fn uname(key: &str) -> io::Result<String> {
    let mut info = MaybeUninit::<libc::utsname>::uninit();
    // SAFETY: uname fills each field with a NUL-terminated string on success.
    unsafe {
        if libc::uname(info.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        let info = info.assume_init();
        let text = match key {
            "release" => info.release.as_ptr(),
            "version" => info.version.as_ptr(),
            "hostname" => info.nodename.as_ptr(),
            "machine" => info.machine.as_ptr(),
            _ => info.sysname.as_ptr(),
        };
        Ok(CStr::from_ptr(text).to_string_lossy().into_owned())
    }
}

fn account() -> io::Result<Vec<Field>> {
    let mut buf = vec![0; 4096];
    loop {
        let mut entry = MaybeUninit::<libc::passwd>::uninit();
        let mut result = ptr::null_mut();
        // SAFETY: getpwuid_r returns pointers into buf on success. Copy the
        // public names before dropping buf, preserving non-UTF-8 file names.
        unsafe {
            let code = libc::getpwuid_r(
                libc::geteuid(),
                entry.as_mut_ptr(),
                buf.as_mut_ptr(),
                buf.len(),
                &mut result,
            );
            if code == libc::ERANGE && buf.len() < 1 << 20 {
                buf.resize(buf.len() * 2, 0);
                continue;
            }
            if code != 0 {
                return Err(io::Error::from_raw_os_error(code));
            }
            if result.is_null() {
                return Err(io::ErrorKind::NotFound.into());
            }
            let entry = entry.assume_init();
            let bytes = |p: *const libc::c_char| {
                Bytes(if p.is_null() {
                    Vec::new()
                } else {
                    CStr::from_ptr(p).to_bytes().to_vec()
                })
            };
            return Ok(vec![
                Number(entry.pw_uid as f64),
                Number(entry.pw_gid as f64),
                bytes(entry.pw_name),
                bytes(entry.pw_dir),
                bytes(entry.pw_shell),
            ]);
        }
    }
}

struct Interfaces(*mut libc::ifaddrs);

impl Drop for Interfaces {
    fn drop(&mut self) {
        // SAFETY: unique owner of the unmodified getifaddrs list.
        unsafe { libc::freeifaddrs(self.0) };
    }
}

// Darwin returns variable-length sockaddr_dl records. The link address
// follows the interface name and can extend past the inline sdl_data array.
#[cfg(target_os = "macos")]
unsafe fn link_address(addr: *const libc::sockaddr) -> Option<[u8; 6]> {
    // SAFETY: addr is a live getifaddrs record. Validate both offsets
    // against the OS-reported size before reading the variable-length data.
    unsafe {
        if (*addr).sa_family as i32 != libc::AF_LINK {
            return None;
        }
        let len = (*addr).sa_len as usize;
        let base = offset_of!(libc::sockaddr_dl, sdl_data);
        if len < base {
            return None;
        }
        let dl = addr.cast::<libc::sockaddr_dl>();
        let offset = base + (*dl).sdl_nlen as usize;
        if (*dl).sdl_alen < 6 || offset + 6 > len {
            return None;
        }
        Some(addr.cast::<u8>().add(offset).cast::<[u8; 6]>().read())
    }
}

#[cfg(target_os = "linux")]
unsafe fn link_address(addr: *const libc::sockaddr) -> Option<[u8; 6]> {
    // SAFETY: getifaddrs uses sockaddr_ll for AF_PACKET entries.
    unsafe {
        if (*addr).sa_family as i32 != libc::AF_PACKET {
            return None;
        }
        let link = &*addr.cast::<libc::sockaddr_ll>();
        (link.sll_halen >= 6).then(|| link.sll_addr[..6].try_into().unwrap())
    }
}

// A Darwin netmask may omit trailing zero octets. Never read beyond
// sa_len, even if the matching address has a full sockaddr_in{,6}.
unsafe fn mask_bytes<const N: usize>(mask: *const libc::sockaddr, offset: usize) -> [u8; N] {
    let mut bytes = [0; N];
    if !mask.is_null() {
        // SAFETY: the caller supplies the address field offset and width for
        // this live getifaddrs entry. Linux uses full-size socket addresses.
        unsafe {
            #[cfg(target_os = "macos")]
            let len = ((*mask).sa_len as usize).saturating_sub(offset).min(N);
            #[cfg(target_os = "linux")]
            let len = N;
            if len > 0 {
                ptr::copy_nonoverlapping(mask.cast::<u8>().add(offset), bytes.as_mut_ptr(), len);
            }
        }
    }
    bytes
}

fn cidr(address: &str, mask: &[u8]) -> Field {
    let ones: u32 = mask.iter().map(|b| b.count_ones()).sum();
    let prefix: u32 = mask.iter().take_while(|&&x| x == 255).count() as u32 * 8
        + mask
            .iter()
            .find(|&&x| x != 255)
            .map_or(0, |x| x.leading_ones());
    if ones == prefix {
        Text(format!("{address}/{prefix}"))
    } else {
        Field::Null
    }
}

fn interfaces() -> io::Result<Vec<Field>> {
    let mut first = ptr::null_mut();
    // SAFETY: first is an out pointer and is only consumed on success.
    if unsafe { libc::getifaddrs(&mut first) } != 0 {
        return Err(io::Error::last_os_error());
    }
    let list = Interfaces(first);
    let mut links = std::collections::HashMap::new();
    let mut records = Vec::new();
    let mut next = list.0;
    let wanted = (libc::IFF_UP | libc::IFF_RUNNING) as u32;
    // SAFETY: the list and its names and addresses stay live until the
    // guard drops. Each non-null address is read according to its family.
    while !next.is_null() {
        let entry = unsafe { &*next };
        next = entry.ifa_next;
        let addr = entry.ifa_addr;
        if addr.is_null() || entry.ifa_name.is_null() || entry.ifa_flags & wanted != wanted {
            continue;
        }
        let name = unsafe { CStr::from_ptr(entry.ifa_name) }
            .to_string_lossy()
            .into_owned();
        let family = unsafe { (*addr).sa_family as i32 };
        if family == libc::AF_INET || family == libc::AF_INET6 {
            records.push((name, family, entry));
        } else if let Some(mac) = unsafe { link_address(addr) } {
            links.insert(name, mac);
        }
    }
    let mut rows = Vec::with_capacity(records.len() * 7);
    for (name, family, entry) in records {
        let addr = entry.ifa_addr;
        let mask = entry.ifa_netmask;
        let (address, netmask, scope, prefix) = unsafe {
            if family == libc::AF_INET {
                let ip = Ipv4Addr::from(
                    (*addr.cast::<libc::sockaddr_in>())
                        .sin_addr
                        .s_addr
                        .to_ne_bytes(),
                )
                .to_string();
                let bits = mask_bytes::<4>(mask, offset_of!(libc::sockaddr_in, sin_addr));
                let prefix = cidr(&ip, &bits);
                (ip, Ipv4Addr::from(bits).to_string(), -1.0, prefix)
            } else {
                let v6 = &*addr.cast::<libc::sockaddr_in6>();
                let ip = Ipv6Addr::from(v6.sin6_addr.s6_addr).to_string();
                let bits = mask_bytes::<16>(mask, offset_of!(libc::sockaddr_in6, sin6_addr));
                let prefix = cidr(&ip, &bits);
                (
                    ip,
                    Ipv6Addr::from(bits).to_string(),
                    v6.sin6_scope_id as f64,
                    prefix,
                )
            }
        };
        let [a, b, c, d, e, f] = links.get(&name).copied().unwrap_or_default();
        let mac = format!("{a:02x}:{b:02x}:{c:02x}:{d:02x}:{e:02x}:{f:02x}");
        let internal = entry.ifa_flags & libc::IFF_LOOPBACK as u32 != 0;
        rows.extend([
            Text(name),
            Text(address),
            Text(netmask),
            Text(mac),
            Field::Bool(internal),
            prefix,
            Number(scope),
        ]);
    }
    Ok(rows)
}

#[cfg(target_os = "macos")]
mod platform {
    use super::*;

    // The kernel hands out a send right per mach_host_self call. Keep
    // one for this process instead of leaking a right per observation.
    #[expect(
        deprecated,
        reason = "use the existing libc bindings for these two Mach calls"
    )]
    fn host() -> libc::mach_port_t {
        static HOST: std::sync::OnceLock<libc::mach_port_t> = std::sync::OnceLock::new();
        // SAFETY: returns a send right for the current host.
        *HOST.get_or_init(|| unsafe { libc::mach_host_self() })
    }

    fn sysctl(name: &CStr, bytes: &mut [u8]) -> io::Result<usize> {
        let mut len = bytes.len();
        // SAFETY: fixed NUL-terminated key, sized destination, no write input.
        let result = unsafe {
            libc::sysctlbyname(
                name.as_ptr(),
                bytes.as_mut_ptr().cast(),
                &mut len,
                ptr::null_mut(),
                0,
            )
        };
        if result != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(len)
    }

    pub(super) fn memory(available: bool) -> io::Result<f64> {
        let mut stats = MaybeUninit::<libc::vm_statistics64>::zeroed();
        let mut count = libc::HOST_VM_INFO64_COUNT;
        // SAFETY: HOST_VM_INFO64_COUNT sizes this exact buffer in integer_t units.
        let pages = unsafe {
            if libc::host_statistics64(
                host(),
                libc::HOST_VM_INFO64,
                stats.as_mut_ptr().cast(),
                &mut count,
            ) != libc::KERN_SUCCESS
                || count == 0
            {
                return Err(io::Error::other("Cannot read memory statistics"));
            }
            let stats = stats.assume_init();
            let mut pages = u64::from(stats.free_count);
            if available {
                pages += u64::from(stats.inactive_count) + u64::from(stats.purgeable_count);
            }
            pages
        };
        Ok(pages as f64 * sysconf(libc::_SC_PAGESIZE)? as f64)
    }

    pub(super) fn uptime() -> io::Result<f64> {
        let mut buf = [0; size_of::<libc::timeval>()];
        if sysctl(c"kern.boottime", &mut buf)? != buf.len() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        // SAFETY: kern.boottime returns a timeval. The array may lack its alignment.
        let boot = unsafe { buf.as_ptr().cast::<libc::timeval>().read_unaligned() };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_err(io::Error::other)?;
        Ok(now.as_secs() as f64 - boot.tv_sec as f64)
    }

    pub(super) fn cpus() -> io::Result<Vec<Field>> {
        let mut model = [0; 512];
        sysctl(c"machdep.cpu.brand_string", &mut model)
            .or_else(|_| sysctl(c"hw.model", &mut model))?;
        let model = CStr::from_bytes_until_nul(&model)
            .map_err(io::Error::other)?
            .to_string_lossy();
        let mut hz = [0; 8];
        // libuv reports 2400 MHz on Apple CPUs that don't expose hw.cpufrequency.
        let speed = match sysctl(c"hw.cpufrequency", &mut hz) {
            Ok(_) if u64::from_ne_bytes(hz) > 0 => u64::from_ne_bytes(hz) / 1_000_000,
            _ => 2400,
        };
        let scale = (1000 / sysconf(libc::_SC_CLK_TCK)?) as f64;
        let (mut cores, mut len, mut info) = (0, 0, ptr::null_mut());
        // SAFETY: host_processor_info returns len integer_t values in a Mach
        // allocation. Copy the counters before returning that allocation.
        let ticks = unsafe {
            let status = libc::host_processor_info(
                host(),
                libc::PROCESSOR_CPU_LOAD_INFO,
                &mut cores,
                &mut info,
                &mut len,
            );
            if status != libc::KERN_SUCCESS || info.is_null() {
                return Err(io::Error::other("Cannot read CPU counters"));
            }
            let values = std::slice::from_raw_parts(info.cast::<u32>(), len as usize).to_vec();
            #[expect(
                deprecated,
                reason = "use the existing libc binding to release the Mach buffer"
            )]
            libc::vm_deallocate(
                libc::mach_task_self(),
                info as usize,
                len as usize * size_of::<libc::integer_t>(),
            );
            values
        };
        if ticks.len() != cores as usize * libc::CPU_STATE_MAX as usize {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut fields = Vec::with_capacity(cores as usize * 7);
        for cpu in ticks.as_chunks::<4>().0 {
            fields.extend([
                Text(model.to_string()),
                Number(speed as f64),
                Number(cpu[0] as f64 * scale),
                Number(cpu[3] as f64 * scale),
                Number(cpu[1] as f64 * scale),
                Number(cpu[2] as f64 * scale),
                Number(0.0),
            ]);
        }
        Ok(fields)
    }
}

#[cfg(target_os = "linux")]
mod platform {
    use super::*;
    use std::fs::read_to_string;

    pub(super) fn memory(available: bool) -> io::Result<f64> {
        if available
            && let Some((limit, Some(current))) = super::cgroup::memory()
            && limit as f64 <= total_memory()?
        {
            return Ok(limit.saturating_sub(current) as f64);
        }
        if let Ok(mem) = read_to_string("/proc/meminfo")
            && let Some(kb) = mem
                .lines()
                .find_map(|l| l.strip_prefix("MemAvailable:"))
                .and_then(|s| s.split_whitespace().next()?.parse::<u64>().ok())
        {
            return Ok(kb as f64 * 1024.0);
        }
        Ok(sysconf(libc::_SC_AVPHYS_PAGES)? as f64 * sysconf(libc::_SC_PAGESIZE)? as f64)
    }

    pub(super) fn uptime() -> io::Result<f64> {
        let mut ts = MaybeUninit::<libc::timespec>::uninit();
        // SAFETY: clock_gettime initializes ts on success.
        unsafe {
            if libc::clock_gettime(libc::CLOCK_BOOTTIME, ts.as_mut_ptr()) != 0 {
                return Err(io::Error::last_os_error());
            }
            Ok(ts.assume_init().tv_sec as f64)
        }
    }

    pub(super) fn cpus() -> io::Result<Vec<Field>> {
        let info = read_to_string("/proc/cpuinfo")?;
        let model = info
            .lines()
            .filter_map(|l| l.split_once(':'))
            .find(|(k, _)| matches!(k.trim(), "model name" | "Hardware" | "Processor"))
            .map_or("unknown", |(_, v)| v.trim());
        let scale = 1000.0 / sysconf(libc::_SC_CLK_TCK)? as f64;
        let mut fields = Vec::new();
        for line in read_to_string("/proc/stat")?.lines() {
            let mut parts = line.split_whitespace();
            let Some(id) = parts
                .next()
                .and_then(|s| s.strip_prefix("cpu"))
                .and_then(|s| s.parse::<usize>().ok())
            else {
                continue;
            };
            let speed = read_to_string(format!(
                "/sys/devices/system/cpu/cpu{id}/cpufreq/scaling_cur_freq"
            ))
            .ok()
            .and_then(|s| s.trim().parse::<u64>().ok())
            .unwrap_or(0)
                / 1000;
            let mut ticks = [0; 6];
            for (target, text) in ticks.iter_mut().zip(parts) {
                *target = text.parse::<u64>().map_err(io::Error::other)?;
            }
            fields.extend([Text(model.to_owned()), Number(speed as f64)]);
            for i in [0, 1, 2, 3, 5] {
                fields.push(Number((ticks[i] as f64 * scale).trunc()));
            }
        }
        Ok(fields)
    }
}

fn load_average() -> io::Result<Vec<Field>> {
    let mut values = [0.; 3];
    // SAFETY: getloadavg writes at most three doubles to the array.
    if unsafe { libc::getloadavg(values.as_mut_ptr(), 3) } != 3 {
        return Err(io::Error::last_os_error());
    }
    Ok(values.into_iter().map(Number).collect())
}

fn total_memory() -> io::Result<f64> {
    Ok(sysconf(libc::_SC_PHYS_PAGES)? as f64 * sysconf(libc::_SC_PAGESIZE)? as f64)
}

#[cfg(any(target_os = "linux", test))]
mod cgroup;

// @ref LLP 0019.003#3-built-in-identity-and-discovery — an OS constraint
// is independent of the per-VM heap budget and of current free memory.
fn constrained_memory() -> f64 {
    let limits = [libc::RLIMIT_AS, libc::RLIMIT_DATA]
        .into_iter()
        .filter_map(|kind| {
            let mut value = MaybeUninit::<libc::rlimit>::uninit();
            // SAFETY: read the output only on a successful getrlimit call.
            let soft = unsafe {
                if libc::getrlimit(kind, value.as_mut_ptr()) != 0 {
                    return None;
                }
                value.assume_init().rlim_cur
            };
            (soft != libc::RLIM_INFINITY).then_some(soft as f64)
        });
    #[cfg(target_os = "linux")]
    let limits = limits.chain(cgroup::memory().map(|(limit, _)| limit as f64));
    limits.reduce(f64::min).unwrap_or(0.0)
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — all CPU durations
// are microseconds. Query the calling OS thread for worker-local usage.
#[cfg(target_os = "macos")]
fn thread_usage() -> io::Result<Vec<Field>> {
    let mut info = MaybeUninit::<libc::thread_basic_info>::uninit();
    let mut count = libc::THREAD_BASIC_INFO_COUNT;
    // SAFETY: borrow the current pthread's Mach port, avoiding the new
    // send right acquired by mach_thread_self on every sample.
    let info = unsafe {
        let port = libc::pthread_mach_thread_np(libc::pthread_self());
        let status = libc::thread_info(
            port,
            libc::THREAD_BASIC_INFO as libc::thread_flavor_t,
            info.as_mut_ptr().cast(),
            &mut count,
        );
        if status != libc::KERN_SUCCESS || count != libc::THREAD_BASIC_INFO_COUNT {
            return Err(io::Error::other("Cannot read thread CPU time"));
        }
        info.assume_init()
    };
    let micros = |t: libc::time_value_t| Number(t.seconds as f64 * 1e6 + t.microseconds as f64);
    Ok(vec![micros(info.user_time), micros(info.system_time)])
}

fn usage(op: &str) -> io::Result<Vec<Field>> {
    #[cfg(target_os = "macos")]
    if op == "threadCpuUsage" {
        return thread_usage();
    }
    let who = libc::RUSAGE_SELF;
    #[cfg(target_os = "linux")]
    let who = if op == "threadCpuUsage" {
        libc::RUSAGE_THREAD
    } else {
        who
    };
    let mut sample = MaybeUninit::<libc::rusage>::zeroed();
    // SAFETY: getrusage writes to this caller-owned structure before we read it.
    let r = unsafe {
        if libc::getrusage(who, sample.as_mut_ptr()) != 0 {
            return Err(io::Error::last_os_error());
        }
        sample.assume_init()
    };
    let micros = |t: libc::timeval| Number(t.tv_sec as f64 * 1e6 + t.tv_usec as f64);
    let mut fields = vec![micros(r.ru_utime), micros(r.ru_stime)];
    if op == "resourceUsage" {
        // Darwin reports bytes. Node and Linux use KiB.
        let rss = if cfg!(target_os = "macos") {
            r.ru_maxrss / 1024
        } else {
            r.ru_maxrss
        };
        fields.extend(
            [
                rss,
                r.ru_ixrss,
                r.ru_idrss,
                r.ru_isrss,
                r.ru_minflt,
                r.ru_majflt,
                r.ru_nswap,
                r.ru_inblock,
                r.ru_oublock,
                r.ru_msgsnd,
                r.ru_msgrcv,
                r.ru_nsignals,
                r.ru_nvcsw,
                r.ru_nivcsw,
            ]
            .map(|n| Number(n as f64)),
        );
    }
    Ok(fields)
}

// @ref LLP 0019.003#3-built-in-identity-and-discovery — read the dynamic
// loader at report time, including addons loaded since the last report.
#[cfg(target_os = "linux")]
fn shared_objects() -> Vec<Field> {
    unsafe extern "C" fn collect(
        info: *mut libc::dl_phdr_info,
        _: usize,
        out: *mut libc::c_void,
    ) -> libc::c_int {
        // SAFETY: dl_iterate_phdr supplies a live entry for this callback
        // and passes back our exclusive vector for this synchronous walk.
        unsafe {
            let name = (*info).dlpi_name;
            if !name.is_null() && *name != 0 {
                let path = CStr::from_ptr(name).to_string_lossy().into_owned();
                (*out.cast::<Vec<Field>>()).push(Text(path));
            }
        }
        0
    }
    let mut paths = Vec::<Field>::new();
    // SAFETY: collect copies every name before returning to the loader.
    unsafe { libc::dl_iterate_phdr(Some(collect), ptr::from_mut(&mut paths).cast()) };
    paths
}

#[cfg(target_os = "macos")]
#[allow(deprecated, reason = "use the two dyld declarations in our existing libc dependency")]
fn shared_objects() -> Vec<Field> {
    // SAFETY: dyld owns these terminated strings. Copy them immediately
    // and tolerate missing indices if the list changes during the walk.
    unsafe {
        let mut paths = Vec::new();
        for i in 0..libc::_dyld_image_count() {
            let name = libc::_dyld_get_image_name(i);
            if !name.is_null() {
                paths.push(Text(CStr::from_ptr(name).to_string_lossy().into_owned()));
            }
        }
        paths
    }
}

fn user_limits() -> Vec<Field> {
    let field = |value: libc::rlim_t| {
        if value == libc::RLIM_INFINITY {
            Text("unlimited".into())
        } else {
            Number(value as f64)
        }
    };
    let mut fields = Vec::new();
    for (key, kind) in [
        ("core_file_size_blocks", libc::RLIMIT_CORE),
        ("data_seg_size_bytes", libc::RLIMIT_DATA),
        ("file_size_blocks", libc::RLIMIT_FSIZE),
        ("max_locked_memory_bytes", libc::RLIMIT_MEMLOCK),
        ("max_memory_size_bytes", libc::RLIMIT_RSS),
        ("open_files", libc::RLIMIT_NOFILE),
        ("stack_size_bytes", libc::RLIMIT_STACK),
        ("cpu_time_seconds", libc::RLIMIT_CPU),
        ("max_user_processes", libc::RLIMIT_NPROC),
        ("virtual_memory_bytes", libc::RLIMIT_AS),
    ] {
        let mut value = MaybeUninit::<libc::rlimit>::uninit();
        // SAFETY: only read a limit which the OS has populated.
        let limit = unsafe {
            if libc::getrlimit(kind, value.as_mut_ptr()) != 0 {
                continue;
            }
            value.assume_init()
        };
        fields.extend([Text(key.into()), field(limit.rlim_cur), field(limit.rlim_max)]);
    }
    fields
}

fn priority(vm: &mut Vm, args: &[Value], set: bool) -> Result<Value, Value> {
    let int = |index: usize| {
        args.get(index)
            .and_then(|v| v.as_f64())
            .filter(|&n| (n as i32) as f64 == n)
            .map(|n| n as i32)
    };
    let pid = int(1).ok_or_else(|| throw_io(vm, "Invalid pid"))? as libc::id_t;
    // SAFETY: the kernel checks process ownership. getpriority can return
    // -1 as a valid nice value, so test errno on the calling thread too.
    let result = unsafe {
        if set {
            let n = int(2)
                .filter(|n| (-20..=19).contains(n))
                .ok_or_else(|| throw_io(vm, "Invalid priority"))?;
            libc::setpriority(libc::PRIO_PROCESS, pid, n)
        } else {
            #[cfg(target_os = "macos")]
            let errno = libc::__error();
            #[cfg(target_os = "linux")]
            let errno = libc::__errno_location();
            *errno = 0;
            libc::getpriority(libc::PRIO_PROCESS, pid)
        }
    };
    if result == -1 {
        let err = io::Error::last_os_error();
        let errno = err.raw_os_error().unwrap_or(0);
        if errno != 0 {
            let code = match errno {
                libc::ESRCH => "ESRCH",
                libc::EACCES => "EACCES",
                libc::EPERM => "EPERM",
                libc::EINVAL => "EINVAL",
                _ => "UNKNOWN",
            };
            let message = err
                .to_string()
                .split(" (os error")
                .next()
                .unwrap()
                .to_lowercase();
            return array(
                vm,
                vec![Number(-(errno as f64)), Text(code.into()), Text(message)],
            );
        }
    }
    Ok(Value::from_f64(result as f64))
}

pub(super) fn dispatch(vm: &mut Vm, args: &[Value]) -> Result<Value, Value> {
    // @ref LLP 0019.003#45-worker-threads — source workers use an embedded
    // configuration for process control, but pools query the machine there.
    let embedded = super::EMBEDDED_CONFIG.with(|config| config.borrow().is_some());
    #[cfg(feature = "workers")]
    let embedded = embedded && !super::workers::is_worker();
    if embedded {
        return Err(throw_io(vm, "OS queries unavailable in the embedded host"));
    }
    let key = to_string_val(vm, args.first().copied().unwrap_or(Value::UNDEFINED))?;
    let op = key.as_str();
    let fields = match op {
        "getPriority" | "setPriority" => return priority(vm, args, op == "setPriority"),
        "type" | "release" | "version" | "machine" | "hostname" => {
            let text = uname(op).map_err(|e| throw_errno(vm, &e, "uname", None))?;
            return alloc_str_val(vm, &text);
        }
        "cpuUsage" | "threadCpuUsage" | "resourceUsage" => usage(op),
        "totalmem" | "freemem" | "availableMemory" | "constrainedMemory" | "uptime" => {
            let value = match op {
                "totalmem" => total_memory(),
                "freemem" | "availableMemory" => platform::memory(op == "availableMemory"),
                "constrainedMemory" => Ok(constrained_memory()),
                _ => platform::uptime(),
            }
            .map_err(|e| throw_errno(vm, &e, op, None))?;
            return Ok(Value::from_f64(value));
        }
        "networkInterfaces" => interfaces(),
        "sharedObjects" => Ok(shared_objects()),
        "userLimits" => Ok(user_limits()),
        "glibcVersionRuntime" => {
            #[cfg(all(target_os = "linux", target_env = "gnu"))]
            {
                // SAFETY: glibc returns a static, NUL-terminated version.
                let version = unsafe { CStr::from_ptr(libc::gnu_get_libc_version()) };
                return alloc_str_val(vm, &version.to_string_lossy());
            }
            #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
            return Ok(Value::UNDEFINED);
        }
        "cpus" => platform::cpus(),
        "userInfo" => account(),
        "loadavg" => load_average(),
        _ => return Err(throw_io(vm, "Unsupported OS query")),
    }
    .map_err(|e| throw_errno(vm, &e, op, None))?;
    array(vm, fields)
}
