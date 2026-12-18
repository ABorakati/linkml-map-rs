//! `hbreader.hbopen(url)` and the parts of CPython 3.12's `urllib.request` it reaches:
//! `urlopen(req, context=ssl._create_unverified_context())` builds an opener of
//! `ProxyHandler` (proxies from the environment), `HTTPHandler`, `HTTPSHandler`,
//! `HTTPDefaultErrorHandler`, `HTTPRedirectHandler`, `FTPHandler`, `FileHandler`,
//! `DataHandler`, `UnknownHandler` and `HTTPErrorProcessor`, and opens the request.
//! Line numbers are those of `/usr/lib/python3.12/urllib/request.py`; `http.client` lives in
//! [`client`], `urllib.parse` in [`parse`] and the body's decoding in [`codecs`].
//!
//! Every failure is the [`PyException`] upstream raises, with the class its traceback names
//! and its `str()`.
//!
//! PARITY (divergences, each documented where it lives): certificates are verified, where
//! `hbreader` turns verification off (`client::ssl_error_text`); an FTP server that welcomes the
//! client gets an error instead of a session (`ftp_open`); a non-ASCII host is not converted
//! to punycode (`client::idna_encode`); `urlsplit`'s `_checknetloc` is not reproduced.

mod client;
mod codecs;
mod parse;

use std::io::Read as _;

use client::{HttpConnection, HttpResponse};
use parse::{splithost, splitpasswd, splitport, splittag, splittype, splituser, unquote};

pub(crate) use super::imports::PyException;

/// Whether `e` is an `OSError` (or a subclass), which `AbstractHTTPHandler.do_open` wraps in
/// `URLError` when sending the request raises one.
fn is_os_error(e: &PyException) -> bool {
    matches!(
        e.class,
        "OSError"
            | "PermissionError"
            | "FileNotFoundError"
            | "ProcessLookupError"
            | "InterruptedError"
            | "ChildProcessError"
            | "BlockingIOError"
            | "FileExistsError"
            | "NotADirectoryError"
            | "IsADirectoryError"
            | "BrokenPipeError"
            | "ConnectionAbortedError"
            | "ConnectionResetError"
            | "ConnectionRefusedError"
            | "TimeoutError"
            | "http.client.RemoteDisconnected"
            | "socket.gaierror"
            | "ssl.SSLError"
            | "ssl.SSLEOFError"
            | "ssl.SSLCertVerificationError"
    )
}

/// `URLError(reason)`: `<urlopen error reason>`.
fn url_error(reason: &str) -> PyException {
    PyException::new("urllib.error.URLError", format!("<urlopen error {reason}>"))
}

/// `HTTPError(filename, code, ...)` once `hbopen` has replaced its `msg` with its `filename`
/// (`hbreader/__init__.py` L188-191): `HTTP Error <code>: <filename>`.
fn http_error(code: i64, filename: &str) -> PyException {
    PyException::new(
        "urllib.error.HTTPError",
        format!("HTTP Error {code}: {filename}"),
    )
}

/// What `hbopen` read: the decoded text and `response.url`.
pub(crate) struct Opened {
    pub(crate) text: String,
    pub(crate) url: String,
}

/// The `Accept` header `YAMLLoader.load_as_dict` asks `hbreader` to send.
const YAML_ACCEPT: &str = "text/yaml, application/yaml;q=0.9";

/// `OpenerDirector.addheaders` (L425).
const USER_AGENT: &str = "Python-urllib/3.12";

/// `hbopen(url, accept_header=...)` then `read()` (`hbreader/__init__.py` L177-196, L120-143):
/// `urlopen(Request(quote(url, '/:')))` with the YAML `Accept` header, proxies from this
/// process's environment, and the body decoded as `_auto_decode` does.
///
/// # Errors
/// What upstream raises.
pub(crate) fn hbopen(url: &str) -> Result<Opened, PyException> {
    let env: Vec<(String, String)> = std::env::vars_os()
        .map(|(k, v)| {
            (
                k.to_string_lossy().into_owned(),
                v.to_string_lossy().into_owned(),
            )
        })
        .collect();
    hbopen_with_env(url, &env)
}

/// [`hbopen`] with the environment given.
pub(crate) fn hbopen_with_env(url: &str, env: &[(String, String)]) -> Result<Opened, PyException> {
    let opener = Opener {
        proxies: getproxies_environment(env),
    };
    let mut req = Request::new(&super::imports::url_quote(url), Vec::new(), true)?;
    req.add_header("Accept", YAML_ACCEPT);
    let mut response = opener.open(req)?;
    // `_auto_decode` (hbreader L120-141): `read(4)`, then `read()`; fewer than 4 bytes are
    // decoded as UTF-8 as they are.
    let head = response.body.read(Some(4))?;
    let text = if head.len() < 4 {
        codecs::decode_utf8(&head)?
    } else {
        let rest = response.body.read(None)?;
        codecs::decode(
            &[head.as_slice(), rest.as_slice()].concat(),
            codecs::detect_encoding(&head),
        )?
    };
    Ok(Opened {
        text,
        url: response.url,
    })
}

/// A dict of `str` keeping insertion order, as Python's does.
type Dict = Vec<(String, String)>;

fn dict_set(d: &mut Dict, key: &str, value: &str) {
    match d.iter_mut().find(|(k, _)| k == key) {
        Some(entry) => entry.1 = value.to_owned(),
        None => d.push((key.to_owned(), value.to_owned())),
    }
}

fn dict_get<'a>(d: &'a Dict, key: &str) -> Option<&'a str> {
    d.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

/// `getproxies_environment()` (L2510-2545): `<scheme>_proxy` variables, any case, the
/// all-lowercase spelling winning, an empty lowercase one removing the scheme.
fn getproxies_environment(env: &[(String, String)]) -> Dict {
    let mut proxies = Dict::new();
    for (name, value) in env {
        let name = name.to_lowercase();
        if let Some(scheme) = name.strip_suffix("_proxy")
            && !value.is_empty()
        {
            dict_set(&mut proxies, scheme, value);
        }
    }
    if env.iter().any(|(k, _)| k == "REQUEST_METHOD") {
        proxies.retain(|(k, _)| k != "http");
    }
    for (name, value) in env {
        if name.ends_with("_proxy") {
            let name = name.to_lowercase();
            let scheme = &name[..name.len() - "_proxy".len()];
            if value.is_empty() {
                proxies.retain(|(k, _)| k != scheme);
            } else {
                dict_set(&mut proxies, scheme, value);
            }
        }
    }
    proxies
}

/// `proxy_bypass_environment(host, proxies)` (L2547-2581): `no_proxy` is `*` or a list of
/// host names and domain suffixes (compared as text: no CIDR ranges).
fn proxy_bypass_environment(host: &str, proxies: &Dict) -> bool {
    let Some(no_proxy) = dict_get(proxies, "no") else {
        return false;
    };
    if no_proxy == "*" {
        return true;
    }
    let host = host.to_lowercase();
    let (hostonly, _) = splitport(&host);
    for name in no_proxy.split(',') {
        let name = name.trim_matches(crate::expr::pystr::is_py_space);
        if name.is_empty() {
            continue;
        }
        let name = name.trim_start_matches('.').to_lowercase();
        if hostonly == name || host == name {
            return true;
        }
        let name = format!(".{name}");
        if hostonly.ends_with(&name) || host.ends_with(&name) {
            return true;
        }
    }
    false
}

/// `str.capitalize()` of an ASCII header name.
fn capitalize(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for (i, c) in s.chars().enumerate() {
        if i == 0 {
            out.extend(c.to_uppercase());
        } else {
            out.extend(c.to_lowercase());
        }
    }
    out
}

/// `str.title()` of an ASCII header name.
fn title(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_cased = false;
    for c in s.chars() {
        if prev_cased {
            out.extend(c.to_lowercase());
        } else {
            out.extend(c.to_uppercase());
        }
        prev_cased = c.is_alphabetic();
    }
    out
}

/// `urllib.request.Request` (L313-420), for a `GET`.
#[derive(Debug, Clone)]
struct Request {
    /// `_full_url`, without the fragment.
    url: String,
    fragment: Option<String>,
    type_: String,
    host: Option<String>,
    selector: String,
    tunnel_host: Option<String>,
    headers: Dict,
    unredirected_hdrs: Dict,
    /// `HTTPRedirectHandler`'s `redirect_dict`: how often each URL was redirected to.
    redirect_dict: Option<Vec<(String, u32)>>,
}

impl Request {
    /// `Request(url, headers=headers)`: the `full_url` setter (`unwrap`, `_splittag`,
    /// `_parse`) and, unless `origin_req_host` is given, `request_host`, which parses it.
    fn new(url: &str, headers: Dict, parse_origin: bool) -> Result<Self, PyException> {
        let unwrapped = parse::unwrap(url);
        let (url, fragment) = splittag(&unwrapped);
        let mut req = Self {
            url: url.to_owned(),
            fragment: fragment.map(str::to_owned),
            type_: String::new(),
            host: None,
            selector: String::new(),
            tunnel_host: None,
            headers: Dict::new(),
            unredirected_hdrs: Dict::new(),
            redirect_dict: None,
        };
        let (type_, rest) = splittype(&req.url);
        let Some(type_) = type_ else {
            return Err(PyException::new(
                "ValueError",
                format!(
                    "unknown url type: {}",
                    crate::pyfmt::py_repr_str(&req.full_url())
                ),
            ));
        };
        let (host, selector) = splithost(rest);
        req.host = host.map(|h| {
            if h.is_empty() {
                String::new()
            } else {
                unquote(h)
            }
        });
        req.selector = selector;
        req.type_ = type_;
        for (key, value) in headers {
            req.add_header(&key, &value);
        }
        if parse_origin {
            // `origin_req_host = request_host(self)`: `urlparse(full_url)`, which may raise.
            parse::urlsplit(&req.full_url(), "")?;
        }
        Ok(req)
    }

    /// The `full_url` property: the fragment back on, when there is one.
    fn full_url(&self) -> String {
        match self.fragment.as_deref() {
            Some(f) if !f.is_empty() => format!("{}#{f}", self.url),
            _ => self.url.clone(),
        }
    }

    fn add_header(&mut self, key: &str, value: &str) {
        dict_set(&mut self.headers, &capitalize(key), value);
    }

    fn add_unredirected_header(&mut self, key: &str, value: &str) {
        dict_set(&mut self.unredirected_hdrs, &capitalize(key), value);
    }

    fn has_header(&self, name: &str) -> bool {
        dict_get(&self.headers, name).is_some() || dict_get(&self.unredirected_hdrs, name).is_some()
    }

    /// `set_proxy(host, type)` (L386-392).
    fn set_proxy(&mut self, host: String, type_: String) {
        if self.type_ == "https" && self.tunnel_host.is_none() {
            self.tunnel_host.clone_from(&self.host);
        } else {
            self.type_ = type_;
            self.selector = self.full_url();
        }
        self.host = Some(host);
    }

    fn has_proxy(&self) -> bool {
        self.selector == self.full_url()
    }

    fn nonempty_host(&self) -> Option<&str> {
        self.host.as_deref().filter(|h| !h.is_empty())
    }
}

/// What an `*_open` handler returns.
enum Body {
    Http(Box<HttpResponse>),
    File(std::fs::File),
    /// `addinfourl(io.BytesIO(data), ...)`, which `hbopen` cannot wrap: `BytesIO` has no `mode`.
    Data,
}

impl Body {
    /// `response.read(amt)`.
    fn read(&mut self, amt: Option<usize>) -> Result<Vec<u8>, PyException> {
        match self {
            Body::Http(r) => r.read(amt),
            Body::File(f) => {
                let mut out = Vec::new();
                let result = match amt {
                    Some(n) => f.take(n as u64).read_to_end(&mut out),
                    None => f.read_to_end(&mut out),
                };
                result.map_err(|e| client::os_error(&e))?;
                Ok(out)
            }
            Body::Data => Err(PyException::new(
                "AttributeError",
                "'_io.BytesIO' object has no attribute 'mode'",
            )),
        }
    }
}

/// An opened URL: its body and `response.url`.
struct Response {
    body: Body,
    url: String,
}

/// The `OpenerDirector` `urlopen` builds, with `ProxyHandler`'s proxies.
struct Opener {
    proxies: Dict,
}

impl Opener {
    /// `OpenerDirector.open(req)` (L496-523).
    fn open(&self, mut req: Request) -> Result<Response, PyException> {
        let protocol = req.type_.clone();
        let is_http = protocol == "http" || protocol == "https";
        if is_http {
            self.do_request(&mut req)?;
        }
        let response = self.open_handlers(&mut req)?;
        if is_http {
            return self.http_response(req, response);
        }
        Ok(response)
    }

    /// `_open(req)` (L525-538): `ProxyHandler` first, then the scheme's handler, then
    /// `UnknownHandler`.
    fn open_handlers(&self, req: &mut Request) -> Result<Response, PyException> {
        let protocol = req.type_.clone();
        if let Some(proxy) = dict_get(&self.proxies, &protocol)
            && let Some(response) = self.proxy_open(req, proxy)?
        {
            return Ok(response);
        }
        match protocol.as_str() {
            "http" => return self.do_open(req, false),
            "https" => return self.do_open(req, true),
            "ftp" => return ftp_open(req),
            "data" => return data_open(req),
            "file" => {
                if let Some(response) = file_open(req)? {
                    return Ok(response);
                }
            }
            _ => {}
        }
        Err(url_error(&format!("unknown url type: {}", req.type_)))
    }

    /// `ProxyHandler.proxy_open` (L802-828).
    fn proxy_open(&self, req: &mut Request, proxy: &str) -> Result<Option<Response>, PyException> {
        let orig_type = req.type_.clone();
        let ProxyParts {
            scheme: proxy_type,
            user,
            password,
            hostport,
        } = parse_proxy(proxy)?;
        let proxy_type = proxy_type.unwrap_or_else(|| orig_type.clone());
        if let Some(host) = req.nonempty_host()
            && proxy_bypass_environment(host, &self.proxies)
        {
            return Ok(None);
        }
        if let (Some(user), Some(password)) = (user, password)
            && !user.is_empty()
            && !password.is_empty()
        {
            let creds =
                base64_encode(format!("{}:{}", unquote(user), unquote(password)).as_bytes());
            req.add_header("Proxy-authorization", &format!("Basic {creds}"));
        }
        req.set_proxy(unquote(hostport), proxy_type.clone());
        if orig_type == proxy_type || orig_type == "https" {
            return Ok(None);
        }
        self.open(req.clone()).map(Some)
    }

    /// `AbstractHTTPHandler.do_request_` (L1265-1301).
    fn do_request(&self, req: &mut Request) -> Result<(), PyException> {
        let Some(host) = req.nonempty_host().map(str::to_owned) else {
            return Err(url_error("no host given"));
        };
        let mut sel_host = Some(host);
        if req.has_proxy() {
            let (_, sel) = splittype(&req.selector);
            sel_host = splithost(sel).0.map(str::to_owned);
        }
        if !req.has_header("Host") {
            req.add_unredirected_header("Host", sel_host.as_deref().unwrap_or("None"));
        }
        let name = capitalize("User-agent");
        if !req.has_header(&name) {
            req.add_unredirected_header(&name, USER_AGENT);
        }
        Ok(())
    }

    /// `AbstractHTTPHandler.do_open` (L1303-1368).
    fn do_open(&self, req: &mut Request, https: bool) -> Result<Response, PyException> {
        let Some(host) = req.nonempty_host() else {
            return Err(url_error("no host given"));
        };
        let mut h = HttpConnection::new(host, https)?;
        let mut headers = req.unredirected_hdrs.clone();
        for (k, v) in &req.headers {
            if dict_get(&headers, k).is_none() {
                headers.push((k.clone(), v.clone()));
            }
        }
        dict_set(&mut headers, "Connection", "close");
        let mut titled = Dict::new();
        for (k, v) in &headers {
            dict_set(&mut titled, &title(k), v);
        }
        if let Some(tunnel_host) = req.tunnel_host.clone() {
            let mut tunnel_headers = Dict::new();
            if let Some(auth) = dict_get(&titled, "Proxy-Authorization").map(str::to_owned) {
                tunnel_headers.push(("Proxy-Authorization".to_owned(), auth));
                titled.retain(|(k, _)| k != "Proxy-Authorization");
            }
            h.set_tunnel(&tunnel_host, tunnel_headers)?;
        }
        let sock = h.request(&req.selector, &titled).map_err(|e| {
            if is_os_error(&e) {
                url_error(&e.message)
            } else {
                e
            }
        })?;
        let response = client::get_response(sock)?;
        Ok(Response {
            body: Body::Http(Box::new(response)),
            url: req.full_url(),
        })
    }

    /// `HTTPErrorProcessor.http_response` (L624-634) and `OpenerDirector.error` (L540-563):
    /// a status outside 200-299 goes to `HTTPRedirectHandler` (301, 302, 303, 307, 308), and
    /// then to `HTTPDefaultErrorHandler`'s `HTTPError`.
    fn http_response(&self, req: Request, response: Response) -> Result<Response, PyException> {
        let Body::Http(r) = &response.body else {
            return Ok(response);
        };
        let code = r.status;
        if (200..300).contains(&code) {
            return Ok(response);
        }
        let full_url = req.full_url();
        if matches!(code, 301 | 302 | 303 | 307 | 308)
            && let Some(redirected) = self.http_error_302(req, response, code)?
        {
            return Ok(redirected);
        }
        Err(http_error(code, &full_url))
    }

    /// `HTTPRedirectHandler.http_error_302` and `redirect_request` (L649-750).
    fn http_error_302(
        &self,
        mut req: Request,
        mut response: Response,
        code: i64,
    ) -> Result<Option<Response>, PyException> {
        let Body::Http(r) = &mut response.body else {
            return Ok(None);
        };
        let Some(newurl) = r
            .headers
            .get("location")
            .or_else(|| r.headers.get("uri"))
            .map(str::to_owned)
        else {
            return Ok(None);
        };
        let mut urlparts = parse::urlparse(&newurl, "")?;
        if !["http", "https", "ftp", ""].contains(&urlparts.scheme.as_str()) {
            // `HTTPError(newurl, ...)`: `hbopen` makes its `msg` the `Location` as sent.
            return Err(http_error(code, &newurl));
        }
        if urlparts.path.is_empty() && !urlparts.netloc.is_empty() {
            urlparts.path = "/".to_owned();
        }
        let newurl = parse::quote_latin1(&parse::urlunparse(&urlparts), parse::PUNCTUATION);
        let newurl = parse::urljoin(&req.full_url(), &newurl)?.replace(' ', "%20");
        let newheaders: Dict = req
            .headers
            .iter()
            .filter(|(k, _)| {
                let k = k.to_lowercase();
                k != "content-length" && k != "content-type"
            })
            .cloned()
            .collect();
        // `origin_req_host=req.origin_req_host`: the new URL is not parsed for it.
        let mut new = Request::new(&newurl, newheaders, false)?;
        let mut visited = match req.redirect_dict.take() {
            Some(visited) => {
                let count = visited
                    .iter()
                    .find(|(u, _)| *u == newurl)
                    .map_or(0, |(_, n)| *n);
                if count >= 4 || visited.len() >= 10 {
                    return Err(http_error(code, &req.full_url()));
                }
                visited
            }
            None => Vec::new(),
        };
        match visited.iter_mut().find(|(u, _)| *u == newurl) {
            Some(entry) => entry.1 += 1,
            None => visited.push((newurl, 1)),
        }
        new.redirect_dict = Some(visited);
        // `fp.read(); fp.close()`.
        r.read(None)?;
        self.open(new).map(Some)
    }
}

/// What `_parse_proxy` makes of a proxy setting.
struct ProxyParts<'a> {
    scheme: Option<String>,
    user: Option<&'a str>,
    password: Option<&'a str>,
    hostport: &'a str,
}

/// `_parse_proxy(proxy)` (L754-785): scheme, user, password and `host:port`.
fn parse_proxy(proxy: &str) -> Result<ProxyParts<'_>, PyException> {
    let (scheme, r_scheme) = splittype(proxy);
    let (scheme, authority) = if r_scheme.starts_with('/') {
        if !r_scheme.starts_with("//") {
            return Err(PyException::new(
                "ValueError",
                format!(
                    "proxy URL with no authority: {}",
                    crate::pyfmt::py_repr_str(proxy)
                ),
            ));
        }
        let end = match r_scheme.find('@') {
            Some(at) => r_scheme[at..].find('/').map(|j| at + j),
            None => r_scheme[2..].find('/').map(|j| j + 2),
        };
        (scheme, &r_scheme[2..end.unwrap_or(r_scheme.len()).max(2)])
    } else {
        (None, proxy)
    };
    let (userinfo, hostport) = splituser(authority);
    let (user, password) = match userinfo {
        Some(u) => {
            let (user, password) = splitpasswd(u);
            (Some(user), password)
        }
        None => (None, None),
    };
    Ok(ProxyParts {
        scheme,
        user,
        password,
        hostport,
    })
}

/// `base64.b64encode`.
fn base64_encode(data: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for chunk in data.chunks(3) {
        let b = [
            chunk[0],
            *chunk.get(1).unwrap_or(&0),
            *chunk.get(2).unwrap_or(&0),
        ];
        let n = u32::from(b[0]) << 16 | u32::from(b[1]) << 8 | u32::from(b[2]);
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(char::from(TABLE[(n >> (18 - 6 * i) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// `binascii.a2b_base64(data)` (non-strict, `Modules/binascii.c`): characters outside the
/// alphabet are skipped and a complete pad ends the input.
fn a2b_base64(data: &[u8]) -> Result<Vec<u8>, PyException> {
    let mut out = Vec::new();
    let (mut quad_pos, mut leftchar, mut pads) = (0u8, 0u8, 0u8);
    for &c in data {
        if c == b'=' {
            if quad_pos >= 2 {
                pads += 1;
                if quad_pos + pads >= 4 {
                    return Ok(out);
                }
            }
            continue;
        }
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        pads = 0;
        match quad_pos {
            0 => {
                quad_pos = 1;
                leftchar = v;
            }
            1 => {
                quad_pos = 2;
                out.push(leftchar << 2 | v >> 4);
                leftchar = v & 0x0F;
            }
            2 => {
                quad_pos = 3;
                out.push(leftchar << 4 | v >> 2);
                leftchar = v & 0x03;
            }
            _ => {
                quad_pos = 0;
                out.push(leftchar << 6 | v);
                leftchar = 0;
            }
        }
    }
    match quad_pos {
        0 => Ok(out),
        1 => Err(PyException::new(
            "binascii.Error",
            format!(
                "Invalid base64-encoded string: number of data characters ({}) cannot be 1 \
                 more than a multiple of 4",
                out.len() / 3 * 4 + 1
            ),
        )),
        _ => Err(PyException::new("binascii.Error", "Incorrect padding")),
    }
}

/// `DataHandler.data_open` (L1643-1679). `hbopen` quotes the URL first, so its `,` is `%2C`
/// and the split fails; were it to succeed, `hbopen` could not wrap the `BytesIO` it gets.
fn data_open(req: &Request) -> Result<Response, PyException> {
    let url = req.full_url();
    let unpack = |got: usize| {
        PyException::new(
            "ValueError",
            format!("not enough values to unpack (expected 2, got {got})"),
        )
    };
    let (_scheme, data) = url.split_once(':').ok_or_else(|| unpack(1))?;
    let (mediatype, data) = data.split_once(',').ok_or_else(|| unpack(1))?;
    if mediatype.chars().any(|c| c < ' ' || c == '\x7f') {
        return Err(PyException::new(
            "ValueError",
            "Control characters not allowed in data: mediatype",
        ));
    }
    let bytes = parse::unquote_to_bytes(data);
    if mediatype.ends_with(";base64") {
        a2b_base64(&bytes)?;
    }
    Ok(Response {
        body: Body::Data,
        url,
    })
}

/// `FileHandler.get_names()` (L1488-1497): the IPv4 addresses of `localhost` and of this
/// host's name, or only the first of `localhost`'s when a lookup fails.
fn local_names() -> Vec<String> {
    let hostname = std::fs::read_to_string("/proc/sys/kernel/hostname")
        .map(|h| h.trim_end_matches('\n').to_owned())
        .unwrap_or_default();
    match (
        client::gethostbyname_ex("localhost"),
        client::gethostbyname_ex(&hostname),
    ) {
        (Ok(mut a), Ok(b)) => {
            a.extend(b);
            a
        }
        _ => client::gethostbyname("localhost").into_iter().collect(),
    }
}

/// `FileHandler.file_open` and `open_local_file` (L1477-1523). `None` when it declines a
/// `//host` selector naming this host (no other handler takes it then).
fn file_open(req: &Request) -> Result<Option<Response>, PyException> {
    let url = &req.selector;
    if url.starts_with("//")
        && !url[2..].starts_with('/')
        && let Some(host) = req.nonempty_host().filter(|h| *h != "localhost")
    {
        if !local_names().iter().any(|name| name == host) {
            return Err(url_error("file:// scheme is supported only on localhost"));
        }
        return Ok(None);
    }
    let filename = &req.selector;
    // `url2pathname` is `unquote` on POSIX.
    let localfile = unquote(filename);
    let os = |e: &std::io::Error| url_error(&super::imports::py_os_error(e, &localfile));
    std::fs::metadata(&localfile).map_err(|e| os(&e))?;
    let (hostonly, port) = req.nonempty_host().map_or(("", None), splitport);
    // `_safe_gethostbyname(host) in self.get_names()`: a failed lookup is `None`.
    let local = hostonly.is_empty()
        || (port.is_none()
            && client::gethostbyname(hostonly).is_ok_and(|ip| local_names().contains(&ip)));
    if !local {
        return Err(url_error("file not on local host"));
    }
    // `open(localfile, 'rb')`, which refuses a directory.
    let file = std::fs::File::open(&localfile)
        .and_then(|f| {
            if f.metadata()?.is_dir() {
                Err(std::io::Error::from_raw_os_error(21))
            } else {
                Ok(f)
            }
        })
        .map_err(|e| os(&e))?;
    let origurl = if hostonly.is_empty() {
        format!("file://{filename}")
    } else {
        format!("file://{hostonly}{filename}")
    };
    Ok(Some(Response {
        body: Body::File(file),
        url: origurl,
    }))
}

/// `readline(size)` of a text-mode socket file: `\r`, `\n` and `\r\n` each end a line, read as
/// `\n`.
///
/// PARITY (divergence): bytes that are not UTF-8 are replaced, where upstream's decoder raises
/// `UnicodeDecodeError`.
struct UniversalLines<'a> {
    stream: &'a std::net::TcpStream,
    pending: Option<u8>,
}

impl UniversalLines<'_> {
    fn next_byte(&mut self) -> std::io::Result<Option<u8>> {
        if let Some(b) = self.pending.take() {
            return Ok(Some(b));
        }
        let mut buf = [0u8; 1];
        loop {
            match (&mut &*self.stream).read(&mut buf) {
                Ok(0) => return Ok(None),
                Ok(_) => return Ok(Some(buf[0])),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(e),
            }
        }
    }

    fn readline(&mut self, size: usize) -> std::io::Result<String> {
        let mut line = Vec::new();
        // Characters so far: bytes that do not continue a UTF-8 sequence.
        let mut chars = 0;
        while chars < size {
            match self.next_byte()? {
                None => break,
                Some(b'\n') => {
                    line.push(b'\n');
                    break;
                }
                Some(b'\r') => {
                    match self.next_byte()? {
                        Some(b'\n') | None => {}
                        Some(other) => self.pending = Some(other),
                    }
                    line.push(b'\n');
                    break;
                }
                Some(b) => {
                    chars += usize::from(b & 0xC0 != 0x80);
                    line.push(b);
                }
            }
        }
        Ok(String::from_utf8_lossy(&line).into_owned())
    }
}

/// `FTPHandler.ftp_open` (L1533-1583) as far as the server's welcome.
///
/// PARITY (divergence): `ftplib`'s session after the welcome (`USER`, `PASS`, `TYPE`,
/// `PASV`, `RETR`) is not ported; a server that welcomes the client gets a `URLError` saying
/// so. Up to there (no host, a name that does not resolve, a refused connection, a closed
/// or refusing server) the errors are upstream's.
fn ftp_open(req: &Request) -> Result<Response, PyException> {
    let Some(host) = req.nonempty_host() else {
        return Err(url_error("ftp error: no host given"));
    };
    let (host, port) = splitport(host);
    let port: num_bigint::BigInt = match port {
        Some(p) => p.parse().unwrap_or_default(),
        None => 21.into(),
    };
    let (_, host) = splituser(host);
    let host = unquote(host);
    let ip = client::gethostbyname(&host).map_err(|e| url_error(&e.message))?;
    let stream = client::create_connection(&ip, &port).map_err(|e| url_error(&e.message))?;
    // `FTP.connect`: `self.welcome = self.getresp()`, lines read by `getline` from
    // `makefile('r', encoding='utf-8')`: universal newlines, at most 8193 characters.
    let mut fp = UniversalLines {
        stream: &stream,
        pending: None,
    };
    let mut getline = || -> Result<String, PyException> {
        let line = fp
            .readline(8193)
            .map_err(|e| url_error(&client::os_error(&e).message))?;
        if line.chars().count() > 8192 {
            return Err(url_error("got more than 8192 bytes"));
        }
        if line.is_empty() {
            // `EOFError()`, whose `str()` is empty.
            return Err(url_error(""));
        }
        Ok(line.strip_suffix('\n').unwrap_or(&line).to_owned())
    };
    let mut resp = getline()?;
    if resp.get(3..4) == Some("-") {
        let code = resp[..3].to_owned();
        loop {
            let next = getline()?;
            resp = format!("{resp}\n{next}");
            if next.get(..3) == Some(&code) && next.get(3..4) != Some("-") {
                break;
            }
        }
    }
    if !resp.starts_with(['1', '2', '3']) {
        return Err(url_error(&resp));
    }
    Err(url_error("ftp: this port does not read files over FTP"))
}

#[cfg(test)]
mod tests;
