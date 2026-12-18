//! The parts of CPython 3.12's `http/client.py` (`HTTPConnection`, `HTTPSConnection`,
//! `HTTPResponse`, `parse_headers`) that `urlopen` reaches for a `GET`, over a std
//! `TcpStream` and rustls. Line numbers are those of `/usr/lib/python3.12/http/client.py`.
//!
//! The socket is read through [`BufferedReader`], which mirrors the `io.BufferedReader` that
//! `sock.makefile("rb")` returns: `readline(limit)`, `read(n)` (up to `n` bytes, blocking
//! until they or the end of the stream arrive) and `read()` (to the end).

use std::io::{self, Read, Write};
use std::net::TcpStream;
use std::sync::{Arc, OnceLock};

use num_bigint::BigInt;
use num_traits::{Signed, ToPrimitive, Zero};

use super::PyException;

/// `_MAXLINE` (L111).
pub(super) const MAXLINE: usize = 65536;
/// `_MAXHEADERS` (L112).
const MAXHEADERS: usize = 100;
/// `io.DEFAULT_BUFFER_SIZE`, the buffer of `sock.makefile("rb")`.
const BUFFER_SIZE: usize = 8192;

/// A connected socket: plain, or wrapped by `SSLContext.wrap_socket`.
pub(super) enum Socket {
    Plain(TcpStream),
    Tls(Box<rustls::StreamOwned<rustls::ClientConnection, TcpStream>>),
}

impl Read for Socket {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Socket::Plain(s) => s.read(buf),
            // `wrap_socket(suppress_ragged_eofs=True)`: a peer that closes the connection
            // without a TLS close_notify ends the stream.
            Socket::Tls(s) => match s.read(buf) {
                Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => Ok(0),
                other => other,
            },
        }
    }
}

impl Write for Socket {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Socket::Plain(s) => s.write(buf),
            Socket::Tls(s) => s.write(buf),
        }
    }
    fn flush(&mut self) -> io::Result<()> {
        match self {
            Socket::Plain(s) => s.flush(),
            Socket::Tls(s) => s.flush(),
        }
    }
}

/// `io.BufferedReader` over a socket, as `sock.makefile("rb")` makes it.
pub(super) struct BufferedReader<R> {
    raw: R,
    buf: Vec<u8>,
    pos: usize,
    len: usize,
}

impl<R: Read> BufferedReader<R> {
    pub(super) fn new(raw: R) -> Self {
        Self {
            raw,
            buf: vec![0; BUFFER_SIZE],
            pos: 0,
            len: 0,
        }
    }

    /// One `recv` into the empty buffer, retried on `EINTR`; 0 at the end of the stream.
    fn fill(&mut self) -> io::Result<usize> {
        self.pos = 0;
        self.len = 0;
        loop {
            match self.raw.read(&mut self.buf) {
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Ok(n) => {
                    self.len = n;
                    return Ok(n);
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// `readline(limit)`: up to `limit` bytes, through the first `\n`.
    pub(super) fn readline(&mut self, limit: usize) -> io::Result<Vec<u8>> {
        let mut line = Vec::new();
        loop {
            let avail = &self.buf[self.pos..self.len];
            let take = avail.len().min(limit - line.len());
            if let Some(i) = avail[..take].iter().position(|&b| b == b'\n') {
                line.extend_from_slice(&avail[..=i]);
                self.pos += i + 1;
                return Ok(line);
            }
            line.extend_from_slice(&avail[..take]);
            self.pos += take;
            if line.len() >= limit || self.fill()? == 0 {
                return Ok(line);
            }
        }
    }

    /// `read(n)`: `n` bytes, or fewer at the end of the stream.
    pub(super) fn read(&mut self, n: usize) -> io::Result<Vec<u8>> {
        let mut out = Vec::new();
        while out.len() < n {
            if self.pos == self.len && self.fill()? == 0 {
                break;
            }
            let take = (self.len - self.pos).min(n - out.len());
            out.extend_from_slice(&self.buf[self.pos..self.pos + take]);
            self.pos += take;
        }
        Ok(out)
    }

    /// `read()`: everything to the end of the stream.
    pub(super) fn read_all(&mut self) -> io::Result<Vec<u8>> {
        let mut out = self.buf[self.pos..self.len].to_vec();
        self.pos = self.len;
        while self.fill()? > 0 {
            out.extend_from_slice(&self.buf[..self.len]);
            self.pos = self.len;
        }
        Ok(out)
    }
}

/// The `OSError` subclass CPython raises for `errno` (`Objects/exceptions.c`, Linux numbers).
pub(super) fn os_error_class(errno: i32) -> &'static str {
    match errno {
        1 | 13 => "PermissionError",
        2 => "FileNotFoundError",
        3 => "ProcessLookupError",
        4 => "InterruptedError",
        10 => "ChildProcessError",
        11 | 114 | 115 => "BlockingIOError",
        17 => "FileExistsError",
        20 => "NotADirectoryError",
        21 => "IsADirectoryError",
        32 | 108 => "BrokenPipeError",
        103 => "ConnectionAbortedError",
        104 => "ConnectionResetError",
        110 => "TimeoutError",
        111 => "ConnectionRefusedError",
        _ => "OSError",
    }
}

/// `str(OSError(errno, strerror))`: `[Errno N] text`, the C library's text.
pub(super) fn errno_text(errno: i32) -> String {
    let text = io::Error::from_raw_os_error(errno).to_string();
    let text = text
        .strip_suffix(&format!(" (os error {errno})"))
        .unwrap_or(&text);
    format!("[Errno {errno}] {text}")
}

/// What CPython raises for an `io::Error` of a socket: the `OSError` of its `errno`, or the
/// `ssl.SSLError` of a TLS failure.
pub(super) fn os_error(e: &io::Error) -> PyException {
    if let Some(code) = e.raw_os_error() {
        return PyException::new(os_error_class(code), errno_text(code));
    }
    if let Some(tls) = e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()) {
        return PyException::new("ssl.SSLError", ssl_error_text(tls, ""));
    }
    if e.kind() == io::ErrorKind::UnexpectedEof {
        return PyException::new("ssl.SSLEOFError", SSL_EOF.to_owned());
    }
    PyException::new("OSError", e.to_string())
}

/// `str(ssl.SSLEOFError)` for a peer that closes the connection during the handshake.
const SSL_EOF: &str =
    "[SSL: UNEXPECTED_EOF_WHILE_READING] EOF occurred in violation of protocol (_ssl.c:1000)";

/// OpenSSL's text (as CPython 3.12's `ssl` module formats it) for a rustls failure.
///
/// PARITY (divergence): `hbreader` opens `https:` URLs with `ssl._create_unverified_context()`,
/// so upstream accepts any certificate. This port verifies certificates, against the bundled
/// Mozilla roots and those of the file `SSL_CERT_FILE` names (OpenSSL's variable), and fails
/// where they do not verify, with the text CPython gives a verifying context.
fn ssl_error_text(e: &rustls::Error, host: &str) -> String {
    use rustls::{AlertDescription as A, CertificateError as C, Error as E, InvalidMessage as M};
    let verify_failed = |why: &str| {
        format!("[SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed: {why} (_ssl.c:1000)")
    };
    match e {
        // OpenSSL reads a reply that is not a TLS record (an HTTP server's, say) as a bad
        // record version.
        E::InvalidMessage(M::InvalidContentType | M::UnknownProtocolVersion) => {
            "[SSL: WRONG_VERSION_NUMBER] wrong version number (_ssl.c:1000)".to_owned()
        }
        E::InvalidCertificate(C::NotValidForName | C::NotValidForNameContext { .. }) => {
            verify_failed(&format!(
                "Hostname mismatch, certificate is not valid for '{host}'."
            ))
        }
        E::InvalidCertificate(C::Expired | C::ExpiredContext { .. }) => {
            verify_failed("certificate has expired")
        }
        E::InvalidCertificate(C::NotValidYet | C::NotValidYetContext { .. }) => {
            verify_failed("certificate is not yet valid")
        }
        E::InvalidCertificate(_) => verify_failed("unable to get local issuer certificate"),
        E::AlertReceived(alert) => {
            let (prefix, name) = match alert {
                A::HandshakeFailure => ("SSLV3", "handshake failure"),
                A::ProtocolVersion => ("TLSV1", "protocol version"),
                A::InternalError => ("TLSV1", "internal error"),
                A::UnrecognisedName => ("TLSV1", "unrecognized name"),
                A::AccessDenied => ("TLSV1", "access denied"),
                A::DecodeError => ("TLSV1", "decode error"),
                _ => ("TLSV1", "alert"),
            };
            let reason = format!("{prefix}_ALERT_{}", name.to_uppercase().replace(' ', "_"));
            format!(
                "[SSL: {reason}] {} alert {name} (_ssl.c:1000)",
                prefix.to_lowercase()
            )
        }
        other => format!("[SSL] {other} (_ssl.c:1000)"),
    }
}

/// The client configuration every `https:` fetch shares: the bundled Mozilla roots and any
/// in the PEM file `SSL_CERT_FILE` names (as OpenSSL's default verify paths read it).
fn tls_config() -> Result<Arc<rustls::ClientConfig>, rustls::Error> {
    static CONFIG: OnceLock<Result<Arc<rustls::ClientConfig>, rustls::Error>> = OnceLock::new();
    CONFIG
        .get_or_init(|| {
            use rustls::pki_types::{CertificateDer, pem::PemObject};
            let mut roots = rustls::RootCertStore {
                roots: webpki_roots::TLS_SERVER_ROOTS.to_vec(),
            };
            if let Some(path) = std::env::var_os("SSL_CERT_FILE")
                && let Ok(certs) = CertificateDer::pem_file_iter(path)
            {
                for cert in certs.flatten() {
                    let _ = roots.add(cert);
                }
            }
            let provider = Arc::new(rustls::crypto::aws_lc_rs::default_provider());
            let config = rustls::ClientConfig::builder_with_provider(provider)
                .with_safe_default_protocol_versions()?
                .with_root_certificates(roots)
                .with_no_client_auth();
            Ok(Arc::new(config))
        })
        .clone()
}

fn is_legal_header_name(name: &[u8]) -> bool {
    let space = |b: u8| matches!(b, b' ' | b'\t' | b'\n' | b'\r' | 0x0B | 0x0C);
    name.first().is_some_and(|&b| b != b':' && !space(b))
        && name[1..]
            .iter()
            .all(|&b| !matches!(b, b':' | b'\r' | b'\n'))
}

/// `_is_illegal_header_value` (L151): `\n(?![ \t])|\r(?![ \t\n])` found.
fn is_illegal_header_value(value: &[u8]) -> bool {
    value.iter().enumerate().any(|(i, &b)| {
        let next = value.get(i + 1).copied();
        (b == b'\n' && !matches!(next, Some(b' ' | b'\t')))
            || (b == b'\r' && !matches!(next, Some(b' ' | b'\t' | b'\n')))
    })
}

/// `_contains_disallowed_url_pchar_re` (L159): `[\x00-\x20\x7f]`.
fn disallowed_url_pchar(s: &str) -> Option<char> {
    s.chars().find(|&c| c <= ' ' || c == '\x7f')
}

/// `repr(bytes)`.
fn py_repr_bytes(b: &[u8]) -> String {
    let quote = if b.contains(&b'\'') && !b.contains(&b'"') {
        '"'
    } else {
        '\''
    };
    let mut out = format!("b{quote}");
    for &c in b {
        match c {
            b'\\' => out.push_str("\\\\"),
            b'\t' => out.push_str("\\t"),
            b'\n' => out.push_str("\\n"),
            b'\r' => out.push_str("\\r"),
            c if char::from(c) == quote => {
                out.push('\\');
                out.push(quote);
            }
            0x20..=0x7E => out.push(char::from(c)),
            c => out.push_str(&format!("\\x{c:02x}")),
        }
    }
    out.push(quote);
    out
}

/// `str.encode(codec)` for ASCII (`limit` 0x80) or ISO-8859-1 (0x100): the
/// `UnicodeEncodeError` for the first run of characters it cannot encode.
pub(super) fn encode_narrow(s: &str, codec: &str, limit: u32) -> Result<Vec<u8>, PyException> {
    let chars: Vec<char> = s.chars().collect();
    if let Some(start) = chars.iter().position(|&c| u32::from(c) >= limit) {
        let end = start
            + chars[start..]
                .iter()
                .take_while(|&&c| u32::from(c) >= limit)
                .count();
        let range = format!("ordinal not in range({limit})");
        let message = if end == start + 1 {
            let cp = u32::from(chars[start]);
            let escaped = if cp <= 0xFF {
                format!("\\x{cp:02x}")
            } else if cp <= 0xFFFF {
                format!("\\u{cp:04x}")
            } else {
                format!("\\U{cp:08x}")
            };
            format!(
                "'{codec}' codec can't encode character '{escaped}' in position {start}: {range}"
            )
        } else {
            format!(
                "'{codec}' codec can't encode characters in position {start}-{}: {range}",
                end - 1
            )
        };
        return Err(PyException::new("UnicodeEncodeError", message));
    }
    Ok(chars.iter().map(|&c| u32::from(c) as u8).collect())
}

/// `host.encode("idna")` (`encodings/idna.py` `Codec.encode`) for an ASCII host: each label
/// but the last must be 1-63 bytes long, the last under 64.
///
/// PARITY (divergence): a non-ASCII host (reachable only through a redirect whose `Location`
/// percent-encodes one) is used as UTF-8, not converted to punycode, and `nameprep`'s
/// `UnicodeError`s are not reproduced.
pub(super) fn idna_encode(host: &str) -> Result<String, PyException> {
    if host.is_empty() || !host.is_ascii() {
        return Ok(host.to_owned());
    }
    let labels: Vec<&str> = host.split('.').collect();
    let (last, init) = labels.split_last().unwrap_or((&"", &[]));
    if init.iter().any(|l| l.is_empty() || l.len() >= 64) {
        return Err(PyException::new("UnicodeError", "label empty or too long"));
    }
    if last.len() >= 64 {
        return Err(PyException::new("UnicodeError", "label too long"));
    }
    Ok(host.to_owned())
}

/// `int(text)` of a `str` in base 10 (`ValueError` → `None`), with its 4300-digit limit.
pub(super) fn py_int(text: &str) -> Option<BigInt> {
    let digits = crate::expr::pystr::int_literal(text)?;
    if digits.trim_start_matches('-').len() > 4300 {
        return None;
    }
    digits.parse().ok()
}

/// `int(line, 16)` of `bytes` (`PyLong_FromString`): `Py_ISSPACE` around, a sign, an optional
/// `0x` prefix (one `_` may follow it) and hex digits with single `_`s between them.
fn py_int_hex(line: &[u8]) -> Option<BigInt> {
    let space = |b: &u8| matches!(b, b' ' | b'\t'..=b'\r');
    let start = line.iter().position(|b| !space(b)).unwrap_or(line.len());
    let end = line
        .iter()
        .rposition(|b| !space(b))
        .map_or(start, |i| i + 1);
    let mut s = &line[start..end.max(start)];
    let negative = s.first() == Some(&b'-');
    if matches!(s.first(), Some(b'+' | b'-')) {
        s = &s[1..];
    }
    if s.len() >= 2 && s[0] == b'0' && matches!(s[1], b'x' | b'X') {
        s = &s[2..];
        if s.first() == Some(&b'_') {
            s = &s[1..];
        }
    }
    let mut digits = Vec::with_capacity(s.len());
    let mut prev_underscore = true;
    for &b in s {
        if b == b'_' {
            if prev_underscore {
                return None;
            }
            prev_underscore = true;
        } else if b.is_ascii_hexdigit() {
            digits.push(b);
            prev_underscore = false;
        } else {
            return None;
        }
    }
    if digits.is_empty() || prev_underscore {
        return None;
    }
    let value = BigInt::parse_bytes(&digits, 16)?;
    Some(if negative { -value } else { value })
}

/// `_read_headers(fp)` (L218-234): the raw header lines through the blank line.
fn read_headers<R: Read>(fp: &mut BufferedReader<R>) -> Result<Vec<Vec<u8>>, PyException> {
    let mut headers = Vec::new();
    loop {
        let line = fp.readline(MAXLINE + 1).map_err(|e| os_error(&e))?;
        if line.len() > MAXLINE {
            return Err(line_too_long("header line"));
        }
        let end = matches!(line.as_slice(), b"\r\n" | b"\n" | b"");
        headers.push(line);
        if headers.len() > MAXHEADERS {
            return Err(PyException::new(
                "http.client.HTTPException",
                format!("got more than {MAXHEADERS} headers"),
            ));
        }
        if end {
            return Ok(headers);
        }
    }
}

/// `LineTooLong(line_type)` (L1566-1569).
fn line_too_long(what: &str) -> PyException {
    PyException::new(
        "http.client.LineTooLong",
        format!("got more than {MAXLINE} bytes when reading {what}"),
    )
}

/// A `bytes` decoded as ISO-8859-1.
pub(super) fn latin1(b: &[u8]) -> String {
    b.iter().map(|&b| char::from(b)).collect()
}

/// `str.split(None, maxsplit)`.
fn split_whitespace(s: &str, maxsplit: usize) -> Vec<&str> {
    let space = crate::expr::pystr::is_py_space;
    let mut parts = Vec::new();
    let mut rest = s.trim_start_matches(space);
    while !rest.is_empty() {
        if parts.len() == maxsplit {
            parts.push(rest);
            break;
        }
        let end = rest.find(space).unwrap_or(rest.len());
        parts.push(&rest[..end]);
        rest = rest[end..].trim_start_matches(space);
    }
    parts
}

/// The headers of a response, as `email.parser.Parser(_class=HTTPMessage).parsestr` reads
/// them (`email/feedparser.py` `_parsegen` and `_parse_headers`, the `compat32` policy's
/// `header_source_parse`): lines split at `\r\n`, `\r` or `\n`; the header block ends at the
/// first line that is neither `name:` (no space or control character in the name), a
/// continuation nor a `From ` line.
pub(super) struct HttpMessage {
    headers: Vec<(String, String)>,
}

impl HttpMessage {
    fn parse(lines: &[Vec<u8>]) -> Self {
        let text = latin1(&lines.concat());
        let mut physical: Vec<&str> = Vec::new();
        let mut rest = text.as_str();
        while !rest.is_empty() {
            let end = match rest.find(['\r', '\n']) {
                Some(i) if rest[i..].starts_with("\r\n") => i + 2,
                Some(i) => i + 1,
                None => rest.len(),
            };
            physical.push(&rest[..end]);
            rest = &rest[end..];
        }
        // `headerRE = r'^(From |[\041-\071\073-\176]*:|[\t ])'`.
        let is_header = |line: &str| {
            line.starts_with("From ")
                || line.starts_with(['\t', ' '])
                || line.find(':').is_some_and(|i| {
                    line[..i]
                        .bytes()
                        .all(|b| (0x21..=0x7E).contains(&b) && b != b':')
                })
        };
        let block: Vec<&str> = physical.into_iter().take_while(|l| is_header(l)).collect();
        let mut headers = Vec::new();
        let mut last: Vec<&str> = Vec::new();
        let store = |last: &mut Vec<&str>, headers: &mut Vec<(String, String)>| {
            if let Some((first, more)) = last.split_first() {
                let (name, value) = first.split_once(':').unwrap_or((first, ""));
                let value = format!("{}{}", value.trim_start_matches([' ', '\t']), more.concat());
                headers.push((
                    name.to_owned(),
                    value.trim_end_matches(['\r', '\n']).to_owned(),
                ));
            }
            last.clear();
        };
        for (lineno, line) in block.iter().enumerate() {
            if line.starts_with([' ', '\t']) {
                if !last.is_empty() {
                    last.push(line);
                }
                continue;
            }
            store(&mut last, &mut headers);
            if line.starts_with("From ") {
                if lineno + 1 == block.len() && lineno != 0 {
                    break;
                }
                continue;
            }
            if line.find(':') == Some(0) {
                continue;
            }
            last.push(line);
        }
        store(&mut last, &mut headers);
        Self { headers }
    }

    /// `Message.get(name)`: the first header so named, case ignored.
    pub(super) fn get(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

/// `IncompleteRead(partial, expected)`'s `str()` (L1533-1545).
fn incomplete_read(partial: usize, expected: Option<&BigInt>) -> PyException {
    let more = expected.map_or(String::new(), |e| format!(", {e} more expected"));
    PyException::new(
        "http.client.IncompleteRead",
        format!("IncompleteRead({partial} bytes read{more})"),
    )
}

fn is_incomplete_read(e: &PyException) -> bool {
    e.class == "http.client.IncompleteRead"
}

/// `HTTPResponse` after `begin()`.
pub(super) struct HttpResponse {
    fp: Option<BufferedReader<Socket>>,
    pub(super) status: i64,
    pub(super) headers: HttpMessage,
    chunked: bool,
    chunk_left: Option<BigInt>,
    length: Option<BigInt>,
}

/// `_read_status()` (L296-327): version, status and reason (as read, line end included).
fn read_status<R: Read>(fp: &mut BufferedReader<R>) -> Result<(String, i64, String), PyException> {
    let raw = fp.readline(MAXLINE + 1).map_err(|e| os_error(&e))?;
    if raw.len() > MAXLINE {
        return Err(line_too_long("status line"));
    }
    let line = latin1(&raw);
    if line.is_empty() {
        return Err(PyException::new(
            "http.client.RemoteDisconnected",
            super::super::imports::REMOTE_DISCONNECTED,
        ));
    }
    let bad = || {
        let text = if line.is_empty() {
            "''".to_owned()
        } else {
            line.clone()
        };
        PyException::new("http.client.BadStatusLine", text)
    };
    let parts3 = split_whitespace(&line, 2);
    let (version, status, reason) = match parts3.as_slice() {
        [v, s, r] => (*v, *s, *r),
        _ => match split_whitespace(&line, 1).as_slice() {
            [v, s] => (*v, *s, ""),
            _ => ("", "", ""),
        },
    };
    if !version.starts_with("HTTP/") {
        return Err(bad());
    }
    let status = py_int(status)
        .and_then(|s| s.to_i64())
        .filter(|s| (100..=999).contains(s))
        .ok_or_else(bad)?;
    Ok((version.to_owned(), status, reason.to_owned()))
}

impl HttpResponse {
    /// `begin()` (L329-399).
    fn begin(sock: Socket) -> Result<Self, PyException> {
        let mut fp = BufferedReader::new(sock);
        let (version, status) = loop {
            let (version, status, _reason) = read_status(&mut fp)?;
            if status != 100 {
                break (version, status);
            }
            read_headers(&mut fp)?;
        };
        if !(version == "HTTP/1.0" || version == "HTTP/0.9" || version.starts_with("HTTP/1.")) {
            return Err(PyException::new("http.client.UnknownProtocol", version));
        }
        let headers = HttpMessage::parse(&read_headers(&mut fp)?);
        let chunked = headers
            .get("transfer-encoding")
            .is_some_and(|t| t.eq_ignore_ascii_case("chunked"));
        let mut length = match headers.get("content-length") {
            Some(l) if !l.is_empty() && !chunked => py_int(l).filter(|n| !n.is_negative()),
            _ => None,
        };
        if status == 204 || status == 304 || (100..200).contains(&status) {
            length = Some(BigInt::zero());
        }
        Ok(Self {
            fp: Some(fp),
            status,
            headers,
            chunked,
            chunk_left: None,
            length,
        })
    }

    /// `self.fp`, which `_close_conn` sets to `None`: a method of it is then an
    /// `AttributeError`.
    fn fp(&mut self, method: &str) -> Result<&mut BufferedReader<Socket>, PyException> {
        self.fp.as_mut().ok_or_else(|| {
            PyException::new(
                "AttributeError",
                format!("'NoneType' object has no attribute '{method}'"),
            )
        })
    }

    /// `read(amt)` (L468-506).
    pub(super) fn read(&mut self, amt: Option<usize>) -> Result<Vec<u8>, PyException> {
        if self.fp.is_none() {
            return Ok(Vec::new());
        }
        if self.chunked {
            return self.read_chunked(amt.map(BigInt::from));
        }
        match amt {
            Some(amt) => {
                let mut amt = BigInt::from(amt);
                if let Some(length) = &self.length
                    && amt > *length
                {
                    amt = length.clone();
                }
                let n = amt.to_usize().unwrap_or(usize::MAX);
                let s = self.fp("read")?.read(n).map_err(|e| os_error(&e))?;
                if s.is_empty() && n != 0 {
                    self.fp = None;
                } else if let Some(length) = &mut self.length {
                    *length -= s.len();
                    if length.is_zero() {
                        self.fp = None;
                    }
                }
                Ok(s)
            }
            None => {
                let s = match self.length.clone() {
                    None => self.fp("read")?.read_all().map_err(|e| os_error(&e))?,
                    Some(length) => {
                        let s = self.safe_read(&length).inspect_err(|e| {
                            if is_incomplete_read(e) {
                                self.fp = None;
                            }
                        })?;
                        self.length = Some(BigInt::zero());
                        s
                    }
                };
                self.fp = None;
                Ok(s)
            }
        }
    }

    /// `_safe_read(amt)` (L638-663): `amt` bytes or `IncompleteRead`. A negative `amt`
    /// reaches `BufferedReader.read`, which takes -1 as "to the end" and refuses the rest.
    fn safe_read(&mut self, amt: &BigInt) -> Result<Vec<u8>, PyException> {
        if amt.is_negative() {
            if *amt == BigInt::from(-1) {
                return self.fp("read")?.read_all().map_err(|e| os_error(&e));
            }
            return Err(PyException::new(
                "ValueError",
                "read length must be non-negative or -1",
            ));
        }
        let data = match amt.to_usize() {
            Some(n) => self.fp("read")?.read(n),
            None => self.fp("read")?.read_all(),
        }
        .map_err(|e| os_error(&e))?;
        if BigInt::from(data.len()) < *amt {
            return Err(incomplete_read(data.len(), Some(&(amt - data.len()))));
        }
        Ok(data)
    }

    /// `_read_next_chunk_size()` (L542-556); `None` for the `ValueError` of `int(line, 16)`.
    fn read_next_chunk_size(&mut self) -> Result<Option<BigInt>, PyException> {
        let line = self
            .fp("readline")?
            .readline(MAXLINE + 1)
            .map_err(|e| os_error(&e))?;
        if line.len() > MAXLINE {
            return Err(line_too_long("chunk size"));
        }
        let size = line.split(|&b| b == b';').next().unwrap_or_default();
        let size = py_int_hex(size);
        if size.is_none() {
            self.fp = None;
        }
        Ok(size)
    }

    /// `_read_and_discard_trailer()` (L558-570).
    fn read_and_discard_trailer(&mut self) -> Result<(), PyException> {
        loop {
            let line = self
                .fp("readline")?
                .readline(MAXLINE + 1)
                .map_err(|e| os_error(&e))?;
            if line.len() > MAXLINE {
                return Err(line_too_long("trailer line"));
            }
            if matches!(line.as_slice(), b"" | b"\r\n" | b"\n") {
                return Ok(());
            }
        }
    }

    /// `_get_chunk_left()` (L572-594).
    fn get_chunk_left(&mut self) -> Result<Option<BigInt>, PyException> {
        let mut chunk_left = self.chunk_left.clone();
        if chunk_left.as_ref().is_none_or(Zero::is_zero) {
            if chunk_left.is_some() {
                self.safe_read(&BigInt::from(2))?;
            }
            let Some(size) = self.read_next_chunk_size()? else {
                return Err(incomplete_read(0, None));
            };
            chunk_left = Some(size);
            if chunk_left.as_ref().is_some_and(Zero::is_zero) {
                self.read_and_discard_trailer()?;
                self.fp = None;
                chunk_left = None;
            }
            self.chunk_left.clone_from(&chunk_left);
        }
        Ok(chunk_left)
    }

    /// `_read_chunked(amt)` (L596-612): an `IncompleteRead` names only the bytes this call
    /// gathered from the chunks before the one that failed.
    fn read_chunked(&mut self, mut amt: Option<BigInt>) -> Result<Vec<u8>, PyException> {
        let mut value = Vec::new();
        let result = (|| {
            while let Some(chunk_left) = self.get_chunk_left()? {
                if let Some(a) = &amt
                    && *a <= chunk_left
                {
                    value.extend(self.safe_read(a)?);
                    self.chunk_left = Some(&chunk_left - a);
                    break;
                }
                value.extend(self.safe_read(&chunk_left)?);
                if let Some(a) = &mut amt {
                    *a -= &chunk_left;
                }
                self.chunk_left = Some(BigInt::zero());
            }
            Ok(())
        })();
        match result {
            Ok(()) => Ok(value),
            Err(e) if is_incomplete_read(&e) => Err(incomplete_read(value.len(), None)),
            Err(e) => Err(e),
        }
    }
}

/// The service port `getaddrinfo(host, str(port))` resolves on glibc: `strtoul`, truncated to
/// an `int` (a negative one is looked up by name and fails with `EAI_SERVICE`), then to 16 bits.
fn glibc_port(port: &BigInt) -> Result<u16, PyException> {
    let magnitude = port.magnitude().to_u64();
    let value = match (port.is_negative(), magnitude) {
        (_, None) => u64::MAX,
        (false, Some(m)) => m,
        (true, Some(m)) => m.wrapping_neg(),
    };
    let as_int = value as u32 as i32;
    if as_int < 0 {
        return Err(gai_error(-8));
    }
    Ok(as_int as u16)
}

/// glibc's `gai_strerror` texts, by `EAI_*` code.
const GAI_ERRORS: [(i32, &str); 11] = [
    (-1, "Bad value for ai_flags"),
    (-2, "Name or service not known"),
    (-3, "Temporary failure in name resolution"),
    (-4, "Non-recoverable failure in name resolution"),
    (-5, "No address associated with hostname"),
    (-6, "ai_family not supported"),
    (-7, "ai_socktype not supported"),
    (-8, "Servname not supported for ai_socktype"),
    (-9, "Address family for hostname not supported"),
    (-10, "Memory allocation failure"),
    (-12, "Argument buffer overflow"),
];

/// `socket.gaierror(code, gai_strerror(code))`.
fn gai_error(code: i32) -> PyException {
    let text = GAI_ERRORS
        .iter()
        .find(|(c, _)| *c == code)
        .map_or("Unknown error", |(_, t)| t);
    PyException::new("socket.gaierror", format!("[Errno {code}] {text}"))
}

/// What a failed name lookup raises: std reports glibc's `gai_strerror` text (or the
/// `errno` of `EAI_SYSTEM`), mapped back to its code.
fn lookup_error(e: &io::Error) -> PyException {
    if e.raw_os_error().is_some() {
        return os_error(e);
    }
    let text = e.to_string();
    let detail = text
        .strip_prefix("failed to lookup address information: ")
        .unwrap_or(&text);
    match GAI_ERRORS.iter().find(|(_, t)| *t == detail) {
        Some((code, _)) => gai_error(*code),
        None => PyException::new("socket.gaierror", text),
    }
}

/// The IPv4 addresses of `host`, as `socket.gethostbyname_ex(host)[2]` lists them; an empty
/// name is `INADDR_ANY`.
pub(super) fn gethostbyname_ex(host: &str) -> Result<Vec<String>, PyException> {
    use std::net::ToSocketAddrs;
    idna_encode(host)?;
    if host.is_empty() {
        return Ok(vec!["0.0.0.0".to_owned()]);
    }
    let mut out: Vec<String> = Vec::new();
    for addr in (host, 0).to_socket_addrs().map_err(|e| lookup_error(&e))? {
        if let std::net::IpAddr::V4(ip) = addr.ip() {
            let ip = ip.to_string();
            if !out.contains(&ip) {
                out.push(ip);
            }
        }
    }
    if out.is_empty() {
        return Err(gai_error(-2));
    }
    Ok(out)
}

/// `socket.gethostbyname(host)`: its first IPv4 address.
pub(super) fn gethostbyname(host: &str) -> Result<String, PyException> {
    Ok(gethostbyname_ex(host)?.swap_remove(0))
}

/// `socket.create_connection((host, port))`: the addresses `getaddrinfo` gives, tried in
/// order; the last failure is raised.
pub(super) fn create_connection(host: &str, port: &BigInt) -> Result<TcpStream, PyException> {
    use std::net::ToSocketAddrs;
    idna_encode(host)?;
    let port = glibc_port(port)?;
    let addrs: Vec<_> = (host, port)
        .to_socket_addrs()
        .map_err(|e| lookup_error(&e))?
        .collect();
    let mut last = None;
    for addr in addrs {
        match TcpStream::connect(addr) {
            Ok(s) => {
                let _ = s.set_nodelay(true);
                return Ok(s);
            }
            Err(e) => last = Some(os_error(&e)),
        }
    }
    Err(last.unwrap_or_else(|| PyException::new("OSError", "getaddrinfo returns an empty list")))
}

/// Header names and values, in order.
type Headers = Vec<(String, String)>;

/// `HTTPConnection` / `HTTPSConnection` for one request.
pub(super) struct HttpConnection {
    host: String,
    port: BigInt,
    https: bool,
    /// `_tunnel_host`, `_tunnel_port` and `_tunnel_headers`.
    tunnel: Option<(String, BigInt, Headers)>,
}

/// `_get_hostport(host, None)` (L944-962).
pub(super) fn get_hostport(host: &str, default_port: u16) -> Result<(String, BigInt), PyException> {
    let i = host.rfind(':').map_or(-1, |i| i as isize);
    let j = host.rfind(']').map_or(-1, |j| j as isize);
    let (mut host, port) = if i > j {
        let i = i as usize;
        let tail = &host[i + 1..];
        let port = match py_int(tail) {
            Some(p) => p,
            None if tail.is_empty() => BigInt::from(default_port),
            None => {
                return Err(PyException::new(
                    "http.client.InvalidURL",
                    format!("nonnumeric port: '{tail}'"),
                ));
            }
        };
        (&host[..i], port)
    } else {
        (host, BigInt::from(default_port))
    };
    if host.len() >= 2 && host.starts_with('[') && host.ends_with(']') {
        host = &host[1..host.len() - 1];
    }
    Ok((host.to_owned(), port))
}

impl HttpConnection {
    /// `HTTPConnection(host)` (L885-906): `_get_hostport` and `_validate_host`.
    pub(super) fn new(host: &str, https: bool) -> Result<Self, PyException> {
        let (host, port) = get_hostport(host, if https { 443 } else { 80 })?;
        if let Some(c) = disallowed_url_pchar(&host) {
            return Err(PyException::new(
                "http.client.InvalidURL",
                format!(
                    "URL can't contain control characters. {} (found at least {})",
                    crate::pyfmt::py_repr_str(&host),
                    crate::pyfmt::py_repr_str(&c.to_string())
                ),
            ));
        }
        Ok(Self {
            host,
            port,
            https,
            tunnel: None,
        })
    }

    /// `set_tunnel(host, headers=headers)` (L908-942).
    pub(super) fn set_tunnel(
        &mut self,
        host: &str,
        mut headers: Vec<(String, String)>,
    ) -> Result<(), PyException> {
        let (host, port) = get_hostport(host, if self.https { 443 } else { 80 })?;
        if !headers.iter().any(|(k, _)| k.eq_ignore_ascii_case("host")) {
            let encoded = idna_encode(&host)?;
            headers.push(("Host".to_owned(), format!("{encoded}:{port}")));
        }
        self.tunnel = Some((host, port, headers));
        Ok(())
    }

    /// `h.request("GET", url, None, headers)` (L1362-1411): validate and send the request,
    /// connecting first. The caller wraps an `OSError` in `URLError`.
    pub(super) fn request(
        &self,
        url: &str,
        headers: &[(String, String)],
    ) -> Result<Socket, PyException> {
        let names: Vec<String> = headers.iter().map(|(k, _)| k.to_lowercase()).collect();
        let url = if url.is_empty() { "/" } else { url };
        if let Some(c) = disallowed_url_pchar(url) {
            return Err(PyException::new(
                "http.client.InvalidURL",
                format!(
                    "URL can't contain control characters. {} (found at least {})",
                    crate::pyfmt::py_repr_str(url),
                    crate::pyfmt::py_repr_str(&c.to_string())
                ),
            ));
        }
        let mut buffer: Vec<Vec<u8>> = vec![encode_narrow(
            &format!("GET {url} HTTP/1.1"),
            "ascii",
            0x80,
        )?];
        // `do_open` always passes `Host`, so `putrequest` never adds its own.
        let mut all: Vec<(String, String)> = Vec::new();
        if !names.iter().any(|n| n == "accept-encoding") {
            all.push(("Accept-Encoding".to_owned(), "identity".to_owned()));
        }
        all.extend(headers.iter().cloned());
        for (name, value) in &all {
            buffer.push(put_header(name, value)?);
        }
        buffer.push(Vec::new());
        buffer.push(Vec::new());
        let message = buffer.join(&b"\r\n"[..]);
        let mut sock = self.connect()?;
        sock.write_all(&message).map_err(|e| os_error(&e))?;
        sock.flush().map_err(|e| os_error(&e))?;
        Ok(sock)
    }

    /// `connect()` (L1027-1040, `HTTPSConnection.connect` L1478-1489).
    fn connect(&self) -> Result<Socket, PyException> {
        let mut stream = create_connection(&self.host, &self.port)?;
        if let Some((host, port, headers)) = &self.tunnel {
            tunnel(&mut stream, host, port, headers)?;
        }
        if !self.https {
            return Ok(Socket::Plain(stream));
        }
        let server_hostname = self.tunnel.as_ref().map_or(&self.host, |(h, ..)| h);
        let name = rustls::pki_types::ServerName::try_from(server_hostname.clone())
            .map_err(|e| PyException::new("ssl.SSLError", format!("[SSL] {e} (_ssl.c:1000)")))?;
        let mut conn = tls_config()
            .and_then(|config| rustls::ClientConnection::new(config, name))
            .map_err(|e| PyException::new("ssl.SSLError", ssl_error_text(&e, server_hostname)))?;
        while conn.is_handshaking() {
            if let Err(e) = conn.complete_io(&mut stream) {
                return Err(handshake_error(&e, server_hostname));
            }
        }
        Ok(Socket::Tls(Box::new(rustls::StreamOwned::new(
            conn, stream,
        ))))
    }
}

/// The `ssl.SSLError` (an `OSError`) of a failed handshake.
fn handshake_error(e: &io::Error, host: &str) -> PyException {
    if let Some(tls) = e.get_ref().and_then(|i| i.downcast_ref::<rustls::Error>()) {
        let class = if matches!(tls, rustls::Error::InvalidCertificate(_)) {
            "ssl.SSLCertVerificationError"
        } else {
            "ssl.SSLError"
        };
        return PyException::new(class, ssl_error_text(tls, host));
    }
    if e.raw_os_error().is_none() && e.kind() == io::ErrorKind::UnexpectedEof {
        return PyException::new("ssl.SSLEOFError", SSL_EOF);
    }
    os_error(e)
}

/// `putheader(name, value)` (L1321-1347).
fn put_header(name: &str, value: &str) -> Result<Vec<u8>, PyException> {
    let name = encode_narrow(name, "ascii", 0x80)?;
    if !is_legal_header_name(&name) {
        return Err(PyException::new(
            "ValueError",
            format!("Invalid header name {}", py_repr_bytes(&name)),
        ));
    }
    let value = encode_narrow(value, "latin-1", 0x100)?;
    if is_illegal_header_value(&value) {
        return Err(PyException::new(
            "ValueError",
            format!("Invalid header value {}", py_repr_bytes(&value)),
        ));
    }
    Ok([name, b": ".to_vec(), value].concat())
}

/// `_tunnel()` (L972-1011): `CONNECT host:port`, then the proxy's status line and headers,
/// read through a reader of their own (bytes it buffers past them are dropped with it).
fn tunnel(
    stream: &mut TcpStream,
    host: &str,
    port: &BigInt,
    headers: &[(String, String)],
) -> Result<(), PyException> {
    if disallowed_url_pchar(host).is_some() {
        return Err(PyException::new(
            "ValueError",
            format!(
                "Tunnel host can't contain control characters {}",
                crate::pyfmt::py_repr_str(host)
            ),
        ));
    }
    let mut encoded = idna_encode(host)?;
    if encoded.contains(':') && !encoded.starts_with('[') {
        encoded = format!("[{encoded}]");
    }
    let mut message = format!("CONNECT {encoded}:{port} HTTP/1.1\r\n").into_bytes();
    for (name, value) in headers {
        let name = encode_narrow(name, "latin-1", 0x100)?;
        let value = encode_narrow(value, "latin-1", 0x100)?;
        if !is_legal_header_name(&name) {
            return Err(PyException::new(
                "ValueError",
                format!("Invalid header name {}", py_repr_bytes(&name)),
            ));
        }
        if is_illegal_header_value(&value) {
            return Err(PyException::new(
                "ValueError",
                format!("Invalid header value {}", py_repr_bytes(&value)),
            ));
        }
        message.extend([name, b": ".to_vec(), value, b"\r\n".to_vec()].concat());
    }
    message.extend_from_slice(b"\r\n");
    stream.write_all(&message).map_err(|e| os_error(&e))?;
    let mut fp = BufferedReader::new(&*stream);
    let (_version, code, reason) = read_status(&mut fp)?;
    read_headers(&mut fp)?;
    if code != 200 {
        return Err(PyException::new(
            "OSError",
            format!(
                "Tunnel connection failed: {code} {}",
                reason.trim_matches(crate::expr::pystr::is_py_space)
            ),
        ));
    }
    Ok(())
}

/// `h.getresponse()` (L1413-1468) on the socket a request went out on.
pub(super) fn get_response(sock: Socket) -> Result<HttpResponse, PyException> {
    HttpResponse::begin(sock)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(raw: &str) -> HttpMessage {
        let mut fp = BufferedReader::new(raw.as_bytes());
        HttpMessage::parse(&read_headers(&mut fp).unwrap())
    }

    /// The email parser's view of a header block, as the frozen upstream read each.
    #[test]
    fn header_blocks_parse_as_email_does() {
        assert_eq!(
            message("X: a\rContent-Length: 3\r\n\r\n").get("content-length"),
            Some("3")
        );
        assert_eq!(
            message("X y: 1\r\nContent-Length: 3\r\n\r\n").get("content-length"),
            None
        );
        assert_eq!(
            message("Content-Length:\r\n 29\r\n\r\n").get("content-length"),
            Some("\r\n 29")
        );
        assert_eq!(
            message(" Content-Length: 3\r\nContent-Length: 5\r\n\r\n").get("content-length"),
            Some("5")
        );
        assert_eq!(
            message(": x\r\nContent-Length: 5\r\n\r\n").get("content-length"),
            Some("5")
        );
        assert_eq!(
            message("From x\r\nContent-Length: 5\r\n\r\n").get("content-length"),
            Some("5")
        );
        assert_eq!(
            message("\rContent-Length: 5\r\n\r\n").get("content-length"),
            None
        );
        assert_eq!(
            message("Transfer-Encoding:  chunked \r\n\r\n").get("transfer-encoding"),
            Some("chunked ")
        );
        assert_eq!(
            message("Location: /one\r\nLOCATION: /two\r\n\r\n").get("location"),
            Some("/one")
        );
    }

    #[test]
    fn python_int_parsing() {
        assert_eq!(py_int(" +2_00\u{a0}"), Some(BigInt::from(200)));
        assert_eq!(py_int("5, 5"), None);
        assert_eq!(py_int(&"1".repeat(4301)), None);
        assert!(py_int(&"1".repeat(4300)).is_some());
        for (hex, value) in [
            ("1d", Some(29)),
            (" 1d \r\n", Some(29)),
            ("0x1d", Some(29)),
            ("0x_1d", Some(29)),
            ("1_d", Some(29)),
            ("-1", Some(-1)),
            ("-0", Some(0)),
            ("zz", None),
            ("1__d", None),
            ("_1", None),
            ("1_", None),
            ("0x", None),
            ("", None),
        ] {
            assert_eq!(
                py_int_hex(hex.as_bytes()),
                value.map(BigInt::from),
                "{hex:?}"
            );
        }
    }

    #[test]
    fn glibc_service_ports() {
        for (port, expected) in [
            ("99999", Ok(34463)),
            ("65536", Ok(0)),
            ("-1", Err(())),
            ("9223372036854775807", Err(())),
            ("9223372036854775808", Ok(0)),
            ("99999999999999999999", Err(())),
            ("18446744073709551616", Err(())),
        ] {
            let got = glibc_port(&port.parse().unwrap()).map_err(|e| {
                assert_eq!(
                    e.message,
                    "[Errno -8] Servname not supported for ai_socktype"
                );
            });
            assert_eq!(got, expected, "{port}");
        }
    }

    #[test]
    fn status_lines() {
        let status = |raw: &str| read_status(&mut BufferedReader::new(raw.as_bytes()));
        assert_eq!(status("HTTP/1.1 200\r\n").unwrap().1, 200);
        assert_eq!(status("HTTP/1.1\t2_00\tOK\r\n").unwrap().1, 200);
        assert_eq!(status("HTTP/1.1 +200 OK\r\n").unwrap().1, 200);
        for (raw, text) in [
            ("garbage", "garbage"),
            ("HTTP/1.1\r\n", "HTTP/1.1\r\n"),
            ("HTTP/1.1 99 X\r\n", "HTTP/1.1 99 X\r\n"),
        ] {
            let e = status(raw).unwrap_err();
            assert_eq!(
                (e.class, e.message.as_str()),
                ("http.client.BadStatusLine", text)
            );
        }
        assert_eq!(
            status("").unwrap_err().class,
            "http.client.RemoteDisconnected"
        );
    }
}
