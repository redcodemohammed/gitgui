#![allow(dead_code)]
//! A stand-in for a Gitea server, on this machine only.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};

#[derive(Clone, Debug, Default)]
pub struct Request {
    pub method: String,
    /// With the query.
    pub path: String,
    pub token: Option<String>,
    pub body: String,
}

pub struct Answer {
    pub status: u16,
    pub body: String,
    pub header: Option<String>,
}

pub fn json(status: u16, body: serde_json::Value) -> Answer {
    Answer {
        status,
        body: body.to_string(),
        header: None,
    }
}

pub struct Server {
    pub address: String,
    pub requests: Arc<Mutex<Vec<Request>>>,
}

impl Server {
    pub fn start(answer: impl Fn(&Request) -> Answer + Send + Sync + 'static) -> Server {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let requests = Arc::new(Mutex::new(Vec::new()));
        let (seen, answer) = (requests.clone(), Arc::new(answer));
        std::thread::spawn(move || {
            for stream in listener.incoming().flatten() {
                let (seen, answer) = (seen.clone(), answer.clone());
                std::thread::spawn(move || {
                    let Some(request) = read(&stream) else { return };
                    seen.lock().unwrap().push(request.clone());
                    write(stream, answer(&request));
                });
            }
        });
        Server { address, requests }
    }

    pub fn requests(&self) -> Vec<Request> {
        self.requests.lock().unwrap().clone()
    }

    pub fn count(&self, method: &str, part: &str) -> usize {
        let seen = self.requests();
        let matches = seen
            .iter()
            .filter(|it| it.method == method && it.path.contains(part));
        matches.count()
    }
}

fn read(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut words = line.split_whitespace();
    let mut request = Request {
        method: words.next()?.into(),
        path: words.next()?.into(),
        ..Default::default()
    };
    let mut length = 0;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).ok()?;
        let Some((name, value)) = line.trim_end().split_once(": ") else {
            break;
        };
        match name.to_lowercase().as_str() {
            "authorization" => request.token = Some(value.to_string()),
            "content-length" => length = value.parse().ok()?,
            _ => {}
        }
    }
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    request.body = String::from_utf8(body).ok()?;
    Some(request)
}

fn write(mut stream: TcpStream, answer: Answer) {
    let header = answer.header.map(|it| format!("{it}\r\n"));
    let _ = write!(
        stream,
        "HTTP/1.1 {} X\r\nContent-Length: {}\r\nConnection: close\r\n{}\r\n{}",
        answer.status,
        answer.body.len(),
        header.unwrap_or_default(),
        answer.body
    );
}

/// A pull request as Gitea describes it.
pub fn pull(number: u64, branch: &str, sha: &str, from: u64) -> serde_json::Value {
    serde_json::json!({
        "number": number,
        "title": format!("Pull {number}"),
        "html_url": format!("https://git.example.com/team/app/pulls/{number}"),
        "head": {"ref": branch, "sha": sha, "repo": {"id": from, "full_name": "x/app"}},
        "base": {"ref": "main", "sha": "0", "repo": {"id": 1, "full_name": "team/app"}},
    })
}
