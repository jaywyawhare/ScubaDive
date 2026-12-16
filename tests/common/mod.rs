use std::{
    io::{BufRead, BufReader, Read, Write},
    net::TcpListener,
};

/// Answers one HTTP request and returns its lowercase head and its body.
pub fn answer(listener: &TcpListener, status: u16, reply: &[u8]) -> (String, Vec<u8>) {
    let (mut stream, _) = listener.accept().unwrap();
    let mut reader = BufReader::new(stream.try_clone().unwrap());
    let mut head = String::new();
    while !head.ends_with("\r\n\r\n") {
        assert!(reader.read_line(&mut head).unwrap() > 0);
    }
    let head = head.to_lowercase();
    let length = head.split("content-length: ").nth(1).unwrap();
    let mut body = vec![0; length.lines().next().unwrap().parse().unwrap()];
    reader.read_exact(&mut body).unwrap();
    write!(
        stream,
        "HTTP/1.1 {status} X\r\nretry-after: 0\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
        reply.len()
    )
    .unwrap();
    stream.write_all(reply).unwrap();
    (head, body)
}
