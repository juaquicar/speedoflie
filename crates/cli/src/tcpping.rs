//! Measuring from this machine: TCP handshake timing.
//!
//! A TCP connect completes after exactly one round trip (SYN, SYN-ACK), needs
//! no privileges and passes through VPN tunnels like any other traffic. Via a
//! SOCKS5 proxy the same idea applies to the proxy's CONNECT reply.

use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Socks5 {
    pub addr: SocketAddr,
    pub auth: Option<(String, String)>,
    pub label: String,
}

impl Socks5 {
    /// Parses `socks5://[user:pass@]host:port` (the scheme is optional).
    pub fn parse(s: &str) -> Result<Socks5, String> {
        let rest = s
            .strip_prefix("socks5://")
            .or_else(|| s.strip_prefix("socks5h://"))
            .unwrap_or(s);
        if rest.contains("://") {
            return Err("only SOCKS5 proxies are supported (socks5://host:port)".into());
        }
        let (auth, hostport) = match rest.rsplit_once('@') {
            Some((a, h)) => {
                let (u, p) = a
                    .split_once(':')
                    .ok_or("proxy credentials must be user:pass")?;
                (Some((u.to_owned(), p.to_owned())), h)
            }
            None => (None, rest),
        };
        let addr = hostport
            .to_socket_addrs()
            .map_err(|e| format!("cannot resolve proxy {hostport}: {e}"))?
            .next()
            .ok_or_else(|| format!("cannot resolve proxy {hostport}"))?;
        Ok(Socks5 {
            addr,
            auth,
            label: hostport.to_owned(),
        })
    }
}

const TIMEOUT: Duration = Duration::from_millis(2500);

fn direct(addr: SocketAddr) -> Option<f64> {
    let t0 = Instant::now();
    let s = TcpStream::connect_timeout(&addr, TIMEOUT).ok()?;
    let dt = t0.elapsed().as_secs_f64() * 1000.0;
    drop(s);
    Some(dt)
}

fn via_socks(proxy: &Socks5, addr: SocketAddr) -> Option<f64> {
    let mut s = TcpStream::connect_timeout(&proxy.addr, TIMEOUT).ok()?;
    s.set_read_timeout(Some(TIMEOUT * 2)).ok()?;
    s.set_write_timeout(Some(TIMEOUT)).ok()?;
    s.set_nodelay(true).ok()?;
    let mut buf = [0u8; 2];
    if let Some((user, pass)) = &proxy.auth {
        s.write_all(&[5, 2, 0, 2]).ok()?;
        s.read_exact(&mut buf).ok()?;
        if buf == [5, 2] {
            let mut m = vec![1, user.len() as u8];
            m.extend_from_slice(user.as_bytes());
            m.push(pass.len() as u8);
            m.extend_from_slice(pass.as_bytes());
            s.write_all(&m).ok()?;
            s.read_exact(&mut buf).ok()?;
            if buf[1] != 0 {
                return None;
            }
        } else if buf != [5, 0] {
            return None;
        }
    } else {
        s.write_all(&[5, 1, 0]).ok()?;
        s.read_exact(&mut buf).ok()?;
        if buf != [5, 0] {
            return None;
        }
    }
    let mut req = vec![5, 1, 0];
    match addr {
        SocketAddr::V4(a) => {
            req.push(1);
            req.extend_from_slice(&a.ip().octets());
        }
        SocketAddr::V6(a) => {
            req.push(4);
            req.extend_from_slice(&a.ip().octets());
        }
    }
    req.extend_from_slice(&addr.port().to_be_bytes());
    // The clock covers: request to proxy, proxy's handshake with the
    // target, reply back. One client-proxy round trip plus one
    // proxy-target round trip.
    let t0 = Instant::now();
    s.write_all(&req).ok()?;
    let mut head = [0u8; 4];
    s.read_exact(&mut head).ok()?;
    let dt = t0.elapsed().as_secs_f64() * 1000.0;
    (head[1] == 0).then_some(dt)
}

/// Minimum handshake time to `addr` over `attempts` tries, in ms.
pub fn measure(addr: SocketAddr, proxy: Option<&Socks5>, attempts: u32) -> Option<f64> {
    let mut best: Option<f64> = None;
    let mut failures = 0;
    for i in 0..attempts {
        let r = match proxy {
            Some(p) => via_socks(p, addr),
            None => direct(addr),
        };
        match r {
            Some(ms) => best = Some(best.map_or(ms, |b: f64| b.min(ms))),
            None => {
                failures += 1;
                if failures >= 2 && best.is_none() {
                    return None;
                }
            }
        }
        if i + 1 < attempts {
            std::thread::sleep(Duration::from_millis(40));
        }
    }
    best
}

/// Measures many targets with bounded concurrency, preserving order.
/// `progress` is called after each one completes.
pub fn measure_all(
    targets: &[SocketAddr],
    proxy: Option<&Socks5>,
    attempts: u32,
    concurrency: usize,
    progress: &(dyn Fn(usize) + Sync),
) -> Vec<Option<f64>> {
    let next = AtomicUsize::new(0);
    let done = AtomicUsize::new(0);
    let results: Vec<std::sync::Mutex<Option<f64>>> = targets
        .iter()
        .map(|_| std::sync::Mutex::new(None))
        .collect();
    std::thread::scope(|scope| {
        for _ in 0..concurrency.clamp(1, targets.len().max(1)) {
            scope.spawn(|| loop {
                let i = next.fetch_add(1, Ordering::Relaxed);
                if i >= targets.len() {
                    break;
                }
                let r = measure(targets[i], proxy, attempts);
                *results[i].lock().expect("no panics while holding the lock") = r;
                progress(done.fetch_add(1, Ordering::Relaxed) + 1);
            });
        }
    });
    results
        .into_iter()
        .map(|m| m.into_inner().expect("lock not poisoned"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::TcpListener;

    #[test]
    fn parses_proxy_urls() {
        let p = Socks5::parse("socks5://127.0.0.1:1080").unwrap();
        assert_eq!(p.addr.port(), 1080);
        assert!(p.auth.is_none());
        let p = Socks5::parse("socks5://bob:s3cret@127.0.0.1:9050").unwrap();
        assert_eq!(p.auth, Some(("bob".into(), "s3cret".into())));
        assert!(Socks5::parse("http://127.0.0.1:8080").is_err());
    }

    #[test]
    fn times_a_local_handshake() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let ms = measure(l.local_addr().unwrap(), None, 3).unwrap();
        assert!(ms < 50.0);
    }

    #[test]
    fn closed_port_is_none() {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = l.local_addr().unwrap();
        drop(l);
        assert!(measure(addr, None, 3).is_none());
    }

    /// A minimal SOCKS5 server that delays its CONNECT reply.
    #[test]
    fn times_through_a_socks5_proxy() {
        let target = TcpListener::bind("127.0.0.1:0").unwrap();
        let proxy = TcpListener::bind("127.0.0.1:0").unwrap();
        let paddr = proxy.local_addr().unwrap();
        std::thread::spawn(move || {
            for c in proxy.incoming().take(3) {
                let mut c = c.unwrap();
                let mut b = [0u8; 3];
                c.read_exact(&mut b).unwrap();
                c.write_all(&[5, 0]).unwrap();
                let mut req = [0u8; 10];
                c.read_exact(&mut req).unwrap();
                let port = u16::from_be_bytes([req[8], req[9]]);
                let _up = TcpStream::connect(("127.0.0.1", port)).unwrap();
                std::thread::sleep(Duration::from_millis(30));
                c.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).unwrap();
            }
        });
        let p = Socks5 {
            addr: paddr,
            auth: None,
            label: "test".into(),
        };
        let ms = measure(target.local_addr().unwrap(), Some(&p), 3).unwrap();
        assert!((30.0..200.0).contains(&ms), "{ms}");
    }

    #[test]
    fn measure_all_keeps_order() {
        let a = TcpListener::bind("127.0.0.1:0").unwrap();
        let dead = {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            l.local_addr().unwrap()
        };
        let r = measure_all(&[a.local_addr().unwrap(), dead], None, 2, 4, &|_| {});
        assert!(r[0].is_some() && r[1].is_none());
    }
}
