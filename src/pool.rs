//! The fixed memory pool. Unless the admin starts the app with `--memory unlimited`, all Rust
//! code allocates from a pool that can never grow. Running out aborts the process, so the limits below are chosen
//! so that the pool cannot be overbooked: a request waits instead.

use std::{alloc::{GlobalAlloc, Layout, System}, sync::{atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering::Relaxed}, OnceLock}, time::Instant};
use talc::{ClaimOnOom, Span, Talc, Talck};

const KB: usize = 1024;
/// With 8 MB for the whole app. The rest is for SQLite, Linux, and the program itself.
const SIZE: usize = 2560 * KB;

/// Largest request body. Parsing needs a second copy, so it counts twice.
pub const MAX_BODY: usize = 120 * KB;
/// Largest request head.
pub const MAX_HEAD: usize = 8 * KB;
/// Sign-ins at the same time. They keep the processor busy, so more memory doesn't help.
pub const MAX_LOGINS: usize = 4;

/// How much may happen at the same time. What doesn't fit waits.
#[derive(Debug)]
pub struct Limits {
    /// Open browser connections. More than this wait in the kernel's queue, where they
    /// cost nothing here. Each open one also costs Linux up to 20 KB of its own memory,
    /// which counts towards the limit: 256 uploads at once went over 8 MB.
    pub conns: usize,
    /// Connections that may stand in line for a reply; the rest stay free for normal pages.
    pub line: usize,
    /// Replies being generated. Each may need a second connection, for the files that its browser sends.
    pub chats: usize,
    /// Room for request bodies and pages of history, in KB, shared by all requests.
    pub room_kb: usize,
    /// Request heads that arrive in pieces.
    pub partial: usize,
    /// Model lists being fetched for the model picker.
    pub lists: usize,
    /// Files being uploaded. They need no memory of the pool, but connections.
    pub uploads: usize,
    /// How many of them get a large buffer from Linux, which makes uploads from far away about
    /// seven times as fast. It costs up to 128 KB each, and giving it to all went over 8 MB.
    pub fast: usize,
    /// Programs of models in the sandbox, and Claude Code. They have their own memory, outside of ours.
    pub code: usize,
    pub programs: usize,
    /// Connections to a MySQL database. Requests wait for a free one.
    pub database: usize,
}

/// The smallest size, and the one all others are calculated from: `make mem` proves it.
pub const MIN_MB: u64 = 8;
const BASE: Limits = Limits { conns: 128, line: 72, chats: 18, room_kb: 256, partial: 14, lists: 2, uploads: 16, fast: 4, code: 2, programs: 2, database: 4 };
/// About as many connections as one processor core can serve.
const MOST_MB: u64 = 640;

/// Measured: about 2 KB for somebody in line, and 5 KB for a request that is being worked on.
const PER_CONN: usize = 2900;
/// Most of it is for HTTPS: up to 32 KB for what arrives and 16 KB for what it says, measured with `make mem`.
const PER_CHAT: usize = 70 * KB;
const PER_LIST: usize = 88 * KB;
/// A run of Claude Code, on top of the chat that it answers in.
const PER_PROGRAM: usize = 48 * KB;
const PER_LOGIN: usize = 8 * KB;
/// With MySQL, the 1 MB that SQLite may use is free, and the pool gets a part of it for the connections.
const FOR_MYSQL: usize = 384 * KB;
/// What the app needs while nothing happens.
const SAFETY: usize = 264 * KB;
const fn needs(l: &Limits) -> usize { l.conns * PER_CONN + l.chats * PER_CHAT + l.room_kb * KB + l.partial * MAX_HEAD + l.lists * PER_LIST + l.programs * PER_PROGRAM + MAX_LOGINS * PER_LOGIN + SAFETY }
// Everything that can be in use at once has to fit. If this fails to compile, lower a limit.
const _: () = assert!(needs(&BASE) <= SIZE);
const _: () = assert!(2 * MAX_BODY <= BASE.room_kb * KB && BASE.line + 2 * BASE.chats < BASE.conns);

/// `n` at 8 MB becomes this with `mb`: twice the memory allows twice of everything.
fn scale(n: usize, mb: u64) -> usize { (n as u64 * mb / MIN_MB) as usize }

impl Limits {
    /// `None` stands for unlimited memory, `files` is how many files Linux lets us open.
    pub fn new(mb: Option<u64>, files: u64) -> Limits {
        let mb = mb.unwrap_or(MOST_MB).min(MOST_MB).min(files / 2 * MIN_MB / BASE.conns as u64).max(MIN_MB);
        let s = |n| scale(n, mb);
        Limits { conns: s(BASE.conns), line: s(BASE.line), chats: s(BASE.chats), room_kb: s(BASE.room_kb), partial: s(BASE.partial), lists: s(BASE.lists), uploads: s(BASE.uploads), fast: s(BASE.fast), code: s(BASE.code), programs: s(BASE.programs), database: s(BASE.database).min(32) }
    }
}

static UNLIMITED: AtomicBool = AtomicBool::new(false);
static TOTAL: AtomicUsize = AtomicUsize::new(SIZE);
/// `None` if there is no limit.
pub fn size_kb() -> Option<usize> { (!UNLIMITED.load(Relaxed)).then(|| TOTAL.load(Relaxed) / KB) }

/// Makes the pool as large as `mb` allows. Called once, before anything else runs.
pub fn resize(mb: Option<u64>, mysql: bool) -> Result<(), String> {
    let Some(mb) = mb else { UNLIMITED.store(true, Relaxed); return Ok(()) };
    let total = scale(SIZE + if mysql { FOR_MYSQL } else { 0 }, mb);
    if total <= SIZE { return Ok(()) }
    let Ok(l) = Layout::from_size_align(total - SIZE, 4096) else { return Err("--memory is too large for this computer".into()) };
    // SAFETY: the size isn't 0, and the block is never given back or used for anything else.
    unsafe {
        let p = System.alloc(l);
        if p.is_null() || POOL.0.lock().claim(Span::from_base_size(p, l.size())).is_err() { return Err("--memory is more than this computer can give".into()) }
    }
    TOTAL.store(total, Relaxed);
    Ok(())
}

static mut ARENA: [u8; SIZE] = [0; SIZE];
static USED: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
/// The most that was in use since free memory was last given back to Linux.
static HIGH: AtomicUsize = AtomicUsize::new(0);

pub fn used_kb() -> usize { USED.load(Relaxed) / KB }
pub fn peak_kb() -> usize { PEAK.load(Relaxed) / KB }

struct Pool(Talck<spin::Mutex<()>, ClaimOnOom>);

fn add(n: usize) {
    let used = USED.fetch_add(n, Relaxed) + n;
    PEAK.fetch_max(used, Relaxed);
    HIGH.fetch_max(used, Relaxed);
}

/// Rust ends the program after this. It must not allocate.
#[cold]
fn full(n: usize) { eprintln!("error: out of memory: {} of {} KB are in use, and {} more are needed", used_kb(), TOTAL.load(Relaxed) / KB, n.div_ceil(KB)) }

/// Without a limit, only what was allocated before `resize` is in the pool.
fn elsewhere(p: *mut u8) -> bool { UNLIMITED.load(Relaxed) && (p as usize).wrapping_sub(std::ptr::addr_of!(ARENA) as usize) >= SIZE }

// SAFETY: every call is forwarded unchanged to the allocator the memory came from, which upholds the contract.
unsafe impl GlobalAlloc for Pool {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 {
        let p = if UNLIMITED.load(Relaxed) { System.alloc(l) } else { self.0.alloc(l) };
        if p.is_null() { full(l.size()) } else { add(l.size()) }
        p
    }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) {
        if elsewhere(p) { System.dealloc(p, l) } else { self.0.dealloc(p, l) }
        USED.fetch_sub(l.size(), Relaxed);
    }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, new: usize) -> *mut u8 {
        if UNLIMITED.load(Relaxed) && !elsewhere(p) {
            // Moves out of the pool, which would be too small.
            let q = self.alloc(Layout::from_size_align_unchecked(new, l.align()));
            if !q.is_null() { std::ptr::copy_nonoverlapping(p, q, l.size().min(new)); self.dealloc(p, l) }
            return q;
        }
        let q = if elsewhere(p) { System.realloc(p, l, new) } else { self.0.realloc(p, l, new) };
        if q.is_null() { full(new) } else { USED.fetch_sub(l.size(), Relaxed); add(new) }
        q
    }
}

/// Gives the free parts of the pool back to Linux. They stay in the pool, and count again once something is in them.
///
/// SAFETY: the memory of `t` must be ordinary private memory.
#[cfg(target_os = "linux")]
unsafe fn release(t: &mut Talc<ClaimOnOom>, total: usize, page: usize) {
    // Takes all that is free in blocks, empties them, and frees them again. Nobody else can ask for memory meanwhile.
    let (mut taken, mut n, mut size) = ([(std::ptr::NonNull::<u8>::dangling(), 0); 128], 0, (total / 2 + 1).next_power_of_two());
    while size >= 2 * page && n < taken.len() {
        match t.malloc(Layout::from_size_align_unchecked(size, 16)) { Ok(p) => { taken[n] = (p, size); n += 1 } Err(()) => size /= 2 }
    }
    for &(p, size) in &taken[..n] {
        let (first, end) = ((p.as_ptr() as usize).next_multiple_of(page), (p.as_ptr() as usize + size) / page * page);
        if first < end { libc::madvise(first as *mut libc::c_void, end - first, libc::MADV_DONTNEED); }
        t.free(p, Layout::from_size_align_unchecked(size, 16));
    }
}

/// Lets go of free memory, and of the parts of the program file that nobody has used for a while: code for starting up, and the packed web
/// pages. Linux maps far more of the file than is needed, and never takes it back by itself while memory is free. What is
/// needed again comes from the file cache. Does something at most ten times a second.
pub fn trim() {
    WORKED.store(true, Relaxed);
    static LAST: AtomicU64 = AtomicU64::new(0);
    static START: OnceLock<Instant> = OnceLock::new();
    let now = START.get_or_init(Instant::now).elapsed().as_millis() as u64 / 100 + 1;
    if LAST.swap(now, Relaxed) != now { trim_now() }
}

/// Whether anything happened since the last `trim_idle`.
static WORKED: AtomicBool = AtomicBool::new(false);
/// What was needed for the last requests isn't kept while nothing happens.
pub fn trim_idle() { if WORKED.swap(false, Relaxed) { trim_now() } }

pub fn trim_now() {
    #[cfg(target_os = "linux")]
    { let used = USED.load(Relaxed);
    if !UNLIMITED.load(Relaxed) && HIGH.swap(used, Relaxed).saturating_sub(used) >= 64 * KB {
        // SAFETY: the pool is a part of this program that can be written, and what `resize` got for it.
        unsafe { release(&mut POOL.0.lock(), TOTAL.load(Relaxed), libc::sysconf(libc::_SC_PAGESIZE).max(4096) as usize) }
    } }

    // SAFETY: Linux gives every program the address of its own headers, which stay there and never change. Only whole pages
    // of parts that can't be written are dropped, so they are the same when they come back from the file.
    #[cfg(target_os = "linux")]
    unsafe {
        let (at, n, page) = (libc::getauxval(libc::AT_PHDR) as *const libc::Elf64_Phdr, libc::getauxval(libc::AT_PHNUM) as usize, libc::sysconf(libc::_SC_PAGESIZE) as usize);
        if at.is_null() || page == 0 || page > 1 << 20 { return }
        let parts = std::slice::from_raw_parts(at, n);
        let Some(head) = parts.iter().find(|p| p.p_type == libc::PT_PHDR) else { return };
        let base = (at as usize).wrapping_sub(head.p_vaddr as usize);
        for p in parts.iter().filter(|p| p.p_type == libc::PT_LOAD && p.p_flags & libc::PF_W == 0) {
            let from = base.wrapping_add(p.p_vaddr as usize);
            let (first, end) = (from.next_multiple_of(page), (from + p.p_filesz as usize) / page * page);
            if first < end { libc::madvise(first as *mut libc::c_void, end - first, libc::MADV_DONTNEED); }
        }
    }
}

// Tests run in many threads at once, so they use the normal allocator.
#[cfg_attr(not(test), global_allocator)]
#[cfg_attr(test, allow(dead_code))]
// SAFETY: ARENA is only ever touched through this allocator.
static POOL: Pool = Pool(Talc::new(unsafe { ClaimOnOom::new(Span::from_array(std::ptr::addr_of!(ARENA).cast_mut())) }).lock());

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(target_os = "linux")]
    fn free_memory_goes_back() {
        const N: usize = 1024 * KB;
        let page = 4096;
        // SAFETY: the block is only used here, through the allocator, and every block is freed with its own layout.
        unsafe {
            let whole = Layout::from_size_align(N, page).unwrap();
            let p = System.alloc(whole);
            let kept = || { let mut v = vec![0u8; N / page]; assert_eq!(libc::mincore(p.cast(), N, v.as_mut_ptr().cast()), 0); v.iter().filter(|b| **b & 1 == 1).count() * 4 };
            let mut t = Talc::new(ClaimOnOom::new(Span::from_base_size(p, N)));
            let l = |i: usize| Layout::from_size_align(500 + i * 37 % 9000, 8).unwrap();
            let mut all: Vec<_> = (0..180).map(|i| { let q = t.malloc(l(i)).unwrap(); q.as_ptr().write_bytes(i as u8, l(i).size()); (i, q) }).collect();
            let full = kept();
            // A few stay in use, all over the place.
            all.retain(|&(i, q)| { if i % 30 != 7 { t.free(q, l(i)) } i % 30 == 7 });
            assert_eq!(kept(), full);
            release(&mut t, N, page);
            assert!(full > 600 && kept() < 150, "{full} KB before, {} after", kept());
            for &(i, q) in &all { assert!(std::slice::from_raw_parts(q.as_ptr(), l(i).size()).iter().all(|b| *b == i as u8)) }
            // All of it can be used again.
            let big = Layout::from_size_align(N / 8, 8).unwrap();
            let q = t.malloc(big).unwrap(); q.as_ptr().write_bytes(1, big.size()); t.free(q, big);
            for (i, q) in all { t.free(q, l(i)) }
            let most = Layout::from_size_align(N - 8 * KB, 8).unwrap();
            let q = t.malloc(most).unwrap(); t.free(q, most);
            System.dealloc(p, whole);
        }
    }
    #[test]
    fn every_size_fits() {
        for mb in (8..700).chain([1024, 4096, 1 << 20]) {
            for files in [256, 1024, 1 << 20] {
                let l = Limits::new(Some(mb), files);
                assert!(needs(&l) <= scale(SIZE, mb) && l.line + 2 * l.chats < l.conns, "{mb} MB: {l:?}");
                assert!(l.conns <= BASE.conns || l.conns as u64 <= files / 2, "{mb} MB, {files} files: {l:?}");
            }
        }
        assert_eq!((Limits::new(Some(8), 1 << 20).chats, Limits::new(Some(32), 1 << 20).chats, Limits::new(None, 1 << 20).chats), (18, 72, 1440));
    }
}
