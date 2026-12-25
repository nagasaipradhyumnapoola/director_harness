//! Ports of a machine over the connection the user signed in with. A
//! forwarding that `ssh` adds to a shared connection stays after the command
//! that asked for it is gone. So this listens itself, and carries each
//! connection with an `ssh` of its own that ends with it.

use std::net::{Ipv4Addr, Ipv6Addr};
use std::time::Duration;

use anyhow::{Result, bail, ensure};
use director_cloud::host::Host;
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::{TcpListener, TcpStream};

/// Serves until the machine is signed out of. Each connection goes to `to`,
/// or where it says itself, as a SOCKS proxy.
pub async fn serve(h: &Host, l: &TcpListener, to: Option<String>) -> Result<()> {
    let mut look = tokio::time::interval(Duration::from_secs(5));
    loop {
        tokio::select! {
            c = l.accept() => {
                let (h, to, (s, _)) = (h.clone(), to.clone(), c?);
                tokio::spawn(async move {
                    // The one who connected sees it end.
                    let _ = one(&h, s, to).await;
                });
            }
            _ = look.tick() => {
                if h.connection().is_none() {
                    bail!("the connection ended");
                }
            }
        }
    }
}

async fn one(h: &Host, mut s: TcpStream, to: Option<String>) -> Result<()> {
    let to = match to {
        Some(t) => t,
        None => tokio::time::timeout(Duration::from_secs(20), wanted(&mut s)).await??,
    };
    let Some(mut c) = h.carry(&to)? else {
        bail!("nobody is signed in");
    };
    let mut child = c.spawn()?;
    let (Some(mut i), Some(mut o)) = (child.stdin.take(), child.stdout.take()) else {
        bail!("no pipes");
    };
    let (mut r, mut w) = s.split();
    let up = async {
        let _ = tokio::io::copy(&mut r, &mut i).await;
        let _ = i.shutdown().await;
        drop(i);
        // What the machine still says is waited for.
        std::future::pending::<()>().await;
    };
    let down = async {
        let _ = tokio::io::copy(&mut o, &mut w).await;
        let _ = w.shutdown().await;
    };
    tokio::select! {
        () = up => {}
        () = down => {}
    }
    let _ = child.kill().await;
    Ok(())
}

/// Where a SOCKS 5 client wants to go. It is told that it is there, since
/// `ssh` does not say when it is; if it cannot be, the connection ends.
async fn wanted(s: &mut TcpStream) -> Result<String> {
    let mut head = [0u8; 2];
    s.read_exact(&mut head).await?;
    ensure!(head[0] == 5, "not SOCKS 5");
    let mut ways = vec![0u8; usize::from(head[1])];
    s.read_exact(&mut ways).await?;
    s.write_all(&[5, 0]).await?;
    let mut ask = [0u8; 4];
    s.read_exact(&mut ask).await?;
    if ask[0] != 5 || ask[1] != 1 {
        s.write_all(&[5, 7, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
        bail!("only connections are carried");
    }
    let host = match ask[3] {
        1 => {
            let mut a = [0u8; 4];
            s.read_exact(&mut a).await?;
            Ipv4Addr::from(a).to_string()
        }
        3 => {
            let mut name = vec![0u8; usize::from(s.read_u8().await?)];
            s.read_exact(&mut name).await?;
            let plain = |b: &u8| b.is_ascii_alphanumeric() || b".-_".contains(b);
            ensure!(
                !name.is_empty() && name.iter().all(plain),
                "that is no host name"
            );
            String::from_utf8(name)?
        }
        4 => {
            let mut a = [0u8; 16];
            s.read_exact(&mut a).await?;
            format!("[{}]", Ipv6Addr::from(a))
        }
        _ => bail!("no such kind of address"),
    };
    let port = s.read_u16().await?;
    s.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
    Ok(format!("{host}:{port}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn asked(bytes: &[u8]) -> (Result<String>, Vec<u8>) {
        let l = TcpListener::bind(("127.0.0.1", 0)).await.expect("bind");
        let mut c = TcpStream::connect(l.local_addr().expect("addr"))
            .await
            .expect("connect");
        let (mut s, _) = l.accept().await.expect("accept");
        c.write_all(bytes).await.expect("write");
        c.shutdown().await.expect("shutdown");
        let to = wanted(&mut s).await;
        drop(s);
        let mut said = Vec::new();
        let _ = c.read_to_end(&mut said).await;
        (to, said)
    }

    #[tokio::test]
    async fn a_proxy_client_says_where_it_goes() {
        let mut name = vec![5, 1, 0, 5, 1, 0, 3, 9];
        name.extend_from_slice(b"localhost");
        name.extend_from_slice(&[0x1f, 0x90]);
        let (to, said) = asked(&name).await;
        assert_eq!(to.expect("to"), "localhost:8080");
        assert_eq!(said, [5, 0, 5, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
        let (to, _) = asked(&[5, 1, 0, 5, 1, 0, 1, 127, 0, 0, 1, 0, 80]).await;
        assert_eq!(to.expect("to"), "127.0.0.1:80");
        let mut six = vec![5, 1, 0, 5, 1, 0, 4];
        six.extend_from_slice(&Ipv6Addr::LOCALHOST.octets());
        six.extend_from_slice(&[0, 80]);
        assert_eq!(asked(&six).await.0.expect("to"), "[::1]:80");
        // Neither another protocol, nor a name that is none.
        assert!(asked(b"GET / HTTP/1.1\r\n").await.0.is_err());
        assert!(
            asked(&[5, 1, 0, 5, 2, 0, 1, 0, 0, 0, 0, 0, 80])
                .await
                .0
                .is_err()
        );
        assert!(
            asked(&[5, 1, 0, 5, 1, 0, 3, 2, b'a', b' ', 0, 80])
                .await
                .0
                .is_err()
        );
    }
}
