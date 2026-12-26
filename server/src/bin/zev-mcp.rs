//! MCP relay inside the Claude sandbox. Claude speaks MCP over this process's stdin and stdout;
//! botd serves ZevBot's tools on a Unix socket. The relay only copies bytes both ways.
use std::{
    io::{Read, Write},
    os::unix::net::UnixStream,
    thread,
};

fn pump(mut from: impl Read, mut to: impl Write) {
    let mut buf = [0u8; 64 * 1024];
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 || to.write_all(&buf[..n]).is_err() || to.flush().is_err() {
            break;
        }
    }
}

fn main() {
    let path = std::env::args().nth(1).unwrap_or_else(|| "/zev-session/mcp.sock".into());
    let Ok(socket) = UnixStream::connect(&path) else {
        eprintln!("zev-mcp: cannot reach ZevBot's tools");
        std::process::exit(1);
    };
    let reader = socket.try_clone().expect("clone socket");
    let out = thread::spawn(move || pump(reader, std::io::stdout()));
    pump(std::io::stdin(), &socket);
    let _ = socket.shutdown(std::net::Shutdown::Write);
    let _ = out.join();
}
