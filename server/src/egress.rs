//! Public-only proxy: commands cannot reach host, LAN, metadata or browser ports.
use std::{
    net::{IpAddr, Ipv4Addr},
    path::Path,
    sync::{Arc, OnceLock},
    time::Duration,
};
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    net::{TcpListener, TcpStream, UnixListener},
    sync::Semaphore,
};
static BROWSER_PROXY: OnceLock<u16> = OnceLock::new();
/// Host names under which the trusted browser reaches a port of a Bot's computer.
pub const PREVIEW_DOMAIN: &str = ".zev-preview.invalid";
/// Open previews by their unguessable host label.
static PREVIEWS: std::sync::Mutex<Option<std::collections::HashMap<String, crate::sandbox::Preview>>> =
    std::sync::Mutex::new(None);

/// Registers a preview and returns the URL the trusted browser opens. Loopback and private
/// addresses stay blocked; only this URL reaches the computer that owns the preview.
pub fn open_preview(preview: crate::sandbox::Preview) -> String {
    let label: String = crate::random_bytes(12).iter().map(|b| format!("{b:02x}")).collect();
    let mut all = PREVIEWS.lock().unwrap();
    let all = all.get_or_insert_default();
    all.retain(|_, p| p.socket != preview.socket);
    all.insert(label.clone(), preview);
    format!("http://{label}{PREVIEW_DOMAIN}/")
}

/// Closes the previews whose socket lives under `folder` (a Bot's outputs).
pub fn close_previews(folder: &Path) {
    if let Some(all) = PREVIEWS.lock().unwrap().as_mut() {
        all.retain(|_, p| !p.socket.starts_with(folder));
    }
}

/// Connects to a preview, only when its socket is served from the computer that opened it.
/// The socket sits in a folder the Bot can write, so the path alone proves nothing: a link
/// could point at any host socket. The listener's network namespace cannot be faked.
async fn preview_upstream(host: &str) -> Option<tokio::net::UnixStream> {
    let label = host.strip_suffix(PREVIEW_DOMAIN)?;
    let (socket, network) = {
        let all = PREVIEWS.lock().unwrap();
        let p = all.as_ref()?.get(label)?;
        (p.socket.clone(), p.network)
    };
    let stream = tokio::time::timeout(Duration::from_secs(5), tokio::net::UnixStream::connect(socket))
        .await
        .ok()?
        .ok()?;
    let pid = stream.peer_cred().ok()?.pid()?;
    (crate::sandbox::network_of(pid) == Some(network)).then_some(stream)
}

/// The request header for the upstream: origin-form path, no proxy headers, and for previews
/// a closed connection so the browser cannot send its next request, to another host, down it.
fn forward_header(method: &str, url: &reqwest::Url, header: &str, close: bool) -> String {
    let mut path = url.path().to_string();
    if let Some(q) = url.query() {
        path.push('?');
        path.push_str(q);
    }
    let mut forwarded = format!("{method} {path} HTTP/1.1\r\n");
    for line in header.lines().skip(1).filter(|s| !s.is_empty()) {
        let name = line.split(':').next().unwrap_or("").trim().to_ascii_lowercase();
        if name.starts_with("proxy-") || (close && matches!(name.as_str(), "connection" | "keep-alive")) {
            continue;
        }
        forwarded.push_str(line);
        forwarded.push_str("\r\n");
    }
    if close {
        forwarded.push_str("Connection: close\r\n");
    }
    forwarded.push_str("\r\n");
    forwarded
}
pub fn browser_proxy() -> Option<u16> {
    BROWSER_PROXY.get().copied()
}

fn public(ip: Ipv4Addr) -> bool {
    let [a, b, c, _] = ip.octets();
    !ip.is_private()
        && !ip.is_loopback()
        && !ip.is_link_local()
        && !ip.is_broadcast()
        && a != 0
        && a < 224
        && !(a == 100 && (64..=127).contains(&b))
        && !(a == 192 && b == 0 && c == 0)
        && !(a == 198 && (b == 18 || b == 19))
}
pub async fn start(directory: &Path) -> std::io::Result<()> {
    let path = directory.join("egress.sock");
    let _ = std::fs::remove_file(&path);
    let listener = UnixListener::bind(&path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    }
    let slots = Arc::new(Semaphore::new(32));
    let browser = TcpListener::bind("127.0.0.1:0").await?;
    let _ = BROWSER_PROXY.set(browser.local_addr()?.port());
    // A page can fetch dozens of resources while shell jobs are still running.
    let browser_slots = Arc::new(Semaphore::new(96));
    tokio::spawn(async move {
        while let Ok((client, _)) = browser.accept().await {
            let Ok(Ok(slot)) = tokio::time::timeout(Duration::from_secs(3),
                browser_slots.clone().acquire_owned()).await else {
                continue;
            };
            tokio::spawn(async move {
                let _slot = slot;
                let _ = proxy(client).await;
            });
        }
    });
    tokio::spawn(async move {
        while let Ok((client, _)) = listener.accept().await {
            let Ok(slot) = slots.clone().try_acquire_owned() else {
                continue;
            };
            tokio::spawn(async move {
                let _slot = slot;
                let _ = tokio::time::timeout(Duration::from_secs(300), proxy(client)).await;
            });
        }
    });
    Ok(())
}
// Refresh the idle deadline in either direction. An active upload must not
// be interrupted simply because the tunnel has been open for five minutes.
async fn relay<A, B>(a: &mut A, b: &mut B, idle: Duration) -> std::io::Result<()>
where A: AsyncRead + AsyncWrite + Unpin, B: AsyncRead + AsyncWrite + Unpin {
    let (ar, aw) = tokio::io::split(a);
    let (br, bw) = tokio::io::split(b);
    async fn pump(mut r: impl AsyncRead + Unpin, mut w: impl AsyncWrite + Unpin,
                  last: &std::sync::Mutex<tokio::time::Instant>) -> std::io::Result<()> {
        let mut buf = vec![0; 16384];
        loop {
            let n = r.read(&mut buf).await?;
            if n == 0 { return w.shutdown().await; }
            w.write_all(&buf[..n]).await?;
            *last.lock().unwrap() = tokio::time::Instant::now();
        }
    }
    let last = std::sync::Mutex::new(tokio::time::Instant::now());
    tokio::select! {
        result = async { tokio::try_join!(pump(ar, bw, &last), pump(br, aw, &last)) } => result.map(|_| ()),
        _ = async {
            loop {
                let deadline = *last.lock().unwrap() + idle;
                tokio::time::sleep_until(deadline).await;
                if last.lock().unwrap().elapsed() >= idle { break; }
            }
        } => Ok(())
    }
}

async fn proxy<S: AsyncRead + AsyncWrite + Unpin>(mut client: S) -> std::io::Result<()> {
    let invalid = || std::io::Error::other("Egress request blocked");
    let mut bytes = Vec::new();
    let end;
    loop {
        let mut buf = [0; 2048];
        let n = tokio::time::timeout(Duration::from_secs(15), client.read(&mut buf))
            .await
            .map_err(|_| invalid())??;
        if n == 0 || bytes.len() + n > 16384 {
            return Err(invalid());
        }
        bytes.extend_from_slice(&buf[..n]);
        if let Some(i) = bytes.windows(4).position(|s| s == b"\r\n\r\n") {
            end = i + 4;
            break;
        }
    }
    let header = std::str::from_utf8(&bytes[..end]).map_err(|_| invalid())?;
    let mut first = header
        .lines()
        .next()
        .ok_or_else(invalid)?
        .split_whitespace();
    let method = first.next().ok_or_else(invalid)?;
    let target = first.next().ok_or_else(invalid)?;
    let connect = method == "CONNECT";
    let url = reqwest::Url::parse(&if connect {
        format!("https://{target}/")
    } else {
        target.into()
    })
    .map_err(|_| invalid())?;
    let host = url.host_str().ok_or_else(invalid)?.to_ascii_lowercase();
    let host = host.as_str();
    if host.ends_with(PREVIEW_DOMAIN) {
        let upstream = if connect || url.scheme() != "http" { None } else { preview_upstream(host).await };
        let Some(mut upstream) = upstream else {
            client
                .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                .await?;
            return Ok(());
        };
        upstream.write_all(forward_header(method, &url, header, true).as_bytes()).await?;
        upstream.write_all(&bytes[end..]).await?;
        relay(&mut client, &mut upstream, Duration::from_secs(300)).await?;
        return Ok(());
    }
    let owner = std::env::var("ZEV_OWNER_ORIGIN")
        .ok()
        .and_then(|v| reqwest::Url::parse(&v).ok());
    if owner
        .as_ref()
        .and_then(|u| u.host_str())
        .is_some_and(|h| h.eq_ignore_ascii_case(host))
    {
        client
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
            .await?;
        return Ok(());
    }
    let port = url.port_or_known_default().ok_or_else(invalid)?;
    if !matches!(port, 80 | 443)
        || (!connect && url.scheme() != "http")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return Err(invalid());
    }
    let addresses = tokio::time::timeout(Duration::from_secs(10), tokio::net::lookup_host((host, port))).await??;
    let mut upstream = None;
    for addr in addresses {
        if !matches!(addr.ip(),IpAddr::V4(ip) if public(ip)) {
            continue;
        }
        if let Ok(Ok(stream)) =
            tokio::time::timeout(Duration::from_secs(10), TcpStream::connect(addr)).await
        {
            upstream = Some(stream);
            break;
        }
    }
    let Some(mut upstream) = upstream else {
        client
            .write_all(b"HTTP/1.1 403 Forbidden\r\nContent-Length: 0\r\n\r\n")
            .await?;
        return Ok(());
    };
    if connect {
        client
            .write_all(b"HTTP/1.1 200 Connection Established\r\n\r\n")
            .await?;
    } else {
        upstream.write_all(forward_header(method, &url, header, false).as_bytes()).await?;
    }
    upstream.write_all(&bytes[end..]).await?;
    relay(&mut client, &mut upstream, Duration::from_secs(300)).await?;
    Ok(())
}
#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn relay_stays_open_while_active_then_expires() {
        use super::*;
        let (mut a, mut x) = tokio::io::duplex(64);
        let (mut b, mut y) = tokio::io::duplex(64);
        let relay = tokio::spawn(async move { relay(&mut x, &mut y, Duration::from_millis(300)).await });
        for i in 0..5 {
            tokio::time::sleep(Duration::from_millis(80)).await;
            a.write_u8(i).await.unwrap();
            assert_eq!(b.read_u8().await.unwrap(), i);
        }
        b.write_u8(1).await.unwrap();
        assert_eq!(a.read_u8().await.unwrap(), 1);
        tokio::time::timeout(Duration::from_secs(2), relay).await.unwrap().unwrap().unwrap();
    }
    #[test]
    fn private_destinations_are_denied() {
        for ip in [
            "127.0.0.1",
            "10.1.2.3",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "0.0.0.0",
            "224.0.0.1",
        ] {
            assert!(!super::public(ip.parse().unwrap()), "{ip}");
        }
        assert!(super::public("1.1.1.1".parse().unwrap()));
    }
}
