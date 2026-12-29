//! The only way out of the application: small blocking HTTP requests.

use gittree_core::{Error, Result};
use std::io::Read;
use std::time::Duration;
pub use ureq::http::Method;
use ureq::http::Request as HttpRequest;
use url::{Host, Url};

const MAX_RESPONSE_BYTES: u64 = 20 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Request {
    pub method: Method,
    pub url: String,
    pub headers: Vec<(&'static str, String)>,
    pub body: Option<String>,
    pub timeout: Duration,
}

impl Request {
    pub fn new(method: Method, url: impl Into<String>) -> Self {
        Self {
            method,
            url: url.into(),
            headers: vec![("accept", "application/json".to_owned())],
            body: None,
            timeout: Duration::from_secs(30),
        }
    }

    pub fn header(mut self, name: &'static str, value: impl Into<String>) -> Self {
        self.headers.push((name, value.into()));
        self
    }

    pub fn json(mut self, body: &serde_json::Value) -> Self {
        self.body = Some(body.to_string());
        self.header("content-type", "application/json")
    }

    pub fn form(mut self, fields: &[(&str, &str)]) -> Self {
        let mut form = url::form_urlencoded::Serializer::new(String::new());
        self.body = Some(form.extend_pairs(fields).finish());
        self.header("content-type", "application/x-www-form-urlencoded")
    }
}

#[derive(Debug, Clone, Default)]
pub struct Response {
    pub status: u16,
    /// Names are lowercase.
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl Response {
    pub fn header(&self, name: &str) -> Option<&str> {
        let mut headers = self.headers.iter();
        headers
            .find(|(key, _)| key == name)
            .map(|(_, value)| value.as_str())
    }

    pub fn is_success(&self) -> bool {
        (200..300).contains(&self.status)
    }
}

/// Replaced in tests, so that they never reach the network.
pub trait HttpClient: Send + Sync {
    /// An answer with an error status is not an `Err`.
    fn send(&self, request: Request) -> Result<Response>;

    /// Hands out a large file piece by piece, with its size when known.
    fn download(&self, url: &str, sink: &mut Sink<'_>) -> Result<()>;
}

pub type Sink<'a> = dyn FnMut(&[u8], Option<u64>) -> Result<()> + 'a;

pub struct SystemHttpClient {
    agent: ureq::Agent,
}

impl Default for SystemHttpClient {
    fn default() -> Self {
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .user_agent(concat!("GitTree/", env!("GITTREE_VERSION")))
            .build();
        Self {
            agent: config.new_agent(),
        }
    }
}

impl HttpClient for SystemHttpClient {
    fn send(&self, request: Request) -> Result<Response> {
        let loopback = is_loopback(&request.url);
        let mut builder = HttpRequest::builder()
            .method(request.method)
            .uri(&request.url);
        for (name, value) in &request.headers {
            builder = builder.header(*name, value);
        }
        let outgoing = builder
            .body(request.body.unwrap_or_default())
            .map_err(|error| Error::rejected(format!("Invalid request: {error}")))?;
        // Tokens must never travel in clear text, not even after a redirect.
        let outgoing = self
            .agent
            .configure_request(outgoing)
            .https_only(!loopback)
            .timeout_global(Some(request.timeout))
            .build();
        let response = self.agent.run(outgoing).map_err(connection_error)?;
        let (parts, mut body) = response.into_parts();
        let body = body
            .with_config()
            .limit(MAX_RESPONSE_BYTES)
            .lossy_utf8(true)
            .read_to_string()
            .map_err(connection_error)?;
        let headers = parts.headers.iter().filter_map(|(name, value)| {
            Some((name.as_str().to_owned(), value.to_str().ok()?.to_owned()))
        });
        Ok(Response {
            status: parts.status.as_u16(),
            headers: headers.collect(),
            body,
        })
    }

    fn download(&self, url: &str, sink: &mut Sink<'_>) -> Result<()> {
        let request = self.agent.get(url).config().https_only(!is_loopback(url));
        // No limit for the whole file: connections can be slow.
        let request = request
            .timeout_connect(Some(Duration::from_secs(30)))
            .timeout_recv_response(Some(Duration::from_secs(60)))
            .build();
        let response = request.call().map_err(connection_error)?;
        if !response.status().is_success() {
            let status = response.status().as_u16();
            return Err(Error::Io(format!(
                "The server answered with status {status}"
            )));
        }
        let mut body = response.into_body();
        let size = body.content_length();
        let mut reader = body.as_reader();
        let mut buffer = vec![0; 64 * 1024];
        loop {
            match reader.read(&mut buffer)? {
                0 => return Ok(()),
                count => sink(&buffer[..count], size)?,
            }
        }
    }
}

/// Local AI servers have no certificate.
pub fn is_loopback(url: &str) -> bool {
    match Url::parse(url).as_ref().map(Url::host) {
        Ok(Some(Host::Domain(name))) => name == "localhost",
        Ok(Some(Host::Ipv4(address))) => address.is_loopback(),
        Ok(Some(Host::Ipv6(address))) => address.is_loopback(),
        _ => false,
    }
}

fn connection_error(error: ureq::Error) -> Error {
    Error::Io(match error {
        ureq::Error::Timeout(_) => "The server did not answer in time".to_owned(),
        ureq::Error::BodyExceedsLimit(_) => "The answer of the server is too large".to_owned(),
        error => format!("The server cannot be reached: {error}"),
    })
}

#[cfg(test)]
pub(crate) mod fake {
    use super::*;
    use serde_json::Value;
    use std::sync::{Arc, Mutex};

    type Answer = dyn Fn(&Request) -> Response + Send + Sync;

    /// Answers with a function and remembers the requests.
    #[derive(Clone)]
    pub struct FakeHttp {
        answer: Arc<Answer>,
        requests: Arc<Mutex<Vec<Request>>>,
    }

    impl FakeHttp {
        pub fn new(answer: impl Fn(&Request) -> Response + Send + Sync + 'static) -> Self {
            Self {
                answer: Arc::new(answer),
                requests: Arc::default(),
            }
        }

        /// `METHOD url` of every request, in order.
        pub fn calls(&self) -> Vec<String> {
            let requests = self.requests.lock().unwrap();
            let line = |request: &Request| format!("{} {}", request.method, request.url);
            requests.iter().map(line).collect()
        }

        pub fn request(&self, index: usize) -> Request {
            self.requests.lock().unwrap()[index].clone()
        }

        /// JSON body of the last request whose URL ends with `suffix`.
        pub fn body(&self, suffix: &str) -> Value {
            let requests = self.requests.lock().unwrap();
            let mut matching = requests.iter().rev();
            let request = matching
                .find(|request| request.url.ends_with(suffix) && request.body.is_some())
                .unwrap_or_else(|| panic!("no request to {suffix}"));
            serde_json::from_str(request.body.as_ref().unwrap()).unwrap()
        }
    }

    impl HttpClient for FakeHttp {
        fn send(&self, request: Request) -> Result<Response> {
            self.requests.lock().unwrap().push(request.clone());
            Ok((self.answer)(&request))
        }

        fn download(&self, url: &str, sink: &mut Sink<'_>) -> Result<()> {
            let body = self.send(Request::new(Method::GET, url))?.body;
            let size = body.len() as u64;
            sink(body.as_bytes(), Some(size))
        }
    }

    pub fn answer(status: u16, body: impl ToString) -> Response {
        Response {
            status,
            headers: Vec::new(),
            body: body.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;
    use std::net::TcpListener;

    #[test]
    fn plain_http_is_only_for_this_computer() {
        for url in [
            "http://localhost:1/",
            "http://127.0.0.1/",
            "http://[::1]:8/",
        ] {
            assert!(is_loopback(url), "{url}");
        }
        for url in [
            "http://localhost.example.com/",
            "http://10.0.0.1/",
            "nothing",
        ] {
            assert!(!is_loopback(url), "{url}");
        }
        let request = Request::new(Method::GET, "http://example.test/");
        assert!(SystemHttpClient::default().send(request).is_err());
    }

    #[test]
    fn error_answers_keep_their_body() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/path", listener.local_addr().unwrap());
        let server = std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut received = Vec::new();
            let mut buffer = [0; 1024];
            while !received.ends_with(b"a=1+2") {
                let count = stream.read(&mut buffer).unwrap();
                received.extend_from_slice(&buffer[..count]);
            }
            let answer = "HTTP/1.1 404 Not Found\r\nX-Test: yes\r\nContent-Length: 4\r\n\r\ngone";
            stream.write_all(answer.as_bytes()).unwrap();
            String::from_utf8(received).unwrap()
        });
        let request = Request::new(Method::POST, url).form(&[("a", "1 2")]);
        let response = SystemHttpClient::default().send(request).unwrap();
        assert_eq!((response.status, response.body.as_str()), (404, "gone"));
        assert_eq!(response.header("x-test"), Some("yes"));
        assert!(server.join().unwrap().starts_with("POST /path HTTP/1.1"));
    }
}
