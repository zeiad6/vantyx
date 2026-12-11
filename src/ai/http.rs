//! Bounded HTTP transport for the AI host layer.
//!
//! Loopback HTTP uses `std::net`; HTTPS uses the system `curl` binary with
//! explicit arguments and no shell. The transport enforces the network policy,
//! header hygiene, timeouts, and response-size limits. It does not interpret
//! provider payloads.

use super::provider::{
    AI_E_CONFIG, AI_E_CONNECT, AI_E_IO, AI_E_NETWORK_DISABLED, AI_E_PROVIDER,
    AI_E_RESPONSE_TOO_LARGE, AI_E_TIMEOUT, AI_E_UNSUPPORTED, AiError,
};
use super::redact;
use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub const DEFAULT_TIMEOUT: Duration = Duration::from_secs(120);
/// Default HTTPS connect timeout. The effective connect phase is
/// `min(connect_timeout, request timeout)`, which preserves the historical
/// `min(total timeout, 10 s)` derivation while the default is in effect.
pub const DEFAULT_CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
pub const DEFAULT_MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_REQUEST_BYTES: usize = 1024 * 1024;
/// Hard ceiling for one transport timeout. The CLI config clamps to the same
/// value; the library constructor clamps here so `Instant + timeout` cannot
/// overflow.
pub const MAX_HTTP_TIMEOUT: Duration = Duration::from_secs(3600);
/// Hard ceiling for one HTTPS connect timeout, matching `MAX_HTTP_TIMEOUT`.
pub const MAX_CONNECT_TIMEOUT: Duration = Duration::from_secs(3600);
const MAX_HEADER_BYTES: usize = 64 * 1024;
const MAX_HEADERS: usize = 64;
const MAX_CHUNK_LINE_BYTES: usize = 1024;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum UrlScheme {
    Http,
    Https,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedUrl {
    pub scheme: UrlScheme,
    pub host: String,
    pub port: u16,
    pub path: String,
}

impl ParsedUrl {
    /// A syntactic loopback check on the URL host.
    ///
    /// This is a pre-check, not the network boundary: a host name such as
    /// `localhost` is trusted only because the plaintext HTTP connector
    /// independently verifies every resolved address is loopback before it
    /// connects. HTTPS never uses this check to permit plaintext.
    pub fn is_loopback(&self) -> bool {
        if self.host.eq_ignore_ascii_case("localhost") {
            return true;
        }
        self.host
            .parse::<IpAddr>()
            .is_ok_and(|address| address.is_loopback())
    }

    pub fn host_header(&self) -> String {
        let host = if self.host.contains(':') {
            format!("[{}]", self.host)
        } else {
            self.host.clone()
        };
        let default_port = match self.scheme {
            UrlScheme::Http => 80,
            UrlScheme::Https => 443,
        };
        if self.port == default_port {
            host
        } else {
            format!("{host}:{}", self.port)
        }
    }
}

/// Parses an absolute HTTP(S) URL. Credentials in the URL, fragments, and
/// control characters are rejected.
pub fn parse_url(url: &str) -> Result<ParsedUrl, AiError> {
    if url.len() > 2048 {
        return Err(AiError::new(AI_E_CONFIG, "URL is longer than 2048 bytes"));
    }
    if url
        .chars()
        .any(|character| character.is_control() || character.is_whitespace())
    {
        return Err(AiError::new(
            AI_E_CONFIG,
            "URL must not contain whitespace or control characters",
        ));
    }
    let (scheme, rest) = url.split_once("://").ok_or_else(|| {
        AiError::new(
            AI_E_CONFIG,
            "URL must be absolute and start with http:// or https://",
        )
    })?;
    let scheme = match scheme.to_ascii_lowercase().as_str() {
        "http" => UrlScheme::Http,
        "https" => UrlScheme::Https,
        _ => {
            return Err(AiError::new(
                AI_E_CONFIG,
                "only http and https URLs are supported",
            ));
        }
    };
    if rest.is_empty() {
        return Err(AiError::new(AI_E_CONFIG, "URL is missing a host"));
    }
    if rest.contains('#') {
        return Err(AiError::new(AI_E_CONFIG, "URL fragments are not supported"));
    }
    let authority_end = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let raw_path = &rest[authority_end..];
    if authority.is_empty() {
        return Err(AiError::new(AI_E_CONFIG, "URL is missing a host"));
    }
    if authority.contains('@') {
        return Err(AiError::new(
            AI_E_CONFIG,
            "credentials in URLs are not supported; use an explicit API-key variable",
        ));
    }

    let (host, port_text) = if let Some(rest) = authority.strip_prefix('[') {
        let (host, after) = rest
            .split_once(']')
            .ok_or_else(|| AiError::new(AI_E_CONFIG, "unterminated IPv6 address in URL"))?;
        let port = after.strip_prefix(':');
        if !after.is_empty() && port.is_none() {
            return Err(AiError::new(AI_E_CONFIG, "invalid IPv6 URL authority"));
        }
        (host, port)
    } else if let Some((host, port)) = authority.rsplit_once(':') {
        if host.contains(':') {
            return Err(AiError::new(
                AI_E_CONFIG,
                "IPv6 addresses must be enclosed in brackets",
            ));
        }
        (host, Some(port))
    } else {
        (authority, None)
    };
    if host.is_empty() {
        return Err(AiError::new(AI_E_CONFIG, "URL is missing a host"));
    }
    if host.parse::<IpAddr>().is_err() && !host.eq_ignore_ascii_case("localhost") {
        let valid = host
            .chars()
            .all(|character| character.is_ascii_alphanumeric() || matches!(character, '-' | '.'));
        if !valid || host.starts_with('.') || host.ends_with('.') {
            return Err(AiError::new(AI_E_CONFIG, "invalid host name in URL"));
        }
    }
    let default_port = match scheme {
        UrlScheme::Http => 80,
        UrlScheme::Https => 443,
    };
    let port = match port_text {
        Some(text) if !text.is_empty() => text
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0)
            .ok_or_else(|| AiError::new(AI_E_CONFIG, "invalid port in URL"))?,
        _ => default_port,
    };
    let path = if raw_path.is_empty() {
        "/".to_string()
    } else if raw_path.starts_with('/') {
        raw_path.to_string()
    } else {
        format!("/{raw_path}")
    };
    Ok(ParsedUrl {
        scheme,
        host: host.to_string(),
        port,
        path,
    })
}

/// Host-level network policy. Localhost HTTP is allowed without a flag;
/// non-loopback endpoints require HTTPS and an explicit opt-in.
#[derive(Clone, Debug, Default)]
pub struct NetworkPolicy {
    allow_network: bool,
    allowed_hosts: Vec<String>,
}

impl NetworkPolicy {
    pub fn local_only() -> Self {
        Self::default()
    }

    pub fn with_network() -> Self {
        Self {
            allow_network: true,
            allowed_hosts: Vec::new(),
        }
    }

    pub fn with_allowed_host(mut self, host: impl Into<String>) -> Self {
        self.allowed_hosts.push(host.into());
        self
    }

    pub fn allows_network(&self) -> bool {
        self.allow_network
    }

    pub fn check(&self, url: &ParsedUrl) -> Result<(), AiError> {
        if !self.allowed_hosts.is_empty() {
            let host = url.host.to_ascii_lowercase();
            let host_port = format!("{host}:{}", url.port);
            let allowed = self.allowed_hosts.iter().any(|allowed| {
                let allowed = allowed.to_ascii_lowercase();
                allowed == host || allowed == host_port
            });
            if !allowed {
                return Err(AiError::new(
                    AI_E_NETWORK_DISABLED,
                    format!(
                        "host `{}` is not in the allowlist; add it explicitly before retrying",
                        url.host
                    ),
                ));
            }
        }
        match url.scheme {
            UrlScheme::Http if !url.is_loopback() => Err(AiError::new(
                AI_E_NETWORK_DISABLED,
                format!(
                    "refusing plaintext HTTP to non-loopback host `{}`; use https://",
                    url.host
                ),
            )),
            UrlScheme::Https if !self.allow_network => Err(AiError::new(
                AI_E_NETWORK_DISABLED,
                "remote HTTPS is disabled; pass --allow-network (or set VANTYX_AI_ALLOW_NETWORK=1)",
            )),
            _ => Ok(()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: String,
}

impl HttpResponse {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find_map(|(key, value)| key.eq_ignore_ascii_case(name).then_some(value.as_str()))
    }
}

pub type StartCallback<'a> = dyn FnMut(u16, &[(String, String)]) -> Result<(), AiError> + 'a;
pub type ChunkCallback<'a> = dyn FnMut(&[u8]) -> Result<(), AiError> + 'a;

pub struct StreamHandlers<'a> {
    pub on_start: &'a mut StartCallback<'a>,
    pub on_chunk: &'a mut ChunkCallback<'a>,
}

pub trait Transport {
    fn execute(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
    ) -> Result<HttpResponse, AiError>;

    /// Executes a request with an optional per-request timeout. The transport
    /// may cap the requested value; it must never extend its global limit.
    fn execute_with_timeout(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<HttpResponse, AiError> {
        let _ = timeout;
        self.execute(method, url, headers, body)
    }

    /// Executes a request and delivers the response incrementally. `on_start`
    /// is called once with the status and headers before any body bytes.
    /// Transports that cannot stream return `AI_E_UNSUPPORTED`.
    fn stream(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        timeout: Option<Duration>,
        handlers: &mut StreamHandlers<'_>,
    ) -> Result<(), AiError> {
        let _ = (method, url, headers, body, timeout, handlers);
        Err(AiError::new(
            AI_E_UNSUPPORTED,
            "this transport does not support streaming responses",
        ))
    }
}

pub struct HttpTransport {
    policy: NetworkPolicy,
    timeout: Duration,
    connect_timeout: Duration,
    max_response_bytes: usize,
}

impl HttpTransport {
    pub fn new(policy: NetworkPolicy) -> Self {
        Self {
            policy,
            timeout: DEFAULT_TIMEOUT,
            connect_timeout: DEFAULT_CONNECT_TIMEOUT,
            max_response_bytes: DEFAULT_MAX_RESPONSE_BYTES,
        }
    }

    pub fn with_timeout(mut self, timeout: Duration) -> Self {
        self.timeout = timeout.clamp(Duration::from_millis(1), MAX_HTTP_TIMEOUT);
        self
    }

    /// Sets the HTTPS connect timeout, clamped to 1 ms..[`MAX_CONNECT_TIMEOUT`].
    /// The effective connect phase is still capped by each request's total
    /// timeout, so a connect timeout never extends a request.
    pub fn with_connect_timeout(mut self, connect_timeout: Duration) -> Self {
        self.connect_timeout = connect_timeout.clamp(Duration::from_millis(1), MAX_CONNECT_TIMEOUT);
        self
    }

    pub fn with_max_response_bytes(mut self, max_response_bytes: usize) -> Self {
        self.max_response_bytes = max_response_bytes.max(1);
        self
    }

    pub fn policy(&self) -> &NetworkPolicy {
        &self.policy
    }

    pub fn request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
    ) -> Result<HttpResponse, AiError> {
        self.request_with_timeout(method, url, headers, body, None)
    }

    pub fn request_with_timeout(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        requested_timeout: Option<Duration>,
    ) -> Result<HttpResponse, AiError> {
        let (parsed, timeout) =
            self.prepare_request(method, url, headers, body, requested_timeout)?;
        match parsed.scheme {
            UrlScheme::Http => self.send_loopback(&parsed, method, headers, body, timeout),
            UrlScheme::Https => self.send_curl(&parsed, url, method, headers, body, timeout),
        }
    }

    /// Streams a response, calling `on_start` once before the first body byte
    /// and `on_chunk` for each decoded body fragment.
    pub fn stream_request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        requested_timeout: Option<Duration>,
        handlers: &mut StreamHandlers<'_>,
    ) -> Result<(), AiError> {
        let (parsed, timeout) =
            self.prepare_request(method, url, headers, body, requested_timeout)?;
        match parsed.scheme {
            UrlScheme::Http => {
                self.stream_loopback(&parsed, method, headers, body, timeout, handlers)
            }
            UrlScheme::Https => self.stream_curl(&parsed, method, headers, body, timeout, handlers),
        }
    }

    fn prepare_request(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        requested_timeout: Option<Duration>,
    ) -> Result<(ParsedUrl, Duration), AiError> {
        if !matches!(method, "GET" | "POST") {
            return Err(AiError::new(
                AI_E_CONFIG,
                "only GET and POST requests are supported",
            ));
        }
        if headers.len() > MAX_HEADERS {
            return Err(AiError::new(AI_E_CONFIG, "too many request headers"));
        }
        for (name, value) in headers {
            validate_header(name, value)?;
        }
        if body.is_some_and(|body| body.len() > MAX_REQUEST_BYTES) {
            return Err(AiError::new(
                AI_E_CONFIG,
                format!("request body exceeds the {MAX_REQUEST_BYTES} byte limit"),
            ));
        }
        if method == "GET" && body.is_some_and(|body| !body.is_empty()) {
            return Err(AiError::new(
                AI_E_CONFIG,
                "GET requests must not have a body",
            ));
        }
        let parsed = parse_url(url)?;
        self.policy.check(&parsed)?;
        // A per-request timeout may shorten the configured limit, never extend
        // it. Without the cap a caller could request up to an hour and hold a
        // connection open far past the transport's global deadline.
        let timeout = requested_timeout
            .map(|timeout| timeout.clamp(Duration::from_millis(1), self.timeout))
            .unwrap_or(self.timeout);
        Ok((parsed, timeout))
    }

    fn send_loopback(
        &self,
        parsed: &ParsedUrl,
        method: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        timeout: Duration,
    ) -> Result<HttpResponse, AiError> {
        let deadline = Instant::now() + timeout;
        let mut stream = self.connect_loopback(parsed, deadline)?;
        let _ = stream.set_write_timeout(Some(timeout));
        write_loopback_request(&mut stream, parsed, method, headers, body)?;
        read_response(&mut stream, deadline, self.max_response_bytes)
    }

    fn stream_loopback(
        &self,
        parsed: &ParsedUrl,
        method: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        timeout: Duration,
        handlers: &mut StreamHandlers<'_>,
    ) -> Result<(), AiError> {
        let deadline = Instant::now() + timeout;
        let mut stream = self.connect_loopback(parsed, deadline)?;
        let _ = stream.set_write_timeout(Some(timeout));
        write_loopback_request(&mut stream, parsed, method, headers, body)?;
        let (rest, status, response_headers) = read_headers(&mut stream, deadline)?;
        (handlers.on_start)(status, &response_headers)?;
        let mut response_body =
            StreamBody::from_headers(&response_headers, self.max_response_bytes)?;
        if !rest.is_empty() {
            response_body.push(&rest, handlers.on_chunk)?;
        }
        while !response_body.is_done() {
            let mut buffer = [0_u8; 8192];
            let count = read_some(&mut stream, &mut buffer, deadline)?;
            if count == 0 {
                response_body.end_of_stream()?;
                break;
            }
            response_body.push(&buffer[..count], handlers.on_chunk)?;
        }
        response_body.finish()
    }

    fn connect_loopback(
        &self,
        parsed: &ParsedUrl,
        deadline: Instant,
    ) -> Result<TcpStream, AiError> {
        let resolved = (parsed.host.as_str(), parsed.port)
            .to_socket_addrs()
            .map_err(|error| {
                AiError::new(
                    AI_E_CONNECT,
                    format!("cannot resolve `{}`: {error}", parsed.host),
                )
            })?
            .collect::<Vec<_>>();
        if resolved.is_empty() {
            return Err(AiError::new(
                AI_E_CONNECT,
                format!("no address found for `{}`", parsed.host),
            ));
        }
        // `is_loopback` is a host-string check. A poisoned or unusual resolver
        // could map `localhost` to a remote address, which would send plaintext
        // HTTP past the network policy. Only connect to addresses that are
        // actually loopback.
        let addresses = loopback_only_addresses(&parsed.host, resolved)?;
        let mut last_error = None;
        let mut stream = None;
        for address in addresses {
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                break;
            }
            match TcpStream::connect_timeout(&address, remaining.min(Duration::from_secs(10))) {
                Ok(connected) => {
                    stream = Some(connected);
                    break;
                }
                Err(error) => last_error = Some(error),
            }
        }
        stream.ok_or_else(|| {
            let detail = last_error
                .map(|error| error.to_string())
                .unwrap_or_else(|| "connection deadline exceeded".to_string());
            AiError::new(
                AI_E_CONNECT,
                format!("cannot connect to {}: {detail}", parsed.host_header()),
            )
        })
    }

    fn send_curl(
        &self,
        parsed: &ParsedUrl,
        url: &str,
        method: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        timeout: Duration,
    ) -> Result<HttpResponse, AiError> {
        let (stderr_path, stderr_file) = unique_temp_file()?;
        let seconds = timeout.as_secs().clamp(1, 3600).to_string();
        let connect_seconds = connect_timeout_arg(self.connect_timeout, timeout);
        let mut command = base_curl_command(method, &seconds, &connect_seconds);
        command.arg("--write-out").arg("\n%{http_code}");
        if !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("accept"))
        {
            command.arg("--header").arg("Accept: application/json");
        }
        for (name, value) in headers {
            command.arg("--header").arg(format!("{name}: {value}"));
        }
        if body.is_some() {
            command.arg("--data-binary").arg("@-");
        }
        command
            .arg(url)
            .stdin(if body.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr_file));

        let mut child = command.spawn().map_err(|error| {
            let _ = fs::remove_file(&stderr_path);
            if error.kind() == std::io::ErrorKind::NotFound {
                AiError::new(
                    AI_E_CONNECT,
                    "HTTPS requires the system `curl` binary; install curl or use a loopback HTTP endpoint",
                )
            } else {
                AiError::new(AI_E_CONNECT, format!("cannot start curl: {error}"))
            }
        })?;
        if let Some(body) = body {
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| AiError::new(AI_E_CONNECT, "cannot open curl stdin"))?;
            stdin.write_all(body.as_bytes()).map_err(|error| {
                AiError::new(AI_E_CONNECT, format!("cannot write request body: {error}"))
            })?;
        }
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| AiError::new(AI_E_CONNECT, "cannot read curl stdout"))?;
        let mut output = Vec::new();
        let max_output = self
            .max_response_bytes
            .saturating_add(MAX_HEADER_BYTES)
            .saturating_add(128);
        let read_limit = max_output.saturating_add(1) as u64;
        let read_result = stdout.take(read_limit).read_to_end(&mut output);
        if read_result.is_err() || output.len() > max_output {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&stderr_path);
            return Err(AiError::new(
                AI_E_RESPONSE_TOO_LARGE,
                format!(
                    "response exceeds the {} byte limit",
                    self.max_response_bytes
                ),
            ));
        }
        let status = child.wait().map_err(|error| {
            AiError::new(AI_E_CONNECT, format!("cannot wait for curl: {error}"))
        })?;
        let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
        let _ = fs::remove_file(&stderr_path);
        if !status.success() {
            return Err(curl_failure(&parsed.host_header(), status.code(), &stderr));
        }
        let text = String::from_utf8(output)
            .map_err(|_| AiError::new(AI_E_PROVIDER, "HTTPS response is not valid UTF-8"))?;
        let split = text.rfind('\n').ok_or_else(|| {
            AiError::new(
                AI_E_PROVIDER,
                "curl response did not include an HTTP status",
            )
        })?;
        let (response, status_text) = text.split_at(split);
        let wire_status = status_text
            .trim()
            .parse::<u16>()
            .map_err(|_| AiError::new(AI_E_PROVIDER, "curl returned an invalid HTTP status"))?;
        let (status, headers, body) =
            parse_curl_response(response.as_bytes(), self.max_response_bytes)?;
        if status != wire_status {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!(
                    "curl reported HTTP status {wire_status} but the response headers reported {status}"
                ),
            ));
        }
        Ok(HttpResponse {
            status,
            headers,
            body,
        })
    }

    fn stream_curl(
        &self,
        parsed: &ParsedUrl,
        method: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        timeout: Duration,
        handlers: &mut StreamHandlers<'_>,
    ) -> Result<(), AiError> {
        let url = format!("https://{}{}", parsed.host_header(), parsed.path);
        let (stderr_path, stderr_file) = unique_temp_file()?;
        let seconds = timeout.as_secs().clamp(1, 3600).to_string();
        let connect_seconds = connect_timeout_arg(self.connect_timeout, timeout);
        let mut command = base_curl_command(method, &seconds, &connect_seconds);
        command.arg("--no-buffer");
        if !headers
            .iter()
            .any(|(name, _)| name.eq_ignore_ascii_case("accept"))
        {
            command.arg("--header").arg("Accept: application/json");
        }
        for (name, value) in headers {
            command.arg("--header").arg(format!("{name}: {value}"));
        }
        if body.is_some() {
            command.arg("--data-binary").arg("@-");
        }
        command
            .arg(url)
            .stdin(if body.is_some() {
                Stdio::piped()
            } else {
                Stdio::null()
            })
            .stdout(Stdio::piped())
            .stderr(Stdio::from(stderr_file));

        let mut child = command.spawn().map_err(|error| {
            let _ = fs::remove_file(&stderr_path);
            if error.kind() == std::io::ErrorKind::NotFound {
                AiError::new(
                    AI_E_CONNECT,
                    "HTTPS requires the system `curl` binary; install curl or use a loopback HTTP endpoint",
                )
            } else {
                AiError::new(AI_E_CONNECT, format!("cannot start curl: {error}"))
            }
        })?;
        if let Some(body) = body {
            let mut stdin = child
                .stdin
                .take()
                .ok_or_else(|| AiError::new(AI_E_CONNECT, "cannot open curl stdin"))?;
            stdin.write_all(body.as_bytes()).map_err(|error| {
                AiError::new(AI_E_CONNECT, format!("cannot write request body: {error}"))
            })?;
        }
        let mut stdout = child
            .stdout
            .take()
            .ok_or_else(|| AiError::new(AI_E_CONNECT, "cannot read curl stdout"))?;
        let stream_result = (|| {
            let mut header_bytes = Vec::new();
            let mut header_bytes_total = 0usize;
            let mut started = false;
            let mut received = 0_usize;
            loop {
                let mut buffer = [0_u8; 8192];
                let count = stdout.read(&mut buffer).map_err(|error| {
                    AiError::new(AI_E_CONNECT, format!("failed to read curl output: {error}"))
                })?;
                if count == 0 {
                    break;
                }
                if !started {
                    header_bytes.extend_from_slice(&buffer[..count]);
                    if header_bytes.len() > MAX_HEADER_BYTES + 4 {
                        return Err(AiError::new(
                            AI_E_RESPONSE_TOO_LARGE,
                            format!("response headers exceed the {MAX_HEADER_BYTES} byte limit"),
                        ));
                    }
                    if let Some((rest, status, response_headers)) =
                        take_final_response_head(&mut header_bytes, &mut header_bytes_total)?
                    {
                        (handlers.on_start)(status, &response_headers)?;
                        started = true;
                        emit_body(
                            &rest,
                            &mut received,
                            self.max_response_bytes,
                            handlers.on_chunk,
                        )?;
                        header_bytes.clear();
                    }
                } else {
                    emit_body(
                        &buffer[..count],
                        &mut received,
                        self.max_response_bytes,
                        handlers.on_chunk,
                    )?;
                }
            }
            if !started {
                return Err(AiError::new(
                    AI_E_PROVIDER,
                    "curl response did not include HTTP headers",
                ));
            }
            Ok(())
        })();
        if let Err(error) = stream_result {
            let _ = child.kill();
            let _ = child.wait();
            let _ = fs::remove_file(&stderr_path);
            return Err(error);
        }
        let status = child.wait().map_err(|error| {
            AiError::new(AI_E_CONNECT, format!("cannot wait for curl: {error}"))
        })?;
        let stderr = fs::read_to_string(&stderr_path).unwrap_or_default();
        let _ = fs::remove_file(&stderr_path);
        if !status.success() {
            return Err(curl_failure(&parsed.host_header(), status.code(), &stderr));
        }
        Ok(())
    }
}

impl Transport for HttpTransport {
    fn execute(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
    ) -> Result<HttpResponse, AiError> {
        self.request(method, url, headers, body)
    }

    fn execute_with_timeout(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        timeout: Option<Duration>,
    ) -> Result<HttpResponse, AiError> {
        self.request_with_timeout(method, url, headers, body, timeout)
    }

    fn stream(
        &self,
        method: &str,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
        timeout: Option<Duration>,
        handlers: &mut StreamHandlers<'_>,
    ) -> Result<(), AiError> {
        self.stream_request(method, url, headers, body, timeout, handlers)
    }
}

/// Formats the `--connect-timeout` argument for one request. The connect
/// phase never outlives the request's total timeout, so a configured connect
/// timeout is capped by `timeout`; whole-second granularity matches
/// `--max-time`.
fn connect_timeout_arg(connect_timeout: Duration, timeout: Duration) -> String {
    connect_timeout
        .min(timeout)
        .as_secs()
        .clamp(1, 3600)
        .to_string()
}

/// Builds the common HTTPS `curl` invocation.
///
/// `--disable` is deliberately the first argument. Without it, curl reads a
/// user or environment `curlrc`, which could inject options such as a proxy,
/// an output file, or `--insecure` into a request that carries an API key.
fn base_curl_command(method: &str, seconds: &str, connect_seconds: &str) -> Command {
    let mut command = Command::new("curl");
    command
        .arg("--disable")
        .arg("--silent")
        .arg("--show-error")
        .arg("--include")
        .arg("--proto")
        .arg("=https")
        .arg("--proto-redir")
        .arg("=https")
        .arg("--max-redirs")
        .arg("0")
        .arg("--max-time")
        .arg(seconds)
        .arg("--connect-timeout")
        .arg(connect_seconds)
        .arg("--request")
        .arg(method)
        .arg("--header")
        .arg("Expect:");
    command
}

fn curl_failure(host: &str, code: Option<i32>, stderr: &str) -> AiError {
    let message = format!(
        "curl failed for {host}: {}",
        redact::sanitize(stderr, &[], 512)
    );
    if code == Some(28) {
        AiError::retryable(AI_E_TIMEOUT, message)
    } else {
        AiError::new(AI_E_CONNECT, message)
    }
}

fn validate_header(name: &str, value: &str) -> Result<(), AiError> {
    if name.is_empty()
        || !name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
    {
        return Err(AiError::new(AI_E_CONFIG, "invalid HTTP header name"));
    }
    if matches!(
        name.to_ascii_lowercase().as_str(),
        "host" | "content-length" | "connection" | "transfer-encoding"
    ) {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!("header `{name}` is managed by the transport"),
        ));
    }
    if value.contains('\r') || value.contains('\n') || value.len() > 4096 {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!("invalid value for header `{name}`"),
        ));
    }
    // HTTP field values are visible ASCII, obs-text, and horizontal tab.
    // Reject other control bytes so a NUL or escape sequence cannot reach a
    // server or the `curl` argument list.
    if value
        .bytes()
        .any(|byte| (byte < 0x20 && byte != b'\t') || byte == 0x7f)
    {
        return Err(AiError::new(
            AI_E_CONFIG,
            format!("header `{name}` contains a control character"),
        ));
    }
    Ok(())
}

fn write_loopback_request(
    stream: &mut TcpStream,
    parsed: &ParsedUrl,
    method: &str,
    headers: &[(String, String)],
    body: Option<&str>,
) -> Result<(), AiError> {
    let has_accept = headers
        .iter()
        .any(|(name, _)| name.eq_ignore_ascii_case("accept"));
    let mut request = format!(
        "{method} {} HTTP/1.1\r\nHost: {}\r\nConnection: close\r\nUser-Agent: vantyx-ai/0.1\r\n",
        parsed.path,
        parsed.host_header()
    );
    if !has_accept {
        request.push_str("Accept: application/json\r\n");
    }
    let mut has_content_type = false;
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("content-type") {
            has_content_type = true;
        }
        request.push_str(name);
        request.push_str(": ");
        request.push_str(value);
        request.push_str("\r\n");
    }
    if let Some(body) = body {
        if !has_content_type {
            request.push_str("Content-Type: application/json\r\n");
        }
        request.push_str(&format!("Content-Length: {}\r\n", body.len()));
    }
    request.push_str("\r\n");
    if let Some(body) = body {
        request.push_str(body);
    }
    stream
        .write_all(request.as_bytes())
        .map_err(|error| AiError::new(AI_E_CONNECT, format!("failed to send request: {error}")))?;
    stream
        .flush()
        .map_err(|error| AiError::new(AI_E_CONNECT, format!("failed to flush request: {error}")))
}

fn emit_body(
    bytes: &[u8],
    received: &mut usize,
    limit: usize,
    on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), AiError>,
) -> Result<(), AiError> {
    if bytes.is_empty() {
        return Ok(());
    }
    if received.saturating_add(bytes.len()) > limit {
        return Err(AiError::new(
            AI_E_RESPONSE_TOO_LARGE,
            format!("response exceeds the {limit} byte limit"),
        ));
    }
    *received += bytes.len();
    on_chunk(bytes)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BodyFraming {
    Chunked,
    Length(usize),
    Close,
}

/// Determines response body framing from the headers.
///
/// Ambiguous framing is rejected instead of guessed: a response that carries
/// both `Transfer-Encoding` and `Content-Length`, conflicting
/// `Content-Length` values, or a transfer coding other than plain `chunked`
/// is a protocol error. The buffered and streaming readers share this
/// function so they cannot disagree about where a body ends.
fn response_framing(headers: &[(String, String)], limit: usize) -> Result<BodyFraming, AiError> {
    let mut transfer_codings: Vec<String> = Vec::new();
    let mut content_lengths: Vec<&str> = Vec::new();
    for (name, value) in headers {
        if name.eq_ignore_ascii_case("transfer-encoding") {
            for coding in value.split(',') {
                let coding = coding.trim();
                if !coding.is_empty() {
                    transfer_codings.push(coding.to_ascii_lowercase());
                }
            }
        } else if name.eq_ignore_ascii_case("content-length") {
            content_lengths.push(value.trim());
        }
    }
    if !transfer_codings.is_empty() {
        if !content_lengths.is_empty() {
            return Err(AiError::new(
                AI_E_PROVIDER,
                "response has both Transfer-Encoding and Content-Length; refusing ambiguous framing",
            ));
        }
        if transfer_codings.len() != 1 || transfer_codings[0] != "chunked" {
            return Err(AiError::new(
                AI_E_PROVIDER,
                format!(
                    "unsupported Transfer-Encoding `{}`; only chunked is supported",
                    transfer_codings.join(", ")
                ),
            ));
        }
        return Ok(BodyFraming::Chunked);
    }
    let Some(first) = content_lengths.first().copied() else {
        return Ok(BodyFraming::Close);
    };
    if first.is_empty() || !first.bytes().all(|byte| byte.is_ascii_digit()) {
        return Err(AiError::new(
            AI_E_PROVIDER,
            "invalid Content-Length in response",
        ));
    }
    let length = first
        .parse::<usize>()
        .map_err(|_| AiError::new(AI_E_PROVIDER, "invalid Content-Length in response"))?;
    if content_lengths.iter().any(|value| *value != first) {
        return Err(AiError::new(
            AI_E_PROVIDER,
            "response has conflicting Content-Length values",
        ));
    }
    if length > limit {
        return Err(AiError::new(
            AI_E_RESPONSE_TOO_LARGE,
            format!("response of {length} bytes exceeds the {limit} byte limit"),
        ));
    }
    Ok(BodyFraming::Length(length))
}

fn read_response(
    stream: &mut TcpStream,
    deadline: Instant,
    max_response_bytes: usize,
) -> Result<HttpResponse, AiError> {
    let (rest, status, headers) = read_headers(stream, deadline)?;
    let body = match response_framing(&headers, max_response_bytes)? {
        BodyFraming::Chunked => {
            let mut encoded = rest;
            read_to_end_bounded(
                stream,
                &mut encoded,
                max_response_bytes.saturating_add(64 * 1024),
                deadline,
            )?;
            decode_chunked(&encoded, max_response_bytes)?
        }
        BodyFraming::Length(length) => {
            let mut body = rest;
            while body.len() < length {
                let mut buffer = [0_u8; 8192];
                let count = read_some(stream, &mut buffer, deadline)?;
                if count == 0 {
                    return Err(AiError::new(
                        AI_E_CONNECT,
                        "connection closed before the response body was complete",
                    ));
                }
                body.extend_from_slice(&buffer[..count]);
            }
            body.truncate(length);
            body
        }
        BodyFraming::Close => {
            let mut body = rest;
            read_to_end_bounded(stream, &mut body, max_response_bytes, deadline)?;
            body
        }
    };
    let body = String::from_utf8(body)
        .map_err(|_| AiError::new(AI_E_PROVIDER, "HTTP response body is not valid UTF-8"))?;
    Ok(HttpResponse {
        status,
        headers,
        body,
    })
}

type ResponseHead = (Vec<u8>, u16, Vec<(String, String)>);

/// Status, headers, and UTF-8 body parsed from a complete HTTP response.
type ParsedCurlResponse = (u16, Vec<(String, String)>, String);

fn parse_response_head(data: &[u8]) -> Result<Option<ResponseHead>, AiError> {
    let Some(position) = data.windows(4).position(|window| window == b"\r\n\r\n") else {
        return Ok(None);
    };
    let header_text = std::str::from_utf8(&data[..position])
        .map_err(|_| AiError::new(AI_E_PROVIDER, "HTTP response headers are not valid UTF-8"))?;
    let mut lines = header_text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| AiError::new(AI_E_PROVIDER, "HTTP response is missing a status line"))?;
    let mut parts = status_line.split_whitespace();
    let version = parts.next().unwrap_or_default();
    if !version.starts_with("HTTP/") {
        return Err(AiError::new(
            AI_E_PROVIDER,
            "invalid HTTP response status line",
        ));
    }
    let status = parts
        .next()
        .and_then(|code| code.parse::<u16>().ok())
        .filter(|status| (100..=999).contains(status))
        .ok_or_else(|| AiError::new(AI_E_PROVIDER, "invalid HTTP status code"))?;
    let mut headers = Vec::new();
    for line in lines {
        if line.is_empty() {
            continue;
        }
        let (name, value) = line
            .split_once(':')
            .ok_or_else(|| AiError::new(AI_E_PROVIDER, "malformed HTTP response header"))?;
        headers.push((name.trim().to_string(), value.trim().to_string()));
    }
    Ok(Some((data[position + 4..].to_vec(), status, headers)))
}

/// Returns true when a header block is curl's proxy `200 Connection
/// established` preamble rather than an origin response.
fn is_connect_tunnel(block: &[u8]) -> bool {
    let line_end = block
        .windows(2)
        .position(|window| window == b"\r\n")
        .unwrap_or(block.len());
    std::str::from_utf8(&block[..line_end])
        .is_ok_and(|line| line.to_ascii_lowercase().contains("connection established"))
}

/// Consumes complete interim 1xx and proxy CONNECT header blocks from
/// `buffer` and returns the final response head once it is complete. Every
/// consumed header byte, including skipped blocks, counts toward
/// `header_bytes` so a stream of interim responses cannot bypass the cap.
fn take_final_response_head(
    buffer: &mut Vec<u8>,
    header_bytes: &mut usize,
) -> Result<Option<ResponseHead>, AiError> {
    loop {
        let Some((rest, status, headers)) = parse_response_head(buffer)? else {
            return Ok(None);
        };
        *header_bytes = header_bytes.saturating_add(buffer.len() - rest.len());
        if *header_bytes > MAX_HEADER_BYTES {
            return Err(AiError::new(
                AI_E_RESPONSE_TOO_LARGE,
                format!("response headers exceed the {MAX_HEADER_BYTES} byte limit"),
            ));
        }
        if (100..200).contains(&status) || (status == 200 && is_connect_tunnel(buffer)) {
            *buffer = rest;
            continue;
        }
        return Ok(Some((rest, status, headers)));
    }
}

/// Parses the output of `curl --include` after the trailing `--write-out`
/// status has been removed. The response starts with one or more HTTP header
/// blocks; interim 1xx responses are skipped.
fn parse_curl_response(
    response: &[u8],
    max_response_bytes: usize,
) -> Result<ParsedCurlResponse, AiError> {
    let mut remaining = response.to_vec();
    let mut header_bytes = 0usize;
    let (body, status, headers) = take_final_response_head(&mut remaining, &mut header_bytes)?
        .ok_or_else(|| AiError::new(AI_E_PROVIDER, "curl response did not include HTTP headers"))?;
    if body.len() > max_response_bytes {
        return Err(AiError::new(
            AI_E_RESPONSE_TOO_LARGE,
            format!("response exceeds the {max_response_bytes} byte limit"),
        ));
    }
    let body = String::from_utf8(body)
        .map_err(|_| AiError::new(AI_E_PROVIDER, "HTTPS response is not valid UTF-8"))?;
    Ok((status, headers, body))
}

fn read_headers(stream: &mut TcpStream, deadline: Instant) -> Result<ResponseHead, AiError> {
    let mut data = Vec::new();
    let mut header_bytes = 0usize;
    loop {
        if let Some(head) = parse_response_head(&data)? {
            header_bytes = header_bytes.saturating_add(data.len() - head.0.len());
            if header_bytes > MAX_HEADER_BYTES {
                return Err(AiError::new(
                    AI_E_RESPONSE_TOO_LARGE,
                    format!("response headers exceed the {MAX_HEADER_BYTES} byte limit"),
                ));
            }
            if (100..200).contains(&head.1) {
                data = head.0;
                continue;
            }
            return Ok(head);
        }
        if data.len() > MAX_HEADER_BYTES {
            return Err(AiError::new(
                AI_E_RESPONSE_TOO_LARGE,
                format!("response headers exceed the {MAX_HEADER_BYTES} byte limit"),
            ));
        }
        let mut buffer = [0_u8; 8192];
        let count = read_some(stream, &mut buffer, deadline)?;
        if count == 0 {
            return Err(AiError::new(
                AI_E_CONNECT,
                "connection closed before the response headers were complete",
            ));
        }
        data.extend_from_slice(&buffer[..count]);
    }
}

struct StreamBody {
    state: StreamState,
    received: usize,
    limit: usize,
}

enum StreamState {
    Length(usize),
    Close,
    ChunkSize(Vec<u8>),
    ChunkData(usize),
    ChunkCrlf(usize),
    ChunkTrailer(Vec<u8>),
    Done,
}

impl StreamBody {
    fn from_headers(headers: &[(String, String)], limit: usize) -> Result<Self, AiError> {
        let state = match response_framing(headers, limit)? {
            BodyFraming::Chunked => StreamState::ChunkSize(Vec::new()),
            BodyFraming::Length(0) => StreamState::Done,
            BodyFraming::Length(length) => StreamState::Length(length),
            BodyFraming::Close => StreamState::Close,
        };
        Ok(Self {
            state,
            received: 0,
            limit,
        })
    }

    fn is_done(&self) -> bool {
        matches!(self.state, StreamState::Done)
    }

    fn push(
        &mut self,
        bytes: &[u8],
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), AiError>,
    ) -> Result<(), AiError> {
        let state = std::mem::replace(&mut self.state, StreamState::Done);
        match self.push_state(state, bytes, on_chunk) {
            Ok(state) => {
                self.state = state;
                Ok(())
            }
            Err(error) => Err(error),
        }
    }

    fn push_state(
        &mut self,
        mut state: StreamState,
        mut bytes: &[u8],
        on_chunk: &mut dyn FnMut(&[u8]) -> Result<(), AiError>,
    ) -> Result<StreamState, AiError> {
        while !bytes.is_empty() {
            match state {
                StreamState::Done => break,
                StreamState::Close => {
                    emit_body(bytes, &mut self.received, self.limit, on_chunk)?;
                    bytes = &[];
                }
                StreamState::Length(mut remaining) => {
                    let take = remaining.min(bytes.len());
                    emit_body(&bytes[..take], &mut self.received, self.limit, on_chunk)?;
                    remaining -= take;
                    bytes = &bytes[take..];
                    state = if remaining == 0 {
                        StreamState::Done
                    } else {
                        StreamState::Length(remaining)
                    };
                }
                StreamState::ChunkSize(mut line) => {
                    let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') else {
                        line.extend_from_slice(bytes);
                        if line.len() > MAX_CHUNK_LINE_BYTES {
                            return Err(AiError::new(AI_E_PROVIDER, "chunk-size line is too long"));
                        }
                        return Ok(StreamState::ChunkSize(line));
                    };
                    line.extend_from_slice(&bytes[..newline]);
                    if line.last() == Some(&b'\r') {
                        line.pop();
                    }
                    let size_text = std::str::from_utf8(&line)
                        .map_err(|_| AiError::new(AI_E_PROVIDER, "malformed chunk size"))?;
                    let size_text = size_text.split(';').next().unwrap_or_default().trim();
                    if size_text.is_empty()
                        || !size_text.bytes().all(|byte| byte.is_ascii_hexdigit())
                    {
                        return Err(AiError::new(AI_E_PROVIDER, "malformed chunk size"));
                    }
                    let size = usize::from_str_radix(size_text, 16)
                        .map_err(|_| AiError::new(AI_E_PROVIDER, "malformed chunk size"))?;
                    bytes = &bytes[newline + 1..];
                    state = if size == 0 {
                        StreamState::ChunkTrailer(Vec::new())
                    } else {
                        StreamState::ChunkData(size)
                    };
                }
                StreamState::ChunkData(mut remaining) => {
                    let take = remaining.min(bytes.len());
                    emit_body(&bytes[..take], &mut self.received, self.limit, on_chunk)?;
                    remaining -= take;
                    bytes = &bytes[take..];
                    state = if remaining == 0 {
                        StreamState::ChunkCrlf(0)
                    } else {
                        StreamState::ChunkData(remaining)
                    };
                }
                StreamState::ChunkCrlf(expect) => {
                    let expected = if expect == 0 { b'\r' } else { b'\n' };
                    if bytes[0] != expected {
                        return Err(AiError::new(AI_E_PROVIDER, "malformed chunk terminator"));
                    }
                    bytes = &bytes[1..];
                    state = if expect == 0 {
                        StreamState::ChunkCrlf(1)
                    } else {
                        StreamState::ChunkSize(Vec::new())
                    };
                }
                StreamState::ChunkTrailer(mut line) => {
                    let Some(newline) = bytes.iter().position(|byte| *byte == b'\n') else {
                        line.extend_from_slice(bytes);
                        if line.len() > MAX_CHUNK_LINE_BYTES {
                            return Err(AiError::new(
                                AI_E_PROVIDER,
                                "chunk trailer line is too long",
                            ));
                        }
                        return Ok(StreamState::ChunkTrailer(line));
                    };
                    line.extend_from_slice(&bytes[..newline]);
                    if line.last() == Some(&b'\r') {
                        line.pop();
                    }
                    bytes = &bytes[newline + 1..];
                    state = if line.is_empty() {
                        StreamState::Done
                    } else {
                        StreamState::ChunkTrailer(Vec::new())
                    };
                }
            }
        }
        Ok(state)
    }

    fn end_of_stream(&mut self) -> Result<(), AiError> {
        match self.state {
            StreamState::Close | StreamState::Done => {
                self.state = StreamState::Done;
                Ok(())
            }
            _ => Err(AiError::new(
                AI_E_CONNECT,
                "connection closed before the response body was complete",
            )),
        }
    }

    fn finish(&self) -> Result<(), AiError> {
        if self.is_done() {
            Ok(())
        } else {
            Err(AiError::new(
                AI_E_CONNECT,
                "connection closed before the response body was complete",
            ))
        }
    }
}

/// Keeps only loopback addresses from a DNS result. Plaintext HTTP is allowed
/// for loopback only, and that decision must use the addresses actually
/// connected to rather than the host string.
fn loopback_only_addresses(
    host: &str,
    addresses: Vec<SocketAddr>,
) -> Result<Vec<SocketAddr>, AiError> {
    let loopback = addresses
        .into_iter()
        .filter(|address| address.ip().is_loopback())
        .collect::<Vec<_>>();
    if loopback.is_empty() {
        return Err(AiError::new(
            AI_E_NETWORK_DISABLED,
            format!(
                "refusing plaintext HTTP to `{host}`: it resolved only to non-loopback addresses"
            ),
        ));
    }
    Ok(loopback)
}

fn read_some(
    stream: &mut TcpStream,
    buffer: &mut [u8],
    deadline: Instant,
) -> Result<usize, AiError> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    if remaining.is_zero() {
        return Err(AiError::new(AI_E_TIMEOUT, "HTTP request timed out"));
    }
    stream
        .set_read_timeout(Some(remaining.max(Duration::from_millis(1))))
        .map_err(|error| AiError::new(AI_E_CONNECT, format!("cannot set read timeout: {error}")))?;
    match stream.read(buffer) {
        Ok(count) => Ok(count),
        Err(error)
            if matches!(
                error.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Err(AiError::new(AI_E_TIMEOUT, "HTTP request timed out"))
        }
        Err(error) => Err(AiError::new(
            AI_E_CONNECT,
            format!("failed to read response: {error}"),
        )),
    }
}

fn read_to_end_bounded(
    stream: &mut TcpStream,
    output: &mut Vec<u8>,
    limit: usize,
    deadline: Instant,
) -> Result<(), AiError> {
    if output.len() > limit {
        return Err(AiError::new(
            AI_E_RESPONSE_TOO_LARGE,
            format!("response exceeds the {limit} byte limit"),
        ));
    }
    loop {
        let mut buffer = [0_u8; 8192];
        let count = read_some(stream, &mut buffer, deadline)?;
        if count == 0 {
            return Ok(());
        }
        output.extend_from_slice(&buffer[..count]);
        if output.len() > limit {
            return Err(AiError::new(
                AI_E_RESPONSE_TOO_LARGE,
                format!("response exceeds the {limit} byte limit"),
            ));
        }
    }
}

/// Reads one chunk-size or trailer line, accepting CRLF and bare LF like the
/// streaming decoder. Returns the line without its terminator and advances
/// `position` past it. A missing terminator or an overlong line is an error:
/// the caller must not guess where a truncated response ends.
fn next_chunk_line<'a>(
    data: &'a [u8],
    position: &mut usize,
    context: &str,
) -> Result<&'a [u8], AiError> {
    let rest = &data[*position..];
    let Some(newline) = rest.iter().position(|byte| *byte == b'\n') else {
        return Err(AiError::new(
            AI_E_PROVIDER,
            format!("truncated chunked response: missing {context} line terminator"),
        ));
    };
    if newline > MAX_CHUNK_LINE_BYTES {
        return Err(AiError::new(
            AI_E_PROVIDER,
            format!("chunked response {context} line is too long"),
        ));
    }
    let mut line = &rest[..newline];
    if line.last() == Some(&b'\r') {
        line = &line[..line.len() - 1];
    }
    *position += newline + 1;
    Ok(line)
}

fn decode_chunked(data: &[u8], max_response_bytes: usize) -> Result<Vec<u8>, AiError> {
    let mut position = 0;
    let mut output = Vec::new();
    loop {
        let line = next_chunk_line(data, &mut position, "chunk-size")?;
        let line = std::str::from_utf8(line)
            .map_err(|_| AiError::new(AI_E_PROVIDER, "malformed chunk size"))?;
        let size_text = line.split(';').next().unwrap_or_default().trim();
        if size_text.is_empty() || !size_text.bytes().all(|byte| byte.is_ascii_hexdigit()) {
            return Err(AiError::new(AI_E_PROVIDER, "malformed chunk size"));
        }
        let size = usize::from_str_radix(size_text, 16)
            .map_err(|_| AiError::new(AI_E_PROVIDER, "malformed chunk size"))?;
        if size == 0 {
            // The zero chunk is followed by optional trailers and one empty
            // line. Stopping at `0\r\n` would accept a response truncated in
            // the trailer, which the streaming decoder rejects.
            loop {
                let trailer = next_chunk_line(data, &mut position, "chunk trailer")?;
                if trailer.is_empty() {
                    return Ok(output);
                }
            }
        }
        if output.len().saturating_add(size) > max_response_bytes {
            return Err(AiError::new(
                AI_E_RESPONSE_TOO_LARGE,
                format!("response exceeds the {max_response_bytes} byte limit"),
            ));
        }
        let end = position
            .checked_add(size)
            .ok_or_else(|| AiError::new(AI_E_PROVIDER, "chunk size overflow"))?;
        let terminator_end = end
            .checked_add(2)
            .ok_or_else(|| AiError::new(AI_E_PROVIDER, "chunk size overflow"))?;
        if terminator_end > data.len() {
            return Err(AiError::new(AI_E_PROVIDER, "truncated chunked response"));
        }
        output.extend_from_slice(&data[position..end]);
        if &data[end..end + 2] != b"\r\n" {
            return Err(AiError::new(AI_E_PROVIDER, "malformed chunk terminator"));
        }
        position = end + 2;
    }
}

fn unique_temp_file() -> Result<(PathBuf, File), AiError> {
    let stamp = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_nanos())
        .unwrap_or(0);
    for attempt in 0..64 {
        let path = std::env::temp_dir().join(format!(
            "vantyx-ai-curl-{}-{stamp}-{attempt}.log",
            std::process::id()
        ));
        let mut options = OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        match options.open(&path) {
            Ok(file) => return Ok((path, file)),
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => {
                return Err(AiError::new(
                    AI_E_IO,
                    format!("cannot create a temporary file for curl: {error}"),
                ));
            }
        }
    }
    Err(AiError::new(
        AI_E_IO,
        "cannot create a unique temporary file for curl",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;
    use std::thread;

    fn serve_once(response: Vec<u8>) -> (String, thread::JoinHandle<String>) {
        serve_parts(vec![response])
    }

    fn serve_parts(parts: Vec<Vec<u8>>) -> (String, thread::JoinHandle<String>) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let handle = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(2)))
                .unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut content_length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                if let Some(value) = line.to_ascii_lowercase().strip_prefix("content-length:") {
                    content_length = value.trim().parse().unwrap_or(0);
                }
                request.push_str(&line);
            }
            let mut body = vec![0_u8; content_length];
            reader.read_exact(&mut body).unwrap();
            request.push_str(&String::from_utf8_lossy(&body));
            for part in parts {
                stream.write_all(&part).unwrap();
                stream.flush().unwrap();
                thread::sleep(Duration::from_millis(5));
            }
            request
        });
        (format!("http://{address}/v1/chat/completions"), handle)
    }

    #[test]
    fn parses_http_and_https_urls() {
        let url = parse_url("http://127.0.0.1:11434/v1/chat?x=1").unwrap();
        assert_eq!(url.scheme, UrlScheme::Http);
        assert_eq!(url.host, "127.0.0.1");
        assert_eq!(url.port, 11434);
        assert_eq!(url.path, "/v1/chat?x=1");
        assert!(url.is_loopback());
        let url = parse_url("https://api.example.com").unwrap();
        assert_eq!(url.scheme, UrlScheme::Https);
        assert_eq!(url.port, 443);
        assert_eq!(url.path, "/");
    }

    #[test]
    fn rejects_unsafe_urls() {
        assert!(parse_url("ftp://example.com").is_err());
        assert!(parse_url("https://user:pass@example.com").is_err());
        assert!(parse_url("https://example.com/#fragment").is_err());
        assert!(parse_url("https://exa mple.com").is_err());
        assert!(parse_url("https://[::1]:443/").is_ok());
    }

    #[test]
    fn enforces_network_policy() {
        let local = parse_url("http://127.0.0.1:8080").unwrap();
        assert!(NetworkPolicy::local_only().check(&local).is_ok());
        let remote_http = parse_url("http://example.com").unwrap();
        assert_eq!(
            NetworkPolicy::with_network()
                .check(&remote_http)
                .unwrap_err()
                .code,
            AI_E_NETWORK_DISABLED
        );
        let remote_https = parse_url("https://example.com").unwrap();
        assert_eq!(
            NetworkPolicy::local_only()
                .check(&remote_https)
                .unwrap_err()
                .code,
            AI_E_NETWORK_DISABLED
        );
        assert!(
            NetworkPolicy::with_network()
                .with_allowed_host("example.com")
                .check(&remote_https)
                .is_ok()
        );
    }

    #[test]
    fn posts_to_a_loopback_server() {
        let body = r#"{"ok":true}"#;
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let (url, handle) = serve_once(response.into_bytes());
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let response = transport
            .request(
                "POST",
                &url,
                &[("Content-Type".into(), "application/json".into())],
                Some(r#"{"prompt":"hi"}"#),
            )
            .unwrap();
        assert_eq!(response.status, 200);
        assert_eq!(response.body, body);
        let request = handle.join().unwrap();
        assert!(request.contains("POST /v1/chat/completions HTTP/1.1"));
        assert!(request.contains(r#"{"prompt":"hi"}"#));
    }

    #[test]
    fn decodes_chunked_responses() {
        let (url, handle) = serve_once(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n"
                .to_vec(),
        );
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let response = transport.request("GET", &url, &[], None).unwrap();
        assert_eq!(response.body, "hello world");
        handle.join().unwrap();
    }

    #[test]
    fn decodes_chunked_responses_with_trailers() {
        let (url, handle) = serve_once(
            b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n0\r\nX-Checksum: abc\r\n\r\n"
                .to_vec(),
        );
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let response = transport.request("GET", &url, &[], None).unwrap();
        assert_eq!(response.body, "hello");
        handle.join().unwrap();
    }

    #[test]
    fn rejects_a_truncated_chunked_trailer() {
        // The zero chunk promises trailers followed by one empty line. Ending
        // the connection there is a truncated response, not a complete one.
        let (url, handle) =
            serve_once(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n".to_vec());
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let error = transport.request("GET", &url, &[], None).unwrap_err();
        assert_eq!(error.code, AI_E_PROVIDER);
        handle.join().unwrap();
    }

    #[test]
    fn rejects_malformed_chunk_sizes() {
        for encoded in [
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\nzz\r\n"[..],
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n\r\n"[..],
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n+5\r\nhello\r\n0\r\n\r\n"[..],
        ] {
            let (url, handle) = serve_once(encoded.to_vec());
            let transport = HttpTransport::new(NetworkPolicy::local_only());
            let error = transport.request("GET", &url, &[], None).unwrap_err();
            assert_eq!(
                error.code,
                AI_E_PROVIDER,
                "{}",
                String::from_utf8_lossy(encoded)
            );
            handle.join().unwrap();
        }
    }

    #[test]
    fn rejects_ambiguous_response_framing() {
        let cases = [
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nContent-Length: 5\r\n\r\n0\r\n\r\n",
            "HTTP/1.1 200 OK\r\nContent-Length: 5\r\nContent-Length: 6\r\n\r\nhello",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip\r\n\r\n",
            "HTTP/1.1 200 OK\r\nTransfer-Encoding: gzip, chunked\r\n\r\n0\r\n\r\n",
        ];
        for response in cases {
            let (url, handle) = serve_once(response.as_bytes().to_vec());
            let transport = HttpTransport::new(NetworkPolicy::local_only());
            let error = transport.request("GET", &url, &[], None).unwrap_err();
            assert_eq!(error.code, AI_E_PROVIDER, "{response}");
            handle.join().unwrap();
        }
    }

    #[test]
    fn rejects_non_decimal_content_lengths() {
        // Rust's integer parser accepts a leading `+`; HTTP does not. A
        // malformed length must be rejected instead of silently normalized.
        for value in ["+5", "-5", "5x", "0x5"] {
            let headers = vec![("Content-Length".to_string(), value.to_string())];
            let error = response_framing(&headers, 1024).unwrap_err();
            assert_eq!(error.code, AI_E_PROVIDER, "{value}");
            assert!(error.message.contains("Content-Length"), "{value}");
        }
    }

    #[test]
    fn stream_rejects_a_truncated_chunked_trailer() {
        let (url, handle) =
            serve_once(b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n".to_vec());
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let error = collect_stream(&transport, &url, &[], None).unwrap_err();
        assert_eq!(error.code, AI_E_CONNECT);
        handle.join().unwrap();
    }

    #[test]
    fn keeps_only_loopback_addresses() {
        let addresses = vec![
            "192.0.2.10:80".parse().unwrap(),
            "127.0.0.1:80".parse().unwrap(),
            "[::1]:80".parse().unwrap(),
        ];
        let kept = loopback_only_addresses("localhost", addresses).unwrap();
        assert_eq!(
            kept,
            vec![
                "127.0.0.1:80".parse::<SocketAddr>().unwrap(),
                "[::1]:80".parse::<SocketAddr>().unwrap()
            ]
        );
        let error = loopback_only_addresses("localhost", vec!["192.0.2.10:80".parse().unwrap()])
            .unwrap_err();
        assert_eq!(error.code, AI_E_NETWORK_DISABLED);
    }

    #[test]
    fn rejects_oversized_responses() {
        let body = "x".repeat(100);
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let (url, handle) = serve_once(response.into_bytes());
        let transport = HttpTransport::new(NetworkPolicy::local_only()).with_max_response_bytes(10);
        assert_eq!(
            transport.request("GET", &url, &[], None).unwrap_err().code,
            AI_E_RESPONSE_TOO_LARGE
        );
        handle.join().unwrap();
    }

    #[test]
    fn curl_invocations_disable_user_configuration() {
        // `--disable` must be first so a `.curlrc` cannot inject options into a
        // request that carries an API key.
        let command = base_curl_command("POST", "10", "5");
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert_eq!(args.first().map(String::as_str), Some("--disable"));
        assert!(
            args.windows(2).any(|pair| pair == ["--proto", "=https"]),
            "{args:?}"
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--proto-redir", "=https"]),
            "{args:?}"
        );
    }

    #[test]
    fn rejects_header_injection() {
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let error = transport
            .request(
                "GET",
                "http://127.0.0.1:1/",
                &[("X-Test".into(), "a\r\nInjected: yes".into())],
                None,
            )
            .unwrap_err();
        assert_eq!(error.code, AI_E_CONFIG);
    }

    #[test]
    fn rejects_control_characters_in_header_values() {
        // A NUL or escape byte must not reach a server or the curl argument
        // list. Horizontal tab is legal in an HTTP field value.
        assert!(validate_header("X-Test", "a\tb").is_ok());
        for value in ["a\0b", "a\x1bb", "a\x7fb"] {
            let error = validate_header("X-Test", value).unwrap_err();
            assert_eq!(error.code, AI_E_CONFIG, "{value:?}");
            assert!(error.message.contains("control character"));
        }
    }

    #[test]
    fn clamps_transport_timeouts_to_the_hard_ceiling() {
        let transport = HttpTransport::new(NetworkPolicy::local_only())
            .with_timeout(Duration::from_secs(999_999));
        assert_eq!(transport.timeout, MAX_HTTP_TIMEOUT);
        let transport =
            HttpTransport::new(NetworkPolicy::local_only()).with_timeout(Duration::ZERO);
        assert_eq!(transport.timeout, Duration::from_millis(1));
    }

    #[test]
    fn connect_timeout_defaults_to_min_of_total_and_ten_seconds() {
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        assert_eq!(transport.connect_timeout, DEFAULT_CONNECT_TIMEOUT);
        // The default reproduces the historical min(total, 10 s) derivation,
        // including the one-second floor for sub-second totals.
        assert_eq!(
            connect_timeout_arg(transport.connect_timeout, Duration::from_secs(120)),
            "10"
        );
        assert_eq!(
            connect_timeout_arg(transport.connect_timeout, Duration::from_secs(5)),
            "5"
        );
        assert_eq!(
            connect_timeout_arg(transport.connect_timeout, Duration::from_millis(500)),
            "1"
        );
    }

    #[test]
    fn connect_timeout_is_independently_configurable_and_clamped() {
        let transport = HttpTransport::new(NetworkPolicy::local_only())
            .with_connect_timeout(Duration::from_secs(30));
        assert_eq!(transport.connect_timeout, Duration::from_secs(30));
        // A custom connect timeout applies, but never extends past the
        // request's total timeout.
        assert_eq!(
            connect_timeout_arg(transport.connect_timeout, Duration::from_secs(120)),
            "30"
        );
        assert_eq!(
            connect_timeout_arg(transport.connect_timeout, Duration::from_secs(10)),
            "10"
        );
        let clamped = HttpTransport::new(NetworkPolicy::local_only())
            .with_connect_timeout(Duration::from_secs(999_999));
        assert_eq!(clamped.connect_timeout, MAX_CONNECT_TIMEOUT);
        let floored =
            HttpTransport::new(NetworkPolicy::local_only()).with_connect_timeout(Duration::ZERO);
        assert_eq!(floored.connect_timeout, Duration::from_millis(1));
    }

    #[test]
    fn curl_argv_carries_max_time_and_connect_timeout() {
        // No network request is made: the argv is inspected directly.
        let command = base_curl_command(
            "POST",
            "120",
            &connect_timeout_arg(DEFAULT_CONNECT_TIMEOUT, Duration::from_secs(120)),
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            args.windows(2).any(|pair| pair == ["--max-time", "120"]),
            "{args:?}"
        );
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--connect-timeout", "10"]),
            "{args:?}"
        );
        let command = base_curl_command(
            "POST",
            "120",
            &connect_timeout_arg(Duration::from_secs(30), Duration::from_secs(120)),
        );
        let args = command
            .get_args()
            .map(|arg| arg.to_string_lossy().into_owned())
            .collect::<Vec<_>>();
        assert!(
            args.windows(2)
                .any(|pair| pair == ["--connect-timeout", "30"]),
            "{args:?}"
        );
    }

    #[test]
    fn reports_connection_failures() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        drop(listener);
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let error = transport
            .request("GET", &format!("http://{address}/"), &[], None)
            .unwrap_err();
        assert_eq!(error.code, AI_E_CONNECT);
    }

    #[test]
    fn per_request_timeouts_cannot_extend_the_transport_limit() {
        let transport =
            HttpTransport::new(NetworkPolicy::local_only()).with_timeout(Duration::from_secs(2));
        let (_, timeout) = transport
            .prepare_request(
                "GET",
                "http://127.0.0.1:1/",
                &[],
                None,
                Some(Duration::from_secs(3600)),
            )
            .unwrap();
        assert_eq!(timeout, Duration::from_secs(2));

        let (_, timeout) = transport
            .prepare_request(
                "GET",
                "http://127.0.0.1:1/",
                &[],
                None,
                Some(Duration::from_millis(250)),
            )
            .unwrap();
        assert_eq!(timeout, Duration::from_millis(250));

        let (_, timeout) = transport
            .prepare_request(
                "GET",
                "http://127.0.0.1:1/",
                &[],
                None,
                Some(Duration::ZERO),
            )
            .unwrap();
        assert_eq!(timeout, Duration::from_millis(1));
    }

    fn collect_stream(
        transport: &HttpTransport,
        url: &str,
        headers: &[(String, String)],
        body: Option<&str>,
    ) -> Result<(u16, Vec<u8>), AiError> {
        let mut status = 0_u16;
        let mut received = Vec::new();
        let mut on_start = |response_status: u16, _: &[(String, String)]| {
            status = response_status;
            Ok(())
        };
        let mut on_chunk = |chunk: &[u8]| {
            received.extend_from_slice(chunk);
            Ok(())
        };
        let mut handlers = StreamHandlers {
            on_start: &mut on_start,
            on_chunk: &mut on_chunk,
        };
        transport
            .stream_request("POST", url, headers, body, None, &mut handlers)
            .map(|()| (status, received))
    }

    #[test]
    fn streams_content_length_responses() {
        let body = b"data: one\n\ndata: two\n\n";
        let head = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nContent-Length: {}\r\n\r\n",
            body.len()
        );
        let (url, handle) = serve_parts(vec![
            head.into_bytes(),
            body[..9].to_vec(),
            body[9..].to_vec(),
        ]);
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let (status, received) = collect_stream(
            &transport,
            &url,
            &[("Accept".into(), "text/event-stream".into())],
            Some("{}"),
        )
        .unwrap();
        assert_eq!(status, 200);
        assert_eq!(received, body);
        let request = handle.join().unwrap();
        assert!(request.contains("Accept: text/event-stream"));
        assert!(!request.contains("Accept: application/json"));
    }

    #[test]
    fn streams_chunked_responses_across_reads() {
        let response = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        let split = response.len() / 2;
        let (url, handle) =
            serve_parts(vec![response[..split].to_vec(), response[split..].to_vec()]);
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let (status, received) = collect_stream(&transport, &url, &[], None).unwrap();
        assert_eq!(status, 200);
        assert_eq!(received, b"hello world");
        handle.join().unwrap();
    }

    #[test]
    fn streams_error_status_bodies() {
        let body = r#"{"error":{"message":"slow down"}}"#;
        let head = format!(
            "HTTP/1.1 429 Too Many Requests\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let (url, handle) = serve_once(head.into_bytes());
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let (status, received) = collect_stream(&transport, &url, &[], None).unwrap();
        assert_eq!(status, 429);
        assert_eq!(received, body.as_bytes());
        handle.join().unwrap();
    }

    #[test]
    fn stream_rejects_oversized_bodies() {
        let body = "x".repeat(100);
        let response = format!(
            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            body
        );
        let (url, handle) = serve_once(response.into_bytes());
        let transport = HttpTransport::new(NetworkPolicy::local_only()).with_max_response_bytes(10);
        let error = collect_stream(&transport, &url, &[], None).unwrap_err();
        assert_eq!(error.code, AI_E_RESPONSE_TOO_LARGE);
        handle.join().unwrap();
    }

    #[test]
    fn stream_rejects_truncated_bodies() {
        let response = b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\nshort";
        let (url, handle) = serve_once(response.to_vec());
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let error = collect_stream(&transport, &url, &[], None).unwrap_err();
        assert_eq!(error.code, AI_E_CONNECT);
        handle.join().unwrap();
    }

    #[test]
    fn curl_timeout_maps_to_a_retryable_timeout() {
        let error = curl_failure("example.com", Some(28), "curl: (28) Operation timed out");
        assert_eq!(error.code, AI_E_TIMEOUT);
        assert!(error.retryable);
        assert!(error.message.contains("example.com"));
    }

    #[test]
    fn parses_curl_headers_and_preserves_retry_after() {
        let response = b"HTTP/1.1 429 Too Many Requests\r\nRetry-After: 7\r\nContent-Type: application/json\r\n\r\n{\"error\":\"slow down\"}";
        let (status, headers, body) = parse_curl_response(response, 1024).unwrap();
        assert_eq!(status, 429);
        assert_eq!(body, r#"{"error":"slow down"}"#);
        let response = HttpResponse {
            status,
            headers,
            body,
        };
        assert_eq!(response.header("retry-after"), Some("7"));
        assert_eq!(response.header("Retry-After"), Some("7"));
    }

    #[test]
    fn skips_interim_curl_responses() {
        let response =
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok";
        let (status, headers, body) = parse_curl_response(response, 1024).unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, "ok");
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].0, "Content-Length");
    }

    #[test]
    fn skips_proxy_connect_preamble() {
        let response = b"HTTP/1.1 200 Connection established\r\n\r\nHTTP/1.1 429 Too Many Requests\r\nRetry-After: 3\r\n\r\nslow";
        let (status, headers, body) = parse_curl_response(response, 1024).unwrap();
        assert_eq!(status, 429);
        assert_eq!(body, "slow");
        assert!(
            headers
                .iter()
                .any(|(name, value)| name.eq_ignore_ascii_case("retry-after") && value == "3")
        );
    }

    #[test]
    fn take_final_response_head_consumes_interim_blocks_without_more_input() {
        let mut buffer =
            b"HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".to_vec();
        let mut consumed = 0;
        let (rest, status, headers) = take_final_response_head(&mut buffer, &mut consumed)
            .unwrap()
            .unwrap();
        assert_eq!(status, 200);
        assert!(rest.is_empty());
        assert_eq!(headers.len(), 1);
        assert!(consumed > 0);
    }

    #[test]
    fn take_final_response_head_skips_a_proxy_connect_preamble() {
        let mut buffer = b"HTTP/1.1 200 Connection established\r\nProxy-Agent: test\r\n\r\nHTTP/1.1 401 Unauthorized\r\nContent-Type: application/json\r\n\r\n{}".to_vec();
        let mut consumed = 0;
        let (rest, status, headers) = take_final_response_head(&mut buffer, &mut consumed)
            .unwrap()
            .unwrap();
        assert_eq!(status, 401);
        assert_eq!(rest, b"{}");
        assert!(
            headers
                .iter()
                .any(|(name, _)| name.eq_ignore_ascii_case("content-type"))
        );
    }

    #[test]
    fn take_final_response_head_caps_skipped_interim_bytes() {
        let mut buffer = Vec::new();
        for _ in 0..3_000 {
            buffer.extend_from_slice(b"HTTP/1.1 103 Early Hints\r\n\r\n");
        }
        let mut consumed = 0;
        let error = take_final_response_head(&mut buffer, &mut consumed).unwrap_err();
        assert_eq!(error.code, AI_E_RESPONSE_TOO_LARGE);
    }

    #[test]
    fn rejects_complete_response_headers_above_the_limit() {
        let filler = "x".repeat(MAX_HEADER_BYTES);
        let response = format!("HTTP/1.1 200 OK\r\nX-Fill: {filler}\r\nContent-Length: 0\r\n\r\n");
        let (url, handle) = serve_once(response.into_bytes());
        let transport = HttpTransport::new(NetworkPolicy::local_only());
        let error = transport.request("GET", &url, &[], None).unwrap_err();
        assert_eq!(error.code, AI_E_RESPONSE_TOO_LARGE);
        handle.join().unwrap();
    }

    #[test]
    fn rejects_malformed_or_oversized_curl_responses() {
        assert!(parse_curl_response(b"", 1024).is_err());
        assert!(parse_curl_response(b"not http\r\n\r\n", 1024).is_err());
        let response = b"HTTP/1.1 200 OK\r\n\r\n0123456789";
        assert_eq!(
            parse_curl_response(response, 4).unwrap_err().code,
            AI_E_RESPONSE_TOO_LARGE
        );
    }

    #[test]
    fn curl_connect_failure_stays_a_connect_error() {
        let error = curl_failure("example.com", Some(7), "curl: (7) failed to connect");
        assert_eq!(error.code, AI_E_CONNECT);
        assert!(!error.retryable);
    }
}
