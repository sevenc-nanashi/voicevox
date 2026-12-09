use std::{
    io,
    net::{SocketAddr, TcpListener},
};
use tokio::net::lookup_host;

pub(crate) async fn find_alt_port(
    hostname: &str,
    default_port: u16,
    is_reserved: impl Fn(u16) -> bool,
) -> io::Result<Option<String>> {
    let hostname = hostname.trim_start_matches('[').trim_end_matches(']');
    let mut address = lookup_host((hostname, default_port))
        .await?
        .next()
        .ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AddrNotAvailable,
                "Engine hostname did not resolve",
            )
        })?;
    if default_port == 0 || !is_reserved(default_port) {
        if let Ok(port) = bind_port(address) {
            if !is_reserved(port) {
                return Ok((port != default_port).then(|| port.to_string()));
            }
        }
    }
    if default_port != 0 {
        for port in default_port..default_port.saturating_add(100) {
            address.set_port(port + 1);
            if !is_reserved(address.port()) && bind_port(address).is_ok() {
                let port = address.port();
                return Ok(Some(port.to_string()));
            }
        }
    }
    address.set_port(0);
    for _ in 0..100 {
        let port = bind_port(address)?;
        if !is_reserved(port) {
            return Ok(Some(port.to_string()));
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AddrNotAvailable,
        "No unreserved engine port found",
    ))
}

fn bind_port(address: SocketAddr) -> io::Result<u16> {
    Ok(TcpListener::bind(address)?.local_addr()?.port())
}
