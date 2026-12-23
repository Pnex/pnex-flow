use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

/// Whether the server gives an HTTP response. A connection is not enough: the process that another
/// test starts holds a copy of the closed listener of this port, until its `exec`.
pub fn answers(port: u16) -> bool {
    let mut reply = [0; 5];
    TcpStream::connect(("127.0.0.1", port))
        .and_then(|mut stream| {
            stream.set_read_timeout(Some(Duration::from_secs(5)))?;
            stream.write_all(b"GET / HTTP/1.0\r\n\r\n")?;
            stream.read_exact(&mut reply)
        })
        .is_ok_and(|()| &reply == b"HTTP/")
}
