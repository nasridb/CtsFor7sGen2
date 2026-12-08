//! Pembungkus tipis syscall Linux untuk event loop: inotify, timerfd, signalfd, poll, flock.
//! Semua `unsafe` terkumpul di sini.

use std::ffi::CString;
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::time::Duration;

fn cvt(ret: i32) -> io::Result<i32> {
    if ret < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(ret)
    }
}

fn owned(fd: i32) -> io::Result<OwnedFd> {
    let fd = cvt(fd)?;
    // SAFETY: fd baru dari syscall yang sukses, belum dimiliki pihak lain.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

/// Baca nonblocking. `Ok(None)` bila belum ada data (EAGAIN).
fn read_nb(fd: RawFd, buf: &mut [u8]) -> io::Result<Option<usize>> {
    loop {
        // SAFETY: buf valid untuk buf.len() byte.
        let n = unsafe { libc::read(fd, buf.as_mut_ptr().cast(), buf.len()) };
        if n >= 0 {
            return Ok(Some(n as usize));
        }
        let err = io::Error::last_os_error();
        match err.raw_os_error() {
            Some(libc::EAGAIN) => return Ok(None),
            Some(libc::EINTR) => continue,
            _ => return Err(err),
        }
    }
}

// ---------------------------------------------------------------- inotify

pub use libc::{IN_CLOSE_WRITE, IN_MODIFY, IN_MOVED_TO};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Event {
    pub wd: i32,
    pub mask: u32,
    /// Nama entri (kosong bila event untuk direktori itu sendiri).
    pub name: String,
}

/// Urai buffer hasil `read` inotify.
pub fn parse_events(buf: &[u8]) -> Vec<Event> {
    const HDR: usize = std::mem::size_of::<libc::inotify_event>();
    let mut out = Vec::new();
    let mut off = 0;
    while off + HDR <= buf.len() {
        let wd = i32::from_ne_bytes(buf[off..off + 4].try_into().unwrap());
        let mask = u32::from_ne_bytes(buf[off + 4..off + 8].try_into().unwrap());
        let len = u32::from_ne_bytes(buf[off + 12..off + 16].try_into().unwrap()) as usize;
        let end = (off + HDR + len).min(buf.len());
        let raw = &buf[off + HDR..end];
        let raw = raw.split(|&b| b == 0).next().unwrap_or(&[]);
        out.push(Event { wd, mask, name: String::from_utf8_lossy(raw).into_owned() });
        off += HDR + len;
    }
    out
}

pub struct Inotify(OwnedFd);

impl Inotify {
    pub fn new() -> io::Result<Self> {
        // SAFETY: syscall tanpa pointer.
        owned(unsafe { libc::inotify_init1(libc::IN_CLOEXEC | libc::IN_NONBLOCK) }).map(Self)
    }

    pub fn add(&self, path: &Path, mask: u32) -> io::Result<i32> {
        let c = CString::new(path.as_os_str().as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
        // SAFETY: c valid NUL-terminated.
        cvt(unsafe { libc::inotify_add_watch(self.0.as_raw_fd(), c.as_ptr(), mask) })
    }

    pub fn remove(&self, wd: i32) {
        // SAFETY: syscall tanpa pointer; kegagalan (watch sudah hilang) tidak penting.
        unsafe { libc::inotify_rm_watch(self.0.as_raw_fd(), wd) };
    }

    /// Kosongkan antrean event. Kosong bila tidak ada.
    pub fn read(&self) -> io::Result<Vec<Event>> {
        let mut buf = [0u8; 8192];
        let mut all = Vec::new();
        while let Some(n) = read_nb(self.0.as_raw_fd(), &mut buf)? {
            if n == 0 {
                break;
            }
            all.extend(parse_events(&buf[..n]));
        }
        Ok(all)
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

// ---------------------------------------------------------------- timerfd

pub struct Timer(OwnedFd);

fn timespec(d: Duration) -> libc::timespec {
    libc::timespec { tv_sec: d.as_secs() as libc::time_t, tv_nsec: d.subsec_nanos() as _ }
}

impl Timer {
    /// `CLOCK_MONOTONIC`: berhenti saat perangkat suspend, jadi tidak membangunkan CPU.
    pub fn new() -> io::Result<Self> {
        // SAFETY: syscall tanpa pointer.
        owned(unsafe { libc::timerfd_create(libc::CLOCK_MONOTONIC, libc::TFD_CLOEXEC | libc::TFD_NONBLOCK) }).map(Self)
    }

    fn set(&self, first: Duration, interval: Duration) -> io::Result<()> {
        let spec = libc::itimerspec { it_interval: timespec(interval), it_value: timespec(first) };
        // SAFETY: spec valid; old value tidak diminta.
        cvt(unsafe { libc::timerfd_settime(self.0.as_raw_fd(), 0, &spec, std::ptr::null_mut()) }).map(|_| ())
    }

    /// Sekali jalan. Durasi nol akan mematikan timer, jadi dipaksa minimal 1 ms.
    pub fn arm_once(&self, d: Duration) -> io::Result<()> {
        self.set(d.max(Duration::from_millis(1)), Duration::ZERO)
    }

    pub fn arm_interval(&self, d: Duration) -> io::Result<()> {
        let d = d.max(Duration::from_millis(1));
        self.set(d, d)
    }

    pub fn disarm(&self) {
        let _ = self.set(Duration::ZERO, Duration::ZERO);
    }

    /// Baca (dan habiskan) hitungan kedaluwarsa. `true` bila memang sempat berbunyi.
    pub fn drain(&self) -> bool {
        let mut buf = [0u8; 8];
        matches!(read_nb(self.0.as_raw_fd(), &mut buf), Ok(Some(8)))
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

// ---------------------------------------------------------------- signalfd

pub struct SignalFd(OwnedFd);

impl SignalFd {
    /// Blokir `signals` untuk thread ini lalu terima lewat fd. Panggil sebelum membuat thread lain.
    pub fn new(signals: &[i32]) -> io::Result<Self> {
        // SAFETY: set diinisialisasi sigemptyset sebelum dipakai; semua pointer valid.
        unsafe {
            let mut set: libc::sigset_t = std::mem::zeroed();
            libc::sigemptyset(&mut set);
            for &s in signals {
                libc::sigaddset(&mut set, s);
            }
            let rc = libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
            if rc != 0 {
                return Err(io::Error::from_raw_os_error(rc));
            }
            owned(libc::signalfd(-1, &set, libc::SFD_CLOEXEC | libc::SFD_NONBLOCK)).map(Self)
        }
    }

    /// Semua sinyal yang menunggu (nomor sinyal).
    pub fn read_all(&self) -> io::Result<Vec<i32>> {
        let size = std::mem::size_of::<libc::signalfd_siginfo>();
        let mut buf = vec![0u8; size];
        let mut out = Vec::new();
        while let Some(n) = read_nb(self.0.as_raw_fd(), &mut buf)? {
            if n < 4 {
                break;
            }
            out.push(u32::from_ne_bytes(buf[0..4].try_into().unwrap()) as i32);
        }
        Ok(out)
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }
}

// ---------------------------------------------------------------- uevent (netlink)

/// Apakah satu pesan uevent kernel berasal dari subsistem `power_supply`.
pub fn is_power_supply_uevent(msg: &[u8]) -> bool {
    msg.split(|&b| b == 0).any(|tok| tok == b"SUBSYSTEM=power_supply")
}

/// Socket netlink `NETLINK_KOBJECT_UEVENT` (grup 1 = pesan kernel). Butuh root.
pub struct UeventSocket(OwnedFd);

impl UeventSocket {
    pub fn open() -> io::Result<Self> {
        // SAFETY: syscall tanpa pointer.
        let fd = owned(unsafe {
            libc::socket(libc::AF_NETLINK, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC | libc::SOCK_NONBLOCK, 15)
        })?;
        // SAFETY: addr diinisialisasi nol lalu diisi; pointer dan panjang valid.
        unsafe {
            let mut addr: libc::sockaddr_nl = std::mem::zeroed();
            addr.nl_family = libc::AF_NETLINK as libc::sa_family_t;
            addr.nl_groups = 1;
            cvt(libc::bind(
                fd.as_raw_fd(),
                (&addr as *const libc::sockaddr_nl).cast(),
                std::mem::size_of::<libc::sockaddr_nl>() as libc::socklen_t,
            ))?;
        }
        Ok(Self(fd))
    }

    pub fn fd(&self) -> RawFd {
        self.0.as_raw_fd()
    }

    /// Kosongkan antrean; `true` bila ada pesan `power_supply`.
    pub fn drain_power_supply(&self) -> io::Result<bool> {
        let mut buf = [0u8; 8192];
        let mut seen = false;
        while let Some(n) = read_nb(self.0.as_raw_fd(), &mut buf)? {
            if n == 0 {
                break;
            }
            seen |= is_power_supply_uevent(&buf[..n]);
        }
        Ok(seen)
    }
}

// ---------------------------------------------------------------- sysfs notify

/// Node sysfs yang memberi tahu perubahan lewat `poll(POLLPRI|POLLERR)` (mis. `bl_power`).
/// Node dibaca sekali saat dibuka dan setiap selesai ditangani (`rearm`); tanpa itu `poll`
/// akan langsung kembali terus.
pub struct SysfsNotify {
    file: File,
}

impl SysfsNotify {
    pub fn open(path: &Path) -> io::Result<Self> {
        let mut n = Self { file: File::open(path)? };
        n.rearm()?;
        Ok(n)
    }

    pub fn rearm(&mut self) -> io::Result<()> {
        use std::io::{Read, Seek, SeekFrom};
        self.file.seek(SeekFrom::Start(0))?;
        let mut buf = [0u8; 64];
        let _ = self.file.read(&mut buf)?;
        Ok(())
    }

    pub fn fd(&self) -> RawFd {
        self.file.as_raw_fd()
    }
}

// ---------------------------------------------------------------- poll

/// Jenis kesiapan yang ditunggu untuk satu fd.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Want {
    /// Data siap dibaca (inotify, timerfd, signalfd, socket).
    Read,
    /// Perubahan node sysfs (`POLLPRI|POLLERR`). Tidak boleh `POLLIN`: node sysfs selalu "siap baca".
    SysfsChange,
}

/// Tunggu salah satu fd siap. Return daftar boolean per fd.
pub fn poll_wait(fds: &[(RawFd, Want)]) -> io::Result<Vec<bool>> {
    let mut pfds: Vec<libc::pollfd> = fds
        .iter()
        .map(|&(fd, want)| libc::pollfd {
            fd,
            events: match want {
                Want::Read => libc::POLLIN,
                Want::SysfsChange => libc::POLLPRI | libc::POLLERR,
            },
            revents: 0,
        })
        .collect();
    loop {
        // SAFETY: pfds valid untuk pfds.len() elemen.
        let rc = unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, -1) };
        if rc >= 0 {
            break;
        }
        let err = io::Error::last_os_error();
        if err.raw_os_error() != Some(libc::EINTR) {
            return Err(err);
        }
    }
    Ok(pfds
        .iter()
        .zip(fds)
        .map(|(p, &(_, want))| match want {
            Want::Read => p.revents & (libc::POLLIN | libc::POLLERR | libc::POLLHUP) != 0,
            Want::SysfsChange => p.revents & (libc::POLLPRI | libc::POLLERR) != 0,
        })
        .collect())
}

/// Tunggu salah satu fd siap baca. Return daftar boolean per fd.
pub fn poll_readable(fds: &[RawFd]) -> io::Result<Vec<bool>> {
    let v: Vec<(RawFd, Want)> = fds.iter().map(|&fd| (fd, Want::Read)).collect();
    poll_wait(&v)
}

// ---------------------------------------------------------------- flock

#[derive(Debug)]
pub enum LockError {
    /// Proses lain memegang kunci (berisi pid dari berkas, bila terbaca).
    Held(Option<u32>),
    Io(io::Error),
}

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LockError::Held(Some(pid)) => write!(f, "ctsd sudah berjalan (pid {pid})"),
            LockError::Held(None) => write!(f, "ctsd sudah berjalan"),
            LockError::Io(e) => write!(f, "gagal membuat lock: {e}"),
        }
    }
}

/// Kunci instance tunggal. Dilepas otomatis saat proses mati (kernel), jadi tidak ada lock basi.
#[derive(Debug)]
pub struct InstanceLock {
    _file: File,
}

impl InstanceLock {
    /// Apakah kunci sedang dipegang? `Some(pid)` bila ya (pid dari berkas, 0 bila tak terbaca).
    /// Tidak menulis apa pun dan tidak menahan kunci.
    pub fn probe(path: &Path) -> Option<u32> {
        let file = OpenOptions::new().read(true).open(path).ok()?;
        // SAFETY: fd milik file yang hidup selama pemanggilan.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_SH | libc::LOCK_NB) } == 0 {
            return None;
        }
        Some(std::fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok()).unwrap_or(0))
    }

    pub fn acquire(path: &Path) -> Result<Self, LockError> {
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir).map_err(LockError::Io)?;
            }
        }
        let mut file = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(path)
            .map_err(LockError::Io)?;
        // SAFETY: fd milik file yang hidup selama pemanggilan.
        if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } < 0 {
            let err = io::Error::last_os_error();
            if err.raw_os_error() == Some(libc::EWOULDBLOCK) {
                let pid = std::fs::read_to_string(path).ok().and_then(|s| s.trim().parse().ok());
                return Err(LockError::Held(pid));
            }
            return Err(LockError::Io(err));
        }
        let _ = file.set_len(0);
        let _ = write!(file, "{}", std::process::id());
        Ok(Self { _file: file })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmpdir(tag: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("ctsd-os-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    #[test]
    fn parses_inotify_buffer() {
        let mut buf = Vec::new();
        for (wd, mask, name) in [(1i32, 8u32, "config.json"), (2, 2, "")] {
            let mut n = name.as_bytes().to_vec();
            if !n.is_empty() {
                n.resize(16, 0); // kernel mem-pad nama ke kelipatan
            }
            buf.extend(wd.to_ne_bytes());
            buf.extend(mask.to_ne_bytes());
            buf.extend(0u32.to_ne_bytes());
            buf.extend((n.len() as u32).to_ne_bytes());
            buf.extend(n);
        }
        let ev = parse_events(&buf);
        assert_eq!(ev.len(), 2);
        assert_eq!((ev[0].wd, ev[0].mask, ev[0].name.as_str()), (1, 8, "config.json"));
        assert_eq!((ev[1].wd, ev[1].name.as_str()), (2, ""));
        assert!(parse_events(&buf[..10]).is_empty());
    }

    #[test]
    fn inotify_sees_close_write_in_directory() {
        let dir = tmpdir("ino");
        let ino = Inotify::new().unwrap();
        let wd = ino.add(&dir, IN_CLOSE_WRITE | IN_MOVED_TO).unwrap();
        assert!(ino.read().unwrap().is_empty());
        std::fs::write(dir.join("mode.txt"), "fast").unwrap();
        let ev = ino.read().unwrap();
        assert!(ev.iter().any(|e| e.wd == wd && e.name == "mode.txt" && e.mask & IN_CLOSE_WRITE != 0), "{ev:?}");
    }

    #[test]
    fn timer_fires_once_and_can_be_disarmed() {
        let t = Timer::new().unwrap();
        assert!(!t.drain());
        t.arm_once(Duration::from_millis(10)).unwrap();
        assert!(poll_readable(&[t.fd()]).unwrap()[0]);
        assert!(t.drain());
        assert!(!t.drain());
        t.arm_once(Duration::from_millis(30)).unwrap();
        t.disarm();
        std::thread::sleep(Duration::from_millis(60));
        assert!(!t.drain());
    }

    #[test]
    fn detects_power_supply_uevents() {
        let msg = b"change@/devices/platform/battery\0ACTION=change\0SUBSYSTEM=power_supply\0POWER_SUPPLY_CAPACITY=57\0";
        assert!(is_power_supply_uevent(msg));
        assert!(!is_power_supply_uevent(b"add@/devices/x\0ACTION=add\0SUBSYSTEM=usb\0"));
        assert!(!is_power_supply_uevent(b"SUBSYSTEM=power_supply_extra\0"));
    }

    #[test]
    fn uevent_socket_opens_or_is_denied_cleanly() {
        // Di sandbox tanpa izin netlink, kegagalan harus berupa error biasa, bukan panic.
        if let Ok(sock) = UeventSocket::open() {
            assert!(!sock.drain_power_supply().unwrap_or(false));
        }
    }

    #[test]
    fn probe_reports_holder_without_taking_lock() {
        let file = tmpdir("probe").join("ctsd.lock");
        assert_eq!(InstanceLock::probe(&file), None, "berkas belum ada");
        let held = InstanceLock::acquire(&file).unwrap();
        assert_eq!(InstanceLock::probe(&file), Some(std::process::id()));
        drop(held);
        assert_eq!(InstanceLock::probe(&file), None);
        // probe tidak boleh mengunci: acquire tetap berhasil setelahnya.
        InstanceLock::acquire(&file).unwrap();
    }

    #[test]
    fn lock_is_exclusive_and_released_on_drop() {
        let file = tmpdir("lock").join("sub/ctsd.lock");
        let first = InstanceLock::acquire(&file).unwrap();
        match InstanceLock::acquire(&file) {
            Err(LockError::Held(pid)) => assert_eq!(pid, Some(std::process::id())),
            other => panic!("harus Held, dapat {other:?}"),
        }
        drop(first);
        InstanceLock::acquire(&file).unwrap();
    }
}
