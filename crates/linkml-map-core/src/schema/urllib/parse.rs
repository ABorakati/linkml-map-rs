//! The parts of CPython 3.12's `urllib/parse.py` that `urlopen` reaches for a schema fetch:
//! `quote`, `unquote`, `urlsplit`/`urlparse`, `urlunsplit`/`urlunparse`, `urljoin` and the
//! `_split*` helpers `urllib.request` uses. Line numbers are those of `/usr/lib/python3.12`.
//!
//! Strings are Python `str`s: a header value reaches here decoded as ISO-8859-1, so every
//! character is below U+0100.

use super::PyException;

/// `uses_relative` (parse.py L53).
const USES_RELATIVE: [&str; 20] = [
    "", "ftp", "http", "gopher", "nntp", "imap", "wais", "file", "https", "shttp", "mms",
    "prospero", "rtsp", "rtsps", "rtspu", "sftp", "svn", "svn+ssh", "ws", "wss",
];

/// `uses_netloc` (parse.py L58).
const USES_NETLOC: [&str; 27] = [
    "",
    "ftp",
    "http",
    "gopher",
    "nntp",
    "telnet",
    "imap",
    "wais",
    "file",
    "mms",
    "https",
    "shttp",
    "snews",
    "prospero",
    "rtsp",
    "rtsps",
    "rtspu",
    "rsync",
    "svn",
    "svn+ssh",
    "sftp",
    "nfs",
    "git",
    "git+ssh",
    "ws",
    "wss",
    "itms-services",
];

/// `uses_params` (parse.py L64).
const USES_PARAMS: [&str; 16] = [
    "", "ftp", "hdl", "prospero", "http", "imap", "https", "shttp", "rtsp", "rtsps", "rtspu",
    "sip", "sips", "mms", "sftp", "tel",
];

/// `_ALWAYS_SAFE` (parse.py L834): the bytes `quote` never escapes.
fn always_safe(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b"_.-~".contains(&b)
}

/// `string.punctuation`, the `safe` set `HTTPRedirectHandler` quotes a `Location` with.
pub(super) const PUNCTUATION: &str = "!\"#$%&'()*+,-./:;<=>?@[\\]^_`{|}~";

/// `quote(string, safe, encoding="iso-8859-1")` for a string of ISO-8859-1 characters (a
/// header value): every byte but ASCII letters, digits, `_.-~` and `safe` becomes `%XX`.
pub(super) fn quote_latin1(string: &str, safe: &str) -> String {
    let mut out = String::with_capacity(string.len());
    for c in string.chars() {
        // Every character of a header value is below U+0100 (it was decoded as Latin-1).
        let b = u8::try_from(u32::from(c)).unwrap_or(b'?');
        if b < 0x80 && (always_safe(b) || safe.as_bytes().contains(&b)) {
            out.push(char::from(b));
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// `unquote_to_bytes` (parse.py L640-670) of an ASCII run.
pub(super) fn unquote_to_bytes(run: &str) -> Vec<u8> {
    let mut bits = run.split('%');
    let mut res = bits.next().unwrap_or_default().as_bytes().to_vec();
    for item in bits {
        let pair = item
            .as_bytes()
            .get(..2)
            .filter(|p| p.iter().all(u8::is_ascii_hexdigit));
        match pair {
            Some(pair) => {
                let hex = std::str::from_utf8(pair).unwrap_or("00");
                res.push(u8::from_str_radix(hex, 16).unwrap_or(0));
                res.extend_from_slice(&item.as_bytes()[2..]);
            }
            None => {
                res.push(b'%');
                res.extend_from_slice(item.as_bytes());
            }
        }
    }
    res
}

/// `unquote(string)` (parse.py L688-708): `%XX` escapes inside each run of ASCII characters
/// become bytes, decoded as UTF-8 with `errors='replace'`; other characters are kept.
pub(super) fn unquote(string: &str) -> String {
    if !string.contains('%') {
        return string.to_owned();
    }
    let mut out = String::with_capacity(string.len());
    let mut run = String::new();
    for c in string.chars() {
        if c.is_ascii() {
            run.push(c);
        } else {
            if !run.is_empty() {
                out.push_str(&String::from_utf8_lossy(&unquote_to_bytes(&run)));
                run.clear();
            }
            out.push(c);
        }
    }
    if !run.is_empty() {
        out.push_str(&String::from_utf8_lossy(&unquote_to_bytes(&run)));
    }
    out
}

/// The five parts of `urlsplit` (`SplitResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SplitResult {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub query: String,
    pub fragment: String,
}

/// The six parts of `urlparse` (`ParseResult`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct ParseResult {
    pub scheme: String,
    pub netloc: String,
    pub path: String,
    pub params: String,
    pub query: String,
    pub fragment: String,
}

/// `_WHATWG_C0_CONTROL_OR_SPACE` (parse.py L89).
fn is_c0_control_or_space(c: char) -> bool {
    c <= ' '
}

fn value_error(message: impl Into<String>) -> PyException {
    PyException::new("ValueError", message)
}

/// `urlsplit(url, scheme)` (parse.py L470-523).
pub(super) fn urlsplit(url: &str, default_scheme: &str) -> Result<SplitResult, PyException> {
    let url = url.trim_start_matches(is_c0_control_or_space);
    let mut scheme = default_scheme
        .trim_matches(is_c0_control_or_space)
        .replace(['\t', '\r', '\n'], "");
    let mut url: String = url.replace(['\t', '\r', '\n'], "");
    let mut netloc = String::new();
    let mut query = String::new();
    let mut fragment = String::new();
    if let Some(i) = url.find(':')
        && i > 0
        && url.starts_with(|c: char| c.is_ascii_alphabetic())
        && url[..i]
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "+-.".contains(c))
    {
        scheme = url[..i].to_ascii_lowercase();
        url = url[i + 1..].to_owned();
    }
    if url.starts_with("//") {
        let delim = ['/', '?', '#']
            .iter()
            .filter_map(|&c| url[2..].find(c).map(|j| j + 2))
            .min()
            .unwrap_or(url.len());
        netloc = url[2..delim].to_owned();
        url = url[delim..].to_owned();
        if netloc.contains('[') != netloc.contains(']') {
            return Err(value_error("Invalid IPv6 URL"));
        }
        if netloc.contains('[') && netloc.contains(']') {
            check_bracketed_netloc(&netloc)?;
        }
    }
    if let Some((rest, frag)) = url.split_once('#') {
        fragment = frag.to_owned();
        url = rest.to_owned();
    }
    if let Some((rest, q)) = url.split_once('?') {
        query = q.to_owned();
        url = rest.to_owned();
    }
    check_netloc(&netloc)?;
    Ok(SplitResult {
        scheme,
        netloc,
        path: url,
        query,
        fragment,
    })
}

/// The characters whose NFKC form (Unicode 15.0, the frozen interpreter's) contains one of
/// `/?#@:`, found by normalising every code point with the frozen interpreter.
/// Composition never absorbs those five, so a netloc's NFKC form contains one exactly when
/// one of its characters is listed here.
const NFKC_NETLOC_BREAKERS: [char; 19] = [
    '\u{2047}', '\u{2048}', '\u{2049}', '\u{2100}', '\u{2101}', '\u{2105}', '\u{2106}', '\u{2a74}',
    '\u{fe13}', '\u{fe16}', '\u{fe55}', '\u{fe56}', '\u{fe5f}', '\u{fe6b}', '\u{ff03}', '\u{ff0f}',
    '\u{ff1a}', '\u{ff1f}', '\u{ff20}',
];

/// `_checknetloc(netloc)` (parse.py L421-437): a non-ASCII netloc whose NFKC form (with
/// `@:#?` removed first) contains one of `/?#@:` is refused.
fn check_netloc(netloc: &str) -> Result<(), PyException> {
    if netloc.chars().any(|c| NFKC_NETLOC_BREAKERS.contains(&c)) {
        return Err(value_error(format!(
            "netloc '{netloc}' contains invalid characters under NFKC normalization"
        )));
    }
    Ok(())
}

/// `_check_bracketed_netloc` (parse.py L439-456).
fn check_bracketed_netloc(netloc: &str) -> Result<(), PyException> {
    let hostname_and_port = netloc.rsplit_once('@').map_or(netloc, |(_, h)| h);
    let hostname = match hostname_and_port.split_once('[') {
        Some((before, bracketed)) => {
            if !before.is_empty() {
                return Err(value_error("Invalid IPv6 URL"));
            }
            let (hostname, port) = bracketed.split_once(']').unwrap_or((bracketed, ""));
            if !port.is_empty() && !port.starts_with(':') {
                return Err(value_error("Invalid IPv6 URL"));
            }
            hostname
        }
        None => hostname_and_port
            .split_once(':')
            .map_or(hostname_and_port, |(h, _)| h),
    };
    check_bracketed_host(hostname)
}

/// `_check_bracketed_host` (parse.py L458-467): an IPvFuture literal or an IPv6 address.
fn check_bracketed_host(hostname: &str) -> Result<(), PyException> {
    if let Some(rest) = hostname.strip_prefix('v') {
        // `re.match(r"\Av[a-fA-F0-9]+\..+\Z", hostname)`.
        let valid = rest.split_once('.').is_some_and(|(hex, tail)| {
            !hex.is_empty()
                && hex.bytes().all(|b| b.is_ascii_hexdigit())
                && !tail.is_empty()
                && !tail.contains('\n')
        });
        if !valid {
            return Err(value_error("IPvFuture address is invalid"));
        }
        return Ok(());
    }
    match ip_address(hostname) {
        Some(std::net::IpAddr::V4(_)) => Err(value_error("An IPv4 address cannot be in brackets")),
        Some(std::net::IpAddr::V6(_)) => Ok(()),
        None => Err(value_error(format!(
            "{} does not appear to be an IPv4 or IPv6 address",
            crate::pyfmt::py_repr_str(hostname)
        ))),
    }
}

/// `ipaddress.ip_address(text)`: an IPv4 address (no leading zeros) or an IPv6 address with
/// an optional `%scope` suffix.
fn ip_address(text: &str) -> Option<std::net::IpAddr> {
    if let Ok(v4) = text.parse::<std::net::Ipv4Addr>() {
        return Some(v4.into());
    }
    let addr = match text.split_once('%') {
        Some((addr, scope)) if !scope.is_empty() && !scope.contains('%') => addr,
        Some(_) => return None,
        None => text,
    };
    addr.parse::<std::net::Ipv6Addr>().ok().map(Into::into)
}

/// `urlparse(url, scheme)` (parse.py L374-402).
pub(super) fn urlparse(url: &str, default_scheme: &str) -> Result<ParseResult, PyException> {
    let split = urlsplit(url, default_scheme)?;
    let (path, params) = if USES_PARAMS.contains(&split.scheme.as_str()) && split.path.contains(';')
    {
        split_params(&split.path)
    } else {
        (split.path.clone(), String::new())
    };
    Ok(ParseResult {
        scheme: split.scheme,
        netloc: split.netloc,
        path,
        params,
        query: split.query,
        fragment: split.fragment,
    })
}

/// `_splitparams` (parse.py L404-411).
fn split_params(url: &str) -> (String, String) {
    let i = if url.contains('/') {
        let last_slash = url.rfind('/').unwrap_or(0);
        match url[last_slash..].find(';') {
            Some(j) => last_slash + j,
            None => return (url.to_owned(), String::new()),
        }
    } else {
        url.find(';').unwrap_or(url.len())
    };
    (
        url[..i].to_owned(),
        url.get(i + 1..).unwrap_or("").to_owned(),
    )
}

/// `urlunsplit` (parse.py L536-553).
pub(super) fn urlunsplit(s: &SplitResult) -> String {
    let mut url = s.path.clone();
    if !s.netloc.is_empty()
        || (!s.scheme.is_empty()
            && USES_NETLOC.contains(&s.scheme.as_str())
            && !url.starts_with("//"))
    {
        if !url.is_empty() && !url.starts_with('/') {
            url.insert(0, '/');
        }
        url = format!("//{}{url}", s.netloc);
    }
    if !s.scheme.is_empty() {
        url = format!("{}:{url}", s.scheme);
    }
    if !s.query.is_empty() {
        url = format!("{url}?{}", s.query);
    }
    if !s.fragment.is_empty() {
        url = format!("{url}#{}", s.fragment);
    }
    url
}

/// `urlunparse` (parse.py L525-534).
pub(super) fn urlunparse(p: &ParseResult) -> String {
    let path = if p.params.is_empty() {
        p.path.clone()
    } else {
        format!("{};{}", p.path, p.params)
    };
    urlunsplit(&SplitResult {
        scheme: p.scheme.clone(),
        netloc: p.netloc.clone(),
        path,
        query: p.query.clone(),
        fragment: p.fragment.clone(),
    })
}

/// `urljoin(base, url)` (parse.py L555-623).
pub(super) fn urljoin(base: &str, url: &str) -> Result<String, PyException> {
    if base.is_empty() {
        return Ok(url.to_owned());
    }
    if url.is_empty() {
        return Ok(base.to_owned());
    }
    let b = urlparse(base, "")?;
    let mut u = urlparse(url, &b.scheme)?;
    if u.scheme != b.scheme || !USES_RELATIVE.contains(&u.scheme.as_str()) {
        return Ok(url.to_owned());
    }
    if USES_NETLOC.contains(&u.scheme.as_str()) {
        if !u.netloc.is_empty() {
            return Ok(urlunparse(&u));
        }
        u.netloc = b.netloc.clone();
    }
    if u.path.is_empty() && u.params.is_empty() {
        u.path = b.path.clone();
        u.params = b.params.clone();
        if u.query.is_empty() {
            u.query = b.query.clone();
        }
        return Ok(urlunparse(&u));
    }
    let mut base_parts: Vec<&str> = b.path.split('/').collect();
    if base_parts.last().is_some_and(|last| !last.is_empty()) {
        base_parts.pop();
    }
    let segments: Vec<&str> = if u.path.starts_with('/') {
        u.path.split('/').collect()
    } else {
        let mut segments = base_parts;
        segments.extend(u.path.split('/'));
        // `segments[1:-1] = filter(None, segments[1:-1])`.
        if segments.len() > 2 {
            let last = segments.len() - 1;
            let middle: Vec<&str> = segments[1..last]
                .iter()
                .copied()
                .filter(|s| !s.is_empty())
                .collect();
            let mut joined = vec![segments[0]];
            joined.extend(middle);
            joined.push(segments[last]);
            segments = joined;
        }
        segments
    };
    let mut resolved: Vec<&str> = Vec::new();
    for seg in &segments {
        match *seg {
            ".." => {
                resolved.pop();
            }
            "." => {}
            other => resolved.push(other),
        }
    }
    if segments.last().is_some_and(|s| *s == "." || *s == "..") {
        resolved.push("");
    }
    let joined = resolved.join("/");
    u.path = if joined.is_empty() {
        "/".to_owned()
    } else {
        joined
    };
    Ok(urlunparse(&u))
}

/// `unwrap(url)` (parse.py L1074-1084): `<URL:...>` and surrounding whitespace removed.
pub(super) fn unwrap(url: &str) -> String {
    let is_space = crate::expr::pystr::is_py_space;
    let mut url = url.trim_matches(is_space);
    if url.starts_with('<') && url.ends_with('>') && url.len() >= 2 {
        url = url[1..url.len() - 1].trim_matches(is_space);
    }
    if let Some(rest) = url.strip_prefix("URL:") {
        url = rest.trim_matches(is_space);
    }
    url.to_owned()
}

/// `_splittype(url)` (parse.py L1095-1106): `re.match('([^/:]+):(.*)', url, re.DOTALL)`, the
/// scheme lowercased.
pub(super) fn splittype(url: &str) -> (Option<String>, &str) {
    match url.find([':', '/']) {
        Some(i) if i > 0 && url.as_bytes()[i] == b':' => {
            (Some(url[..i].to_lowercase()), &url[i + 1..])
        }
        _ => (None, url),
    }
}

/// `_splithost(url)` (parse.py L1116-1129): `//host[:port]/path` → host and path.
pub(super) fn splithost(url: &str) -> (Option<&str>, String) {
    let Some(rest) = url.strip_prefix("//") else {
        return (None, url.to_owned());
    };
    let end = rest.find(['/', '#', '?']).unwrap_or(rest.len());
    let (host, path) = rest.split_at(end);
    if !path.is_empty() && !path.starts_with('/') {
        return (Some(host), format!("/{path}"));
    }
    (Some(host), path.to_owned())
}

/// `_splituser(host)` (parse.py L1139-1142).
pub(super) fn splituser(host: &str) -> (Option<&str>, &str) {
    match host.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, host),
    }
}

/// `_splitpasswd(user)` (parse.py L1152-1155).
pub(super) fn splitpasswd(user: &str) -> (&str, Option<&str>) {
    match user.split_once(':') {
        Some((user, passwd)) => (user, Some(passwd)),
        None => (user, None),
    }
}

/// `_splitport(host)` (parse.py L1166-1177): `re.fullmatch('(.*):([0-9]*)', host)`, a
/// non-empty port (an empty one still comes off the host).
pub(super) fn splitport(host: &str) -> (&str, Option<&str>) {
    match host.rsplit_once(':') {
        Some((h, port)) if port.bytes().all(|b| b.is_ascii_digit()) => {
            (h, Some(port).filter(|p| !p.is_empty()))
        }
        _ => (host, None),
    }
}

/// `_splittag(url)` (parse.py L1226-1231).
pub(super) fn splittag(url: &str) -> (&str, Option<&str>) {
    match url.rsplit_once('#') {
        Some((path, tag)) => (path, Some(tag)),
        None => (url, None),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each expected value is CPython 3.12's.
    #[test]
    fn urljoin_matches_cpython() {
        for (base, url, joined) in [
            (
                "http://h/a/b/x.yaml",
                "../q/./y.yaml",
                "http://h/a/q/y.yaml",
            ),
            (
                "http://h/a/b/x.yaml",
                "y.yaml?a=b#frag",
                "http://h/a/b/y.yaml?a=b#frag",
            ),
            ("http://h/x.yaml", "1http://x/y", "http://h/1http:/x/y"),
            ("http://h/x.yaml", "//o:1/", "http://o:1/"),
            ("http://h/x.yaml", "?q=1", "http://h/x.yaml?q=1"),
            ("http://h/x.yaml", "#f", "http://h/x.yaml#f"),
            ("http://h/x", "../../../y/.", "http://h/y/"),
            ("http://h/x", "/a;p/b;q?x#y", "http://h/a;p/b;q?x#y"),
            ("http://h/x", "ftp:/x", "ftp:/x"),
            ("http://h/x", "http:y", "http://h/y"),
            ("http://h/x", "", "http://h/x"),
        ] {
            assert_eq!(urljoin(base, url).unwrap(), joined, "{base} + {url}");
        }
    }

    /// Each expected value is what the frozen upstream's `urllib.parse.urlsplit` gives.
    #[test]
    fn urlsplit_checks_the_netloc_under_nfkc_as_cpython() {
        let refused = |netloc: &str| {
            Err(format!(
                "ValueError: netloc '{netloc}' contains invalid characters under NFKC normalization"
            ))
        };
        let split = |url: &str| {
            urlsplit(url, "")
                .map(|s| (s.netloc, s.path, s.query, s.fragment))
                .map_err(|e| format!("{}: {}", e.class, e.message))
        };
        assert_eq!(split("http://a\u{2100}b/x"), refused("a\u{2100}b"));
        assert_eq!(split("http://\u{ff1a}/x"), refused("\u{ff1a}"));
        assert_eq!(
            split("http://u\u{2047}@h\u{fc}/x"),
            refused("u\u{2047}@h\u{fc}")
        );
        assert_eq!(split("http://x\u{2100}y?\u{ff1a}"), refused("x\u{2100}y"));
        assert_eq!(
            split("http://\u{2100}\u{301}/x"),
            refused("\u{2100}\u{301}")
        );
        assert_eq!(
            split("http://[::1]\u{2100}/x"),
            Err("ValueError: Invalid IPv6 URL".to_owned())
        );
        assert_eq!(
            split("http://h\u{fc}:\u{ff10}/x?q#f"),
            Ok((
                "h\u{fc}:\u{ff10}".to_owned(),
                "/x".to_owned(),
                "q".to_owned(),
                "f".to_owned()
            ))
        );
    }

    #[test]
    fn urlsplit_rejects_bad_brackets_as_cpython() {
        for (url, message) in [
            ("http://[::1/y", "Invalid IPv6 URL"),
            (
                "http://[127.0.0.1]/y",
                "An IPv4 address cannot be in brackets",
            ),
            (
                "http://[zz]/y",
                "'zz' does not appear to be an IPv4 or IPv6 address",
            ),
            ("http://x[::1]/y", "Invalid IPv6 URL"),
            ("http://[::1]x/y", "Invalid IPv6 URL"),
            ("http://[v1x]/y", "IPvFuture address is invalid"),
        ] {
            assert_eq!(urlsplit(url, "").unwrap_err().message, message, "{url}");
        }
        assert!(urlsplit("http://[::1%eth0]:8/y", "").is_ok());
        assert!(urlsplit("http://[v1f.x]/y", "").is_ok());
    }

    #[test]
    fn quote_unquote_and_splitters() {
        assert_eq!(quote_latin1("/a b\u{e9}%2F", PUNCTUATION), "/a%20b%E9%2F");
        assert_eq!(unquote("a%0Ab%e9%zz%"), "a\nb\u{fffd}%zz%");
        assert_eq!(unquote("caf%C3%A9"), "caf\u{e9}");
        assert_eq!(splittype("HTTP://x"), (Some("http".to_owned()), "//x"));
        assert_eq!(splittype("/a:b"), (None, "/a:b"));
        assert_eq!(splithost("//h:1?q"), (Some("h:1"), "/?q".to_owned()));
        // `re.fullmatch("(.*):([0-9]*)", "h:")` matches: the host loses its colon.
        assert_eq!(splitport("h:"), ("h", None));
        assert_eq!(splitport("h:08"), ("h", Some("08")));
        assert_eq!(unwrap(" <URL: http://x > "), "http://x");
    }
}
