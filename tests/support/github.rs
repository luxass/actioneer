//! Loopback-only GitHub REST fixture. Unexpected requests get a 404, never a proxy to GitHub.

use std::collections::HashMap;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

pub struct MockGitHub {
    address: SocketAddr,
    requests: Arc<Mutex<Vec<String>>>,
    worker: Option<JoinHandle<()>>,
}

impl MockGitHub {
    pub fn serve(routes: &[(&str, u16, &str)]) -> Self {
        Self::serve_after_connections(routes, 1)
    }

    /// Withhold replies until the first batch is in flight. No timing assumptions.
    pub fn serve_after_connections(routes: &[(&str, u16, &str)], mut batch_size: usize) -> Self {
        let routes: HashMap<_, _> = routes
            .iter()
            .map(|&(path, status, body)| (path.to_owned(), (status, body.to_owned())))
            .collect();
        let listener = TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
        let address = listener.local_addr().unwrap();
        let requests = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&requests);
        let worker = thread::spawn(move || {
            let mut replies = Vec::new();
            for stream in listener.incoming() {
                let stream = stream.unwrap();
                stream
                    .set_read_timeout(Some(Duration::from_secs(5)))
                    .unwrap();
                let mut lines = BufReader::new(&stream).lines();
                let Some(line) = lines.next() else { break }; // Wake-up from Drop.
                let line = line.unwrap();
                let path = line
                    .strip_prefix("GET ")
                    .unwrap()
                    .split_whitespace()
                    .next()
                    .unwrap();
                let mut headers = HashMap::new();
                for line in lines {
                    let line = line.unwrap();
                    if line.is_empty() {
                        break;
                    }
                    let (key, value) = line.split_once(':').unwrap();
                    assert!(
                        !key.eq_ignore_ascii_case("authorization"),
                        "unexpected credentials"
                    );
                    headers.insert(key.to_ascii_lowercase(), value.trim().to_owned());
                }
                assert_eq!(headers["accept"], "application/vnd.github+json");
                assert_eq!(headers["x-github-api-version"], "2022-11-28");
                assert_eq!(
                    headers["user-agent"],
                    format!("actioneer/{}", actioneer::VERSION)
                );
                log.lock().unwrap().push(path.to_owned());
                let (status, body) = routes
                    .get(path)
                    .map_or((404, "{}"), |(s, b)| (*s, b.as_str()));
                replies.push((stream, status, body));
                if replies.len() == batch_size {
                    for (mut stream, status, body) in replies.drain(..) {
                        write!(stream, "HTTP/1.1 {status} Fixture\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len()).unwrap();
                    }
                    batch_size = 1;
                }
            }
        });
        Self {
            address,
            requests,
            worker: Some(worker),
        }
    }

    pub fn url(&self) -> String {
        format!("http://{}", self.address)
    }

    pub fn assert_requests(&self, expected: &[&str]) {
        let mut actual = self.requests.lock().unwrap().clone();
        let mut expected = expected.to_vec();
        actual.sort();
        expected.sort();
        assert_eq!(actual, expected);
    }
}

impl Drop for MockGitHub {
    fn drop(&mut self) {
        // Unblock accept even if the client issued fewer requests than expected.
        drop(TcpStream::connect(self.address));
        let result = self.worker.take().unwrap().join();
        if !thread::panicking() {
            result.unwrap();
        }
    }
}
