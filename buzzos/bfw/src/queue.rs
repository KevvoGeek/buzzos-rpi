//! Cola de paquetes del kernel (nfnetlink_queue), hablando netlink a mano
use std::io::{Error, Result};

const SUBSYS: u16 = 3 << 8; // NFNL_SUBSYS_QUEUE
const ACCEPT: u32 = 1; const DROP: u32 = 0;

pub struct Packet { pub queue: u16, pub id: u32, pub data: Vec<u8> }
#[derive(Clone, Copy)]
pub struct Queue { fd: i32 }

fn attr(b: &mut Vec<u8>, t: u16, v: &[u8]) { b.extend((v.len() as u16 + 4).to_ne_bytes()); b.extend(t.to_ne_bytes()); b.extend(v); while b.len() % 4 != 0 { b.push(0); } }

impl Queue {
    /// `queues`: (número, si se llena o no da tiempo, dejar pasar)
    pub fn open(queues: &[(u16, bool)]) -> Result<Queue> {
        let fd = unsafe { libc::socket(libc::AF_NETLINK, libc::SOCK_RAW | libc::SOCK_CLOEXEC, libc::NETLINK_NETFILTER) };
        if fd < 0 { return Err(Error::last_os_error()); }
        let q = Queue { fd };
        unsafe {
            let mut a: libc::sockaddr_nl = std::mem::zeroed(); a.nl_family = libc::AF_NETLINK as u16;
            if libc::bind(fd, &a as *const _ as _, std::mem::size_of_val(&a) as _) < 0 { let e = Error::last_os_error(); libc::close(fd); return Err(e); }
            let (big, one, tv) = (4i32 << 20, 1i32, libc::timeval { tv_sec: 0, tv_usec: 250_000 });
            libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_RCVBUFFORCE, &big as *const _ as _, 4);
            libc::setsockopt(fd, 270, 5, &one as *const _ as _, 4); // SOL_NETLINK, NETLINK_NO_ENOBUFS
            libc::setsockopt(fd, libc::SOL_SOCKET, libc::SO_RCVTIMEO, &tv as *const _ as _, std::mem::size_of_val(&tv) as _);
        }
        for (n, open) in queues {
            let mut b = vec![]; attr(&mut b, 1, &[1, 0, 0, 0]); // NFQA_CFG_CMD: BIND
            attr(&mut b, 2, &[0, 0, 0xff, 0xff, 2]); // PARAMS: copiar el paquete entero
            attr(&mut b, 3, &4096u32.to_be_bytes()); // QUEUE_MAXLEN
            if *open { attr(&mut b, 4, &1u32.to_be_bytes()); attr(&mut b, 5, &1u32.to_be_bytes()); } // MASK y FLAGS: FAIL_OPEN
            if let Err(e) = q.send(2, *n, &b, true).and_then(|_| q.ack()) { unsafe { libc::close(fd); } return Err(e); }
        }
        Ok(q)
    }
    fn send(&self, kind: u16, queue: u16, body: &[u8], ack: bool) -> Result<()> {
        let mut m = Vec::with_capacity(20 + body.len());
        m.extend((20 + body.len() as u32).to_ne_bytes()); m.extend((SUBSYS | kind).to_ne_bytes()); m.extend((if ack { 5u16 } else { 1 }).to_ne_bytes()); m.extend([0; 8]);
        m.extend([0, 0]); m.extend(queue.to_be_bytes()); m.extend(body);
        let n = unsafe { libc::send(self.fd, m.as_ptr() as _, m.len(), 0) };
        if n < 0 { Err(Error::last_os_error()) } else { Ok(()) }
    }
    fn ack(&self) -> Result<()> {
        let mut b = [0u8; 8192];
        for _ in 0..64 {
            let n = unsafe { libc::recv(self.fd, b.as_mut_ptr() as _, b.len(), 0) };
            if n < 0 { return Err(Error::last_os_error()); }
            if n >= 20 && u16::from_ne_bytes([b[4], b[5]]) == 2 { let e = i32::from_ne_bytes(b[16..20].try_into().unwrap()); return if e == 0 { Ok(()) } else { Err(Error::from_raw_os_error(-e)) }; }
        }
        Err(Error::other("el kernel no contesta"))
    }
    fn verdict(&self, queue: u16, id: u32, v: u32, mark: Option<u32>, data: Option<&[u8]>) {
        let mut b = vec![]; let mut h = v.to_be_bytes().to_vec(); h.extend(id.to_be_bytes()); attr(&mut b, 2, &h);
        if let Some(m) = mark { attr(&mut b, 3, &m.to_be_bytes()); }
        if let Some(d) = data { attr(&mut b, 10, d); }
        let _ = self.send(1, queue, &b, false);
    }
    pub fn accept(&self, p: &Packet) { self.verdict(p.queue, p.id, ACCEPT, None, None) }
    pub fn drop(&self, p: &Packet) { self.verdict(p.queue, p.id, DROP, None, None) }
    /// Pasa con una marca: una regla posterior la rechaza y el programa se entera al momento, sin esperas
    pub fn reject(&self, p: &Packet) { self.verdict(p.queue, p.id, ACCEPT, Some(super::MARK), None) }
    pub fn replace(&self, p: &Packet, d: &[u8]) { self.verdict(p.queue, p.id, ACCEPT, None, Some(d)) }

    /// Los paquetes que haya; vuelve vacío si en un cuarto de segundo no llega ninguno
    pub fn recv(&self, buf: &mut [u8]) -> Result<Vec<Packet>> {
        let n = unsafe { libc::recv(self.fd, buf.as_mut_ptr() as _, buf.len(), 0) };
        if n < 0 { let e = Error::last_os_error(); return match e.raw_os_error() { Some(libc::EAGAIN | libc::EINTR | libc::ENOBUFS) => Ok(vec![]), _ => Err(e) }; }
        Ok(parse(&buf[..n as usize]))
    }
}

fn parse(mut b: &[u8]) -> Vec<Packet> {
    let mut v = vec![];
    while b.len() >= 20 {
        let len = u32::from_ne_bytes(b[..4].try_into().unwrap()) as usize; if len < 20 || len > b.len() { break; }
        let (m, kind) = (&b[..len], u16::from_ne_bytes([b[4], b[5]]));
        if kind == SUBSYS {
            let (mut id, mut data, mut at) = (None, vec![], 20);
            while at + 4 <= len {
                let (l, t) = (u16::from_ne_bytes([m[at], m[at + 1]]) as usize, u16::from_ne_bytes([m[at + 2], m[at + 3]]) & 0x3fff); if l < 4 || at + l > len { break; }
                let x = &m[at + 4..at + l]; if t == 1 && x.len() >= 4 { id = Some(u32::from_be_bytes(x[..4].try_into().unwrap())); } if t == 10 { data = x.to_vec(); }
                at += l.next_multiple_of(4);
            }
            if let Some(id) = id { v.push(Packet { queue: u16::from_be_bytes([m[18], m[19]]), id, data }); }
        }
        b = &b[len.next_multiple_of(4).min(b.len())..];
    }
    v
}
