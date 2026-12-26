//! The web pages a task brings, served on the loopback address while the task runs: the agent's
//! `open` takes web addresses only, and a page the suite writes itself can't change under it.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::Arc;
use std::thread;

use crate::task::Page;

/// Serves `pages` until the process ends. Returns the address they are under, such as
/// `http://127.0.0.1:41234`.
pub fn serve(pages: &[Page]) -> std::io::Result<String> {
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let address = format!("http://{}", listener.local_addr()?);
    let pages: Arc<HashMap<String, String>> = Arc::new(
        pages
            .iter()
            .map(|p| (p.path.trim_start_matches('/').to_owned(), p.html.clone()))
            .collect(),
    );
    thread::spawn(move || {
        for stream in listener.incoming().flatten() {
            let pages = Arc::clone(&pages);
            thread::spawn(move || answer(stream, &pages));
        }
    });
    Ok(address)
}

fn answer(stream: TcpStream, pages: &HashMap<String, String>) {
    let mut reader = BufReader::new(&stream);
    let mut line = String::new();
    if reader.read_line(&mut line).is_err() {
        return;
    }
    // The headers aren't needed, but are read so the browser sees its request taken.
    let mut header = String::new();
    while reader.read_line(&mut header).is_ok_and(|n| n > 2) {
        header.clear();
    }
    let page = page_for(&line).and_then(|path| pages.get(path));
    let (status, body) = match page {
        Some(html) => ("200 OK", html.as_str()),
        None => ("404 Not Found", "<!doctype html><title>Not found</title>"),
    };
    let reply = format!(
        "HTTP/1.1 {status}\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\n\
Cache-Control: no-store\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = (&stream).write_all(reply.as_bytes());
}

/// The page a request line asks for: `GET /done.html?agree=on HTTP/1.1` asks for `done.html`.
fn page_for(request: &str) -> Option<&str> {
    let mut words = request.split_whitespace();
    let method = words.next()?;
    let target = words.next()?;
    if method != "GET" && method != "POST" {
        return None;
    }
    let path = target.split(['?', '#']).next()?.trim_start_matches('/');
    Some(if path.is_empty() { "index.html" } else { path })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Read;

    #[test]
    fn a_request_line_names_its_page() {
        assert_eq!(
            page_for("GET /done.html?agree=on HTTP/1.1\r\n"),
            Some("done.html")
        );
        assert_eq!(page_for("GET / HTTP/1.1"), Some("index.html"));
        assert_eq!(page_for("DELETE /x HTTP/1.1"), None);
        assert_eq!(page_for(""), None);
    }

    #[test]
    fn pages_are_served_on_the_loopback_address() {
        let address = serve(&[Page {
            path: "recipe.html".into(),
            html: "<title>Plain page</title>".into(),
        }])
        .unwrap();
        let get = |path: &str| {
            let host = address.trim_start_matches("http://");
            let mut stream = TcpStream::connect(host).unwrap();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: {host}\r\n\r\n").unwrap();
            let mut reply = String::new();
            stream.read_to_string(&mut reply).unwrap();
            reply
        };
        let found = get("/recipe.html?x=1");
        assert!(found.starts_with("HTTP/1.1 200 OK"));
        assert!(found.ends_with("<title>Plain page</title>"));
        assert!(get("/missing.html").starts_with("HTTP/1.1 404"));
    }
}
