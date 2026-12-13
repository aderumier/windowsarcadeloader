//! Native Windows: Konami's AVS pings its router (the e-Amusement keepalive addresses, the
//! services' `keepalive?pa=..&ga=..` URL) through a raw ICMP socket. Windows makes raw sockets
//! only for administrators: the socket failed, the boot stopped on 5-2000-0001 "unable to
//! connect to the router" (Hello! Pop'n Music); Wine answers them itself.
//!
//! The raw ICMP socket is a UDP socket bound to the loopback address instead. An echo request
//! sent through it puts its echo reply (IPv4 header, ICMP echo reply: what a raw socket reads) in
//! every such socket (a raw socket reads every ICMP packet: AVS reads from another socket): right away for a loopback address, after a real `IcmpSendEcho` answer for
//! any other. The game's own reads (`recvfrom`, `WSARecvFrom`, `select`, overlapped) are left as
//! they are.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use crate::{iat, log};

type P = *mut c_void;
type Socket = usize;

const AF_INET: i32 = 2;
const SOCK_RAW: i32 = 3;
const SOCK_DGRAM: i32 = 2;
const IPPROTO_ICMP: i32 = 1;
const IPPROTO_UDP: i32 = 17;
const INVALID_SOCKET: Socket = !0;

static ORIG_SOCKET: AtomicUsize = AtomicUsize::new(0);
static ORIG_BIND: AtomicUsize = AtomicUsize::new(0);
static ORIG_SETSOCKOPT: AtomicUsize = AtomicUsize::new(0);
static ORIG_SENDTO: AtomicUsize = AtomicUsize::new(0);
static ORIG_WSASENDTO: AtomicUsize = AtomicUsize::new(0);
static ORIG_CLOSE: AtomicUsize = AtomicUsize::new(0);
static ORIG_CONNECT: AtomicUsize = AtomicUsize::new(0);

/// The address a fake socket was connected to (kept, not connected: a connected UDP socket reads
/// only its peer's datagrams, not the replies).
static PEERS: Mutex<Vec<(Socket, [u8; 16])>> = Mutex::new(Vec::new());

/// The UDP sockets standing for raw ICMP ones.
static FAKE: Mutex<Vec<Socket>> = Mutex::new(Vec::new());

fn is_fake(s: Socket) -> bool {
    FAKE.lock().unwrap_or_else(|e| e.into_inner()).contains(&s)
}

/// The modules whose ws2_32 imports are hooked: AVS's (`libavs-win32.dll`, its ea3 part, `avs2-core.dll`)
/// and the game's executable. Nothing under Wine.
pub fn install_avs() {
    if crate::registry::under_wine() {
        return;
    }
    let mut modules = vec![iat::game_module()];
    for name in ["libavs-win32.dll", "libavs-win32-ea3.dll", "avs2-core.dll", "avs2-ea3.dll", "libavs-win64.dll", "libavs-win64-ea3.dll"] {
        let wide: Vec<u16> = name.encode_utf16().chain([0]).collect();
        let m = unsafe { windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(wide.as_ptr()) } as usize;
        if m != 0 {
            modules.push(m);
        }
    }
    let mut hooked = 0;
    for m in modules {
        // by ordinal (AVS) and by name
        for (ordinal, name, f, orig) in [
            (23u16, "socket", socket as *const () as usize, &ORIG_SOCKET),
            (2, "bind", bind as *const () as usize, &ORIG_BIND),
            (21, "setsockopt", setsockopt as *const () as usize, &ORIG_SETSOCKOPT),
            (20, "sendto", sendto as *const () as usize, &ORIG_SENDTO),
            (3, "closesocket", closesocket as *const () as usize, &ORIG_CLOSE),
            (4, "connect", connect as *const () as usize, &ORIG_CONNECT),
        ] {
            for o in [unsafe { iat::hook_ordinal(m, "ws2_32.dll", ordinal, f) }, unsafe { iat::hook_module(m, "ws2_32.dll", name, f) }].into_iter().flatten() {
                if o != f {
                    orig.store(o, Ordering::Relaxed);
                    hooked += 1;
                }
            }
        }
        if let Some(o) = unsafe { iat::hook_module(m, "ws2_32.dll", "WSASendTo", wsa_send_to as *const () as usize) }.filter(|&o| o != wsa_send_to as *const () as usize) {
            ORIG_WSASENDTO.store(o, Ordering::Relaxed);
            hooked += 1;
        }
    }
    // originals not imported by the hooked modules: ws2_32's own
    let ws2: Vec<u16> = "ws2_32.dll".encode_utf16().chain([0]).collect();
    let module = unsafe { windows_sys::Win32::System::LibraryLoader::LoadLibraryW(ws2.as_ptr()) };
    for (name, orig) in [
        (c"socket", &ORIG_SOCKET),
        (c"bind", &ORIG_BIND),
        (c"setsockopt", &ORIG_SETSOCKOPT),
        (c"sendto", &ORIG_SENDTO),
        (c"WSASendTo", &ORIG_WSASENDTO),
        (c"closesocket", &ORIG_CLOSE),
        (c"connect", &ORIG_CONNECT),
    ] {
        if orig.load(Ordering::Relaxed) == 0
            && let Some(f) = unsafe { windows_sys::Win32::System::LibraryLoader::GetProcAddress(module, name.as_ptr().cast()) }
        {
            orig.store(f as usize, Ordering::Relaxed);
        }
    }
    if hooked > 0 {
        log!("icmp: raw ICMP sockets answered without administrator rights ({hooked} imports)");
    }
}

unsafe extern "system" fn socket(af: i32, kind: i32, protocol: i32) -> Socket {
    let orig: unsafe extern "system" fn(i32, i32, i32) -> Socket = unsafe { std::mem::transmute(ORIG_SOCKET.load(Ordering::Relaxed)) };
    if !(af == AF_INET && kind == SOCK_RAW && protocol == IPPROTO_ICMP) {
        return unsafe { orig(af, kind, protocol) };
    }
    let s = unsafe { orig(AF_INET, SOCK_DGRAM, IPPROTO_UDP) };
    if s == INVALID_SOCKET {
        return s;
    }
    // bound now to the loopback address: the replies' destination
    let bind: unsafe extern "system" fn(Socket, *const u8, i32) -> i32 = unsafe { std::mem::transmute(ORIG_BIND.load(Ordering::Relaxed)) };
    let address = sockaddr_in([127, 0, 0, 1], 0);
    if unsafe { bind(s, address.as_ptr(), 16) } != 0 {
        log!("icmp: loopback bind failed");
    }
    FAKE.lock().unwrap_or_else(|e| e.into_inner()).push(s);
    log!("icmp: raw ICMP socket made a loopback UDP socket");
    s
}

unsafe extern "system" fn bind(s: Socket, name: *const u8, len: i32) -> i32 {
    // already bound (to the loopback address)
    if is_fake(s) {
        return 0;
    }
    let orig: unsafe extern "system" fn(Socket, *const u8, i32) -> i32 = unsafe { std::mem::transmute(ORIG_BIND.load(Ordering::Relaxed)) };
    unsafe { orig(s, name, len) }
}

unsafe extern "system" fn setsockopt(s: Socket, level: i32, name: i32, value: *const u8, len: i32) -> i32 {
    let orig: unsafe extern "system" fn(Socket, i32, i32, *const u8, i32) -> i32 = unsafe { std::mem::transmute(ORIG_SETSOCKOPT.load(Ordering::Relaxed)) };
    let r = unsafe { orig(s, level, name, value, len) };
    // raw socket options (IP_HDRINCL, ICMP's TTL...) a UDP socket may refuse: taken as set
    if r != 0 && is_fake(s) { 0 } else { r }
}

unsafe extern "system" fn connect(s: Socket, name: *const u8, len: i32) -> i32 {
    if is_fake(s) && !name.is_null() && len >= 16 {
        let mut a = [0u8; 16];
        unsafe { std::ptr::copy_nonoverlapping(name, a.as_mut_ptr(), 16) };
        let mut peers = PEERS.lock().unwrap_or_else(|e| e.into_inner());
        peers.retain(|(p, _)| *p != s);
        peers.push((s, a));
        return 0;
    }
    let orig: unsafe extern "system" fn(Socket, *const u8, i32) -> i32 = unsafe { std::mem::transmute(ORIG_CONNECT.load(Ordering::Relaxed)) };
    unsafe { orig(s, name, len) }
}

/// The destination of a send: its own, else the fake socket's recorded peer.
fn destination(s: Socket, to: *const u8, len: i32) -> Option<[u8; 16]> {
    if !to.is_null() && len >= 16 {
        let mut a = [0u8; 16];
        unsafe { std::ptr::copy_nonoverlapping(to, a.as_mut_ptr(), 16) };
        return Some(a);
    }
    PEERS.lock().unwrap_or_else(|e| e.into_inner()).iter().find(|(p, _)| *p == s).map(|(_, a)| *a)
}

unsafe extern "system" fn closesocket(s: Socket) -> i32 {
    FAKE.lock().unwrap_or_else(|e| e.into_inner()).retain(|&f| f != s);
    PEERS.lock().unwrap_or_else(|e| e.into_inner()).retain(|(p, _)| *p != s);
    let orig: unsafe extern "system" fn(Socket) -> i32 = unsafe { std::mem::transmute(ORIG_CLOSE.load(Ordering::Relaxed)) };
    unsafe { orig(s) }
}

fn sockaddr_in(ip: [u8; 4], port: u16) -> [u8; 16] {
    let mut a = [0u8; 16];
    a[0..2].copy_from_slice(&(AF_INET as u16).to_le_bytes());
    a[2..4].copy_from_slice(&port.to_be_bytes());
    a[4..8].copy_from_slice(&ip);
    a
}

fn checksum(data: &[u8]) -> u16 {
    let mut sum: u32 = data.chunks(2).map(|c| u16::from_be_bytes([c[0], *c.get(1).unwrap_or(&0)]) as u32).sum();
    while sum >> 16 != 0 {
        sum = (sum & 0xffff) + (sum >> 16);
    }
    !(sum as u16)
}

/// The packet a raw socket reads for the echo `request` (ICMP header and data) answered by
/// `from`: an IPv4 header, the echo reply (same identifier, sequence and data). None for
/// anything but an echo request.
fn echo_reply(request: &[u8], from: [u8; 4]) -> Option<Vec<u8>> {
    // an IP header included (IP_HDRINCL): skipped
    let icmp = if request.first().is_some_and(|b| b >> 4 == 4) { request.get(((request[0] & 0xf) as usize) * 4..)? } else { request };
    if icmp.len() < 8 || icmp[0] != 8 {
        return None;
    }
    let mut reply = icmp.to_vec();
    reply[0] = 0;
    reply[2..4].copy_from_slice(&[0, 0]);
    let sum = checksum(&reply);
    reply[2..4].copy_from_slice(&sum.to_be_bytes());
    let total = (20 + reply.len()) as u16;
    let mut ip = vec![0x45, 0, 0, 0, 0, 0, 0, 0, 64, IPPROTO_ICMP as u8, 0, 0];
    ip[2..4].copy_from_slice(&total.to_be_bytes());
    ip.extend_from_slice(&from);
    ip.extend_from_slice(&[127, 0, 0, 1]);
    let sum = checksum(&ip);
    ip[10..12].copy_from_slice(&sum.to_be_bytes());
    ip.extend_from_slice(&reply);
    Some(ip)
}

/// The echo request's reply written to the fake socket `s` when `to` answers.
unsafe fn answer(s: Socket, data: &[u8], to: *const u8, len: i32) {
    let Some(to) = destination(s, to, len).filter(|a| u16::from_le_bytes([a[0], a[1]]) == AF_INET as u16) else {
        log!("icmp: {} bytes sent without an IPv4 destination", data.len());
        return;
    };
    let ip = [to[4], to[5], to[6], to[7]];
    static LOGGED: AtomicUsize = AtomicUsize::new(0);
    let first = LOGGED.fetch_add(1, Ordering::Relaxed) < 8;
    let Some(reply) = echo_reply(data, ip) else {
        if first {
            log!("icmp: {} bytes to {}.{}.{}.{} not an echo request ({:02x?})", data.len(), ip[0], ip[1], ip[2], ip[3], &data[..data.len().min(8)]);
        }
        return;
    };
    let answered = ip[0] == 127 || unsafe { pings(ip) };
    if first {
        log!("icmp: echo request to {}.{}.{}.{}: {}", ip[0], ip[1], ip[2], ip[3], if answered { "answered" } else { "no answer" });
    }
    if !answered {
        return;
    }
    // to every fake socket's own address: each raw ICMP socket reads every ICMP packet received
    // (AVS sends on one socket, its receiving thread reads another)
    let sendto: unsafe extern "system" fn(Socket, *const u8, i32, i32, *const u8, i32) -> i32 = unsafe { std::mem::transmute(ORIG_SENDTO.load(Ordering::Relaxed)) };
    let sockets = FAKE.lock().unwrap_or_else(|e| e.into_inner()).clone();
    for target in sockets {
        let mut own = [0u8; 16];
        let mut own_len = 16i32;
        if unsafe { windows_sys::Win32::Networking::WinSock::getsockname(target, own.as_mut_ptr().cast(), &mut own_len) } != 0 {
            continue;
        }
        unsafe { sendto(s, reply.as_ptr(), reply.len() as i32, 0, own.as_ptr(), 16) };
    }
}

/// A real echo (no rights needed) to `ip`.
unsafe fn pings(ip: [u8; 4]) -> bool {
    use windows_sys::Win32::NetworkManagement::IpHelper::{IcmpCloseHandle, IcmpCreateFile, IcmpSendEcho};
    unsafe {
        let h = IcmpCreateFile();
        if h.is_null() || h as isize == -1 {
            return false;
        }
        let data = *b"wal";
        let mut out = [0u8; 64];
        let n = IcmpSendEcho(h, u32::from_le_bytes(ip), data.as_ptr().cast(), 3, std::ptr::null(), out.as_mut_ptr().cast(), out.len() as u32, 1000);
        IcmpCloseHandle(h);
        n > 0
    }
}

unsafe extern "system" fn sendto(s: Socket, buf: *const u8, len: i32, flags: i32, to: *const u8, tolen: i32) -> i32 {
    if is_fake(s) && !buf.is_null() && len > 0 {
        unsafe { answer(s, std::slice::from_raw_parts(buf, len as usize), to, tolen) };
        return len;
    }
    let orig: unsafe extern "system" fn(Socket, *const u8, i32, i32, *const u8, i32) -> i32 = unsafe { std::mem::transmute(ORIG_SENDTO.load(Ordering::Relaxed)) };
    unsafe { orig(s, buf, len, flags, to, tolen) }
}

#[repr(C)]
struct WsaBuf {
    len: u32,
    buf: *const u8,
}

unsafe extern "system" fn wsa_send_to(s: Socket, bufs: *const WsaBuf, count: u32, sent: *mut u32, flags: u32, to: *const u8, tolen: i32, overlapped: *mut usize, completion: P) -> i32 {
    if is_fake(s) && !bufs.is_null() {
        let mut data = Vec::new();
        for i in 0..count as usize {
            let b = unsafe { &*bufs.add(i) };
            if !b.buf.is_null() {
                data.extend_from_slice(unsafe { std::slice::from_raw_parts(b.buf, b.len as usize) });
            }
        }
        unsafe { answer(s, &data, to, tolen) };
        if !sent.is_null() {
            unsafe { *sent = data.len() as u32 };
        }
        // done at once: an overlapped send's result (Internal, InternalHigh) and event
        if !overlapped.is_null() {
            unsafe {
                *overlapped = 0;
                *overlapped.add(1) = data.len();
                // hEvent after Offset / OffsetHigh (two u32)
                let event = *overlapped.add(if cfg!(target_pointer_width = "64") { 3 } else { 4 }) as P;
                if !event.is_null() {
                    windows_sys::Win32::System::Threading::SetEvent(event as _);
                }
            }
        }
        return 0;
    }
    let orig: unsafe extern "system" fn(Socket, *const WsaBuf, u32, *mut u32, u32, *const u8, i32, *mut usize, P) -> i32 = unsafe { std::mem::transmute(ORIG_WSASENDTO.load(Ordering::Relaxed)) };
    unsafe { orig(s, bufs, count, sent, flags, to, tolen, overlapped, completion) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn echo_reply_of_a_request() {
        // type 8, code 0, checksum, identifier 0x1234, sequence 7, data "abcd"
        let mut request = vec![8, 0, 0, 0, 0x12, 0x34, 0, 7, b'a', b'b', b'c', b'd'];
        let sum = super::checksum(&request);
        request[2..4].copy_from_slice(&sum.to_be_bytes());
        let reply = super::echo_reply(&request, [127, 0, 0, 1]).unwrap();
        assert_eq!(reply.len(), 20 + 12);
        assert_eq!(reply[0], 0x45);
        assert_eq!(u16::from_be_bytes([reply[2], reply[3]]), 32);
        assert_eq!(reply[9], 1);
        assert_eq!(&reply[12..16], &[127, 0, 0, 1]);
        // both checksums valid
        assert_eq!(super::checksum(&reply[..20]), 0);
        assert_eq!(super::checksum(&reply[20..]), 0);
        // the echo reply: type 0, same identifier, sequence and data
        assert_eq!(reply[20], 0);
        assert_eq!(&reply[24..], &request[4..]);
        // with an IP header included, the same reply
        let mut with_header = vec![0x45; 1];
        with_header.extend_from_slice(&[0; 19]);
        with_header.extend_from_slice(&request);
        assert_eq!(super::echo_reply(&with_header, [127, 0, 0, 1]).unwrap(), reply);
        // not an echo request
        assert!(super::echo_reply(&[0, 0, 0, 0, 0, 0, 0, 0], [127, 0, 0, 1]).is_none());
    }
}
