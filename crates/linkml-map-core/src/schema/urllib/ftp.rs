//! `FTPHandler.ftp_open` (`urllib/request.py` L1533-1583), the `ftpwrapper` it opens
//! (L2410-2489) and the parts of CPython 3.12's `ftplib.FTP` a fetch reaches (`connect`,
//! `login`, `cwd`, `pwd`, `voidcmd`, `sendcmd`, `ntransfercmd` in passive mode, `getline`,
//! `getmultiline`, `getresp`, `voidresp`, `parse150`, `parse227`, `parse257`), as the
//! distribution's `/usr/lib/python3.12/ftplib.py` has them: its `makepasv` connects the data
//! channel to the control connection's peer, not to the address the `227` reply names.
//!
//! The control connection is read as `sock.makefile('r', encoding='utf-8')` reads it
//! ([`TextReader`]); the data connection as `conn.makefile('rb')`.

use std::io::Read as _;
use std::net::TcpStream;

use num_bigint::BigInt;

use super::client::{self, BufferedReader};
use super::parse::{splitport, splituser, unquote};
use super::{PyException, Request, url_error};

/// `ftplib.MAXLINE`.
const MAXLINE: usize = 8192;
/// `TextIOWrapper._CHUNK_SIZE`: the most one `read1` (one `recv`) of the control connection
/// hands the decoder.
const CHUNK_SIZE: usize = 8192;
/// `ftplib.FTP_PORT`.
const FTP_PORT: u16 = 21;

/// `ftplib.all_errors`: `ftplib.Error` (and its subclasses), `OSError` (`URLError` among
/// them) and `EOFError`.
fn is_all_error(e: &PyException) -> bool {
    e.class.starts_with("ftplib.")
        || e.class == "EOFError"
        || e.class == "urllib.error.URLError"
        || super::is_os_error(e)
}

/// `int(digits)` of a string of ASCII digits: CPython refuses more than 4300 of them.
fn int_digits(digits: &str) -> Result<BigInt, PyException> {
    if digits.len() > 4300 {
        return Err(PyException::new(
            "ValueError",
            format!(
                "Exceeds the limit (4300 digits) for integer string conversion: value has {} \
                 digits; use sys.set_int_max_str_digits() to increase the limit",
                digits.len()
            ),
        ));
    }
    Ok(digits.parse().unwrap_or_default())
}

/// The text-mode file `sock.makefile('r', encoding='utf-8')` returns: a `TextIOWrapper`
/// (universal newlines, translated to `\n`) over the socket. Each chunk it reads is one
/// `recv` of at most [`CHUNK_SIZE`] bytes, decoded at once by the incremental UTF-8 decoder,
/// so a byte that is not UTF-8 raises `UnicodeDecodeError` (its position counted within the
/// undecoded bytes of that chunk) as soon as its chunk arrives, whichever line it is in.
struct TextReader {
    stream: TcpStream,
    /// The incremental decoder's buffer: an incomplete sequence at the end of a chunk.
    undecoded: Vec<u8>,
    /// `IncrementalNewlineDecoder.pendingcr`: a chunk ended with `\r`.
    pendingcr: bool,
    /// Decoded characters not yet returned.
    decoded: Vec<char>,
    pos: usize,
    eof: bool,
}

impl TextReader {
    fn new(stream: TcpStream) -> Self {
        Self {
            stream,
            undecoded: Vec::new(),
            pendingcr: false,
            decoded: Vec::new(),
            pos: 0,
            eof: false,
        }
    }

    /// `_textiowrapper_read_chunk`: one `recv`, decoded (`final` at the end of the stream)
    /// and its newlines translated.
    fn read_chunk(&mut self) -> Result<(), PyException> {
        let mut buf = vec![0u8; CHUNK_SIZE];
        let n = loop {
            match (&self.stream).read(&mut buf) {
                Ok(n) => break n,
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(e) => return Err(client::os_error(&e)),
            }
        };
        let last = n == 0;
        self.undecoded.extend_from_slice(&buf[..n]);
        let consumed = match std::str::from_utf8(&self.undecoded) {
            Ok(_) => self.undecoded.len(),
            // An incomplete sequence at the end waits for the next chunk.
            Err(e) if !last && e.error_len().is_none() => e.valid_up_to(),
            Err(_) => {
                return Err(super::codecs::decode_utf8(&self.undecoded)
                    .err()
                    .unwrap_or_else(|| PyException::new("UnicodeDecodeError", "")));
            }
        };
        let mut out: String = String::from_utf8_lossy(&self.undecoded[..consumed]).into_owned();
        self.undecoded.drain(..consumed);
        // `IncrementalNewlineDecoder.decode` with `translate=True`.
        if self.pendingcr && (!out.is_empty() || last) {
            out.insert(0, '\r');
            self.pendingcr = false;
        }
        if !last && out.ends_with('\r') {
            out.pop();
            self.pendingcr = true;
        }
        let out = out.replace("\r\n", "\n").replace('\r', "\n");
        self.decoded.drain(..self.pos);
        self.pos = 0;
        self.decoded.extend(out.chars());
        self.eof = last;
        Ok(())
    }

    /// `readline(limit)`: through the first `\n`, at most `limit` characters, or what is left
    /// at the end of the stream.
    fn readline(&mut self, limit: usize) -> Result<String, PyException> {
        let mut line = String::new();
        let mut count = 0;
        loop {
            while count < limit && self.pos < self.decoded.len() {
                let c = self.decoded[self.pos];
                self.pos += 1;
                line.push(c);
                count += 1;
                if c == '\n' {
                    return Ok(line);
                }
            }
            if count >= limit || self.eof {
                return Ok(line);
            }
            self.read_chunk()?;
        }
    }
}

/// `ftplib.FTP` once connected.
struct Ftp {
    file: TextReader,
    /// `self.sock.getpeername()[0]`.
    peer: String,
}

fn reply_error(class: &'static str, resp: &str) -> PyException {
    PyException::new(class, resp)
}

impl Ftp {
    /// `connect(host, port)` (ftplib.py L139-163): the connection and the welcome.
    fn connect(host: &str, port: &BigInt) -> Result<Self, PyException> {
        let stream = client::create_connection(host, port)?;
        let peer = stream
            .peer_addr()
            .map(|a| a.ip().to_string())
            .map_err(|e| client::os_error(&e))?;
        let mut ftp = Self {
            file: TextReader::new(stream),
            peer,
        };
        ftp.getresp()?;
        Ok(ftp)
    }

    /// `putline(line)` (L188-194): no `\r` or `\n` inside, sent as UTF-8.
    fn putline(&mut self, line: &str) -> Result<(), PyException> {
        if line.contains(['\r', '\n']) {
            return Err(PyException::new(
                "ValueError",
                "an illegal newline character should not be contained",
            ));
        }
        let data = format!("{line}\r\n");
        std::io::Write::write_all(&mut &self.file.stream, data.as_bytes())
            .map_err(|e| client::os_error(&e))
    }

    /// `getline()` (L203-218).
    fn getline(&mut self) -> Result<String, PyException> {
        let line = self.file.readline(MAXLINE + 1)?;
        if line.chars().count() > MAXLINE {
            return Err(PyException::new(
                "ftplib.Error",
                format!("got more than {MAXLINE} bytes"),
            ));
        }
        if line.is_empty() {
            return Err(PyException::new("EOFError", ""));
        }
        let line = line
            .strip_suffix("\r\n")
            .or_else(|| line.strip_suffix(['\r', '\n']))
            .unwrap_or(&line);
        Ok(line.to_owned())
    }

    /// `getmultiline()` (L224-235).
    fn getmultiline(&mut self) -> Result<String, PyException> {
        let mut line = self.getline()?;
        if line.get(3..4) == Some("-") {
            let code: String = line.chars().take(3).collect();
            loop {
                let next = self.getline()?;
                line = format!("{line}\n{next}");
                if next.chars().take(3).collect::<String>() == code && next.get(3..4) != Some("-") {
                    break;
                }
            }
        }
        Ok(line)
    }

    /// `getresp()` (L239-251).
    fn getresp(&mut self) -> Result<String, PyException> {
        let resp = self.getmultiline()?;
        match resp.chars().next() {
            Some('1' | '2' | '3') => Ok(resp),
            Some('4') => Err(reply_error("ftplib.error_temp", &resp)),
            Some('5') => Err(reply_error("ftplib.error_perm", &resp)),
            _ => Err(reply_error("ftplib.error_proto", &resp)),
        }
    }

    /// `voidresp()` (L253-258).
    fn voidresp(&mut self) -> Result<String, PyException> {
        let resp = self.getresp()?;
        if !resp.starts_with('2') {
            return Err(reply_error("ftplib.error_reply", &resp));
        }
        Ok(resp)
    }

    /// `sendcmd(cmd)` (L281-284).
    fn sendcmd(&mut self, cmd: &str) -> Result<String, PyException> {
        self.putline(cmd)?;
        self.getresp()
    }

    /// `voidcmd(cmd)` (L286-289).
    fn voidcmd(&mut self, cmd: &str) -> Result<String, PyException> {
        self.putline(cmd)?;
        self.voidresp()
    }

    /// `makepasv()`: `PASV`, and the port the `227` reply names on the control connection's
    /// peer.
    fn makepasv(&mut self) -> Result<(String, BigInt), PyException> {
        let resp = self.sendcmd("PASV")?;
        let port = parse227(&resp)?;
        Ok((self.peer.clone(), port))
    }

    /// `ntransfercmd(cmd)` in passive mode (L346-369): the data connection (made before the
    /// command is sent, and closed if it fails) and the `parse150` size.
    fn ntransfercmd(&mut self, cmd: &str) -> Result<(TcpStream, Option<BigInt>), PyException> {
        let (host, port) = self.makepasv()?;
        let conn = client::create_connection(&host, &port)?;
        let mut resp = self.sendcmd(cmd)?;
        if resp.starts_with('2') {
            resp = self.getresp()?;
        }
        if !resp.starts_with('1') {
            return Err(reply_error("ftplib.error_reply", &resp));
        }
        let size = if resp.starts_with("150") {
            parse150(&resp)?
        } else {
            None
        };
        Ok((conn, size))
    }

    /// `login(user, passwd)` (L402-427).
    fn login(&mut self, user: &str, passwd: &str) -> Result<(), PyException> {
        let user = if user.is_empty() { "anonymous" } else { user };
        let mut passwd = passwd.to_owned();
        if user == "anonymous" && (passwd.is_empty() || passwd == "-") {
            passwd.push_str("anonymous@");
        }
        let mut resp = self.sendcmd(&format!("USER {user}"))?;
        if resp.starts_with('3') {
            resp = self.sendcmd(&format!("PASS {passwd}"))?;
        }
        if resp.starts_with('3') {
            resp = self.sendcmd("ACCT ")?;
        }
        if !resp.starts_with('2') {
            return Err(reply_error("ftplib.error_reply", &resp));
        }
        Ok(())
    }

    /// `cwd(dirname)` (L615-626): `..` is `CDUP` unless the server answers `500`.
    fn cwd(&mut self, dirname: &str) -> Result<(), PyException> {
        if dirname == ".." {
            match self.voidcmd("CDUP") {
                Ok(_) => return Ok(()),
                Err(e) if e.class == "ftplib.error_perm" && e.message.get(..3) == Some("500") => {}
                Err(e) => return Err(e),
            }
        }
        let dirname = if dirname.is_empty() { "." } else { dirname };
        self.voidcmd(&format!("CWD {dirname}")).map(|_| ())
    }

    /// `pwd()` (L644-651).
    fn pwd(&mut self) -> Result<String, PyException> {
        let resp = self.voidcmd("PWD")?;
        if !resp.starts_with("257") {
            return Ok(String::new());
        }
        Ok(parse257(&resp))
    }
}

/// `parse150(resp)` (L792-807): the size in `150 ... (N bytes)` (case-insensitive, on the
/// first line, the last such group), `int()`ed.
fn parse150(resp: &str) -> Result<Option<BigInt>, PyException> {
    // `re.compile(r"150 .* \((\d+) bytes\)", re.IGNORECASE | re.ASCII).match(resp)`: `.`
    // stops at a newline, and the greedy `.*` takes the last match on the first line.
    let first = resp.split('\n').next().unwrap_or_default();
    let Some(rest) = first.strip_prefix("150 ") else {
        return Ok(None);
    };
    let bytes = rest.as_bytes();
    for start in (0..bytes.len()).rev() {
        let Some(tail) = bytes[start..].strip_prefix(b" (") else {
            continue;
        };
        let digits = tail.iter().take_while(|b| b.is_ascii_digit()).count();
        if digits > 0
            && tail[digits..].len() >= 7
            && tail[digits..7 + digits].eq_ignore_ascii_case(b" bytes)")
        {
            let digits = std::str::from_utf8(&tail[..digits]).unwrap_or_default();
            return int_digits(digits).map(Some);
        }
    }
    Ok(None)
}

/// `parse227(resp)` (L812-829): the port of the first `h1,h2,h3,h4,p1,p2` in the reply
/// (`(p1 << 8) + p2`; the address itself is not used).
fn parse227(resp: &str) -> Result<BigInt, PyException> {
    if resp.get(..3) != Some("227") {
        return Err(reply_error("ftplib.error_reply", resp));
    }
    let bytes = resp.as_bytes();
    // `re.compile(r'(\d+),(\d+),(\d+),(\d+),(\d+),(\d+)', re.ASCII).search(resp)`.
    for start in 0..bytes.len() {
        let mut groups: Vec<&[u8]> = Vec::with_capacity(6);
        let mut i = start;
        while groups.len() < 6 {
            let len = bytes[i..].iter().take_while(|b| b.is_ascii_digit()).count();
            if len == 0 {
                break;
            }
            groups.push(&bytes[i..i + len]);
            i += len;
            if groups.len() < 6 {
                if bytes.get(i) != Some(&b',') {
                    break;
                }
                i += 1;
            }
        }
        if groups.len() == 6 {
            let mut numbers = Vec::with_capacity(6);
            for g in groups {
                numbers.push(int_digits(std::str::from_utf8(g).unwrap_or_default())?);
            }
            return Ok((&numbers[4] << 8) + &numbers[5]);
        }
    }
    Err(reply_error("ftplib.error_proto", resp))
}

/// `parse257(resp)` for a reply starting `257` (L852-873): the quoted directory name, `""`
/// standing for `"`; empty when the name is not quoted.
fn parse257(resp: &str) -> String {
    let chars: Vec<char> = resp.chars().collect();
    if chars.get(3..5) != Some(&[' ', '"'][..]) {
        return String::new();
    }
    let mut dirname = String::new();
    let mut i = 5;
    while i < chars.len() {
        let c = chars[i];
        i += 1;
        if c == '"' {
            if i >= chars.len() || chars[i] != '"' {
                break;
            }
            i += 1;
        }
        dirname.push(c);
    }
    dirname
}

/// `ftpwrapper(user, passwd, host, port, dirs, persistent=False)`.
pub(super) struct FtpWrapper {
    user: String,
    passwd: String,
    host: String,
    port: BigInt,
    dirs: Vec<String>,
    ftp: Option<Ftp>,
    /// Set once a transfer has started: closing the file then reads its final reply.
    busy: bool,
}

impl FtpWrapper {
    fn new(
        user: String,
        passwd: String,
        host: String,
        port: BigInt,
        dirs: Vec<String>,
    ) -> Result<Self, PyException> {
        let mut fw = Self {
            user,
            passwd,
            host,
            port,
            dirs,
            ftp: None,
            busy: false,
        };
        fw.init()?;
        Ok(fw)
    }

    /// `init()` (L2429-2436): a new connection (the old one is dropped first), the login and
    /// `cwd('/'.join(dirs))`.
    fn init(&mut self) -> Result<(), PyException> {
        self.busy = false;
        self.ftp = None;
        // `FTP.connect`: a port that is not positive leaves `FTP_PORT`.
        let port = if self.port > BigInt::from(0) {
            self.port.clone()
        } else {
            BigInt::from(FTP_PORT)
        };
        let ftp = self.ftp.insert(Ftp::connect(&self.host, &port)?);
        ftp.login(&self.user, &self.passwd)?;
        ftp.cwd(&self.dirs.join("/"))
    }

    fn ftp(&mut self) -> &mut Ftp {
        self.ftp.as_mut().expect("ftpwrapper.init connected")
    }

    /// `retrfile(file, type)` (L2438-2480): `RETR file`, or, when the server refuses it with
    /// `550` (or there is no file name), a listing of the file or directory.
    fn retrfile(&mut self, file: &str, type_: &str) -> Result<TcpStream, PyException> {
        let (cmd, isdir) = if type_ == "d" || type_ == "D" {
            ("TYPE A".to_owned(), true)
        } else {
            (format!("TYPE {type_}"), false)
        };
        if let Err(e) = self.ftp().voidcmd(&cmd) {
            if !is_all_error(&e) {
                return Err(e);
            }
            self.init()?;
            self.ftp().voidcmd(&cmd)?;
        }
        let mut conn = None;
        if !file.is_empty() && !isdir {
            match self.ftp().ntransfercmd(&format!("RETR {file}")) {
                Ok((c, _size)) => conn = Some(c),
                Err(e) if e.class == "ftplib.error_perm" => {
                    if e.message.get(..3) != Some("550") {
                        return Err(url_error(&format!("ftp error: {}", e.message)));
                    }
                }
                Err(e) => return Err(e),
            }
        }
        let conn = match conn {
            Some(conn) => conn,
            None => {
                self.ftp().voidcmd("TYPE A")?;
                let cmd = if file.is_empty() {
                    "LIST".to_owned()
                } else {
                    let pwd = self.ftp().pwd()?;
                    let tried = match self.ftp().cwd(file) {
                        Err(e) if e.class == "ftplib.error_perm" => Err(url_error(&format!(
                            "ftp error: error_perm({})",
                            crate::pyfmt::py_repr_str(&e.message)
                        ))),
                        other => other,
                    };
                    // `finally: self.ftp.cwd(pwd)`, whose own failure wins.
                    self.ftp().cwd(&pwd)?;
                    tried?;
                    format!("LIST {file}")
                };
                self.ftp().ntransfercmd(&cmd)?.0
            }
        };
        self.busy = true;
        Ok(conn)
    }

    /// `endtransfer()` (L2482-2489), which the file's close hook runs: the transfer's final
    /// reply, `ftplib.all_errors` ignored.
    fn endtransfer(&mut self) -> Result<(), PyException> {
        if !self.busy {
            return Ok(());
        }
        self.busy = false;
        match self.ftp().voidresp() {
            Err(e) if !is_all_error(&e) => Err(e),
            _ => Ok(()),
        }
    }
}

/// The file `FTPHandler` hands back: `addclosehook(conn.makefile('rb'), fw.file_close)`.
pub(super) struct FtpBody {
    data: BufferedReader<TcpStream>,
    wrapper: FtpWrapper,
}

impl FtpBody {
    /// `read(amt)` of the data connection.
    pub(super) fn read(&mut self, amt: Option<usize>) -> Result<Vec<u8>, PyException> {
        match amt {
            Some(n) => self.data.read(n),
            None => self.data.read_all(),
        }
        .map_err(|e| client::os_error(&e))
    }

    /// `close()`: the hook (`file_close`: `endtransfer`, then the control connection closed
    /// without `QUIT`), then the data connection.
    pub(super) fn close(mut self) -> Result<(), PyException> {
        let result = self.wrapper.endtransfer();
        drop(self.wrapper);
        drop(self.data);
        result
    }
}

/// `_splitattr(url)` (parse.py L1194-1198).
fn splitattr(url: &str) -> (&str, Vec<&str>) {
    let mut words = url.split(';');
    let path = words.next().unwrap_or_default();
    (path, words.collect())
}

/// `FTPHandler.ftp_open(req)`.
pub(super) fn ftp_open(req: &Request) -> Result<FtpBody, PyException> {
    let Some(host) = req.nonempty_host() else {
        return Err(url_error("ftp error: no host given"));
    };
    let (host, port) = splitport(host);
    let port = match port {
        Some(p) => int_digits(p)?,
        None => BigInt::from(FTP_PORT),
    };
    let (user, host) = splituser(host);
    let (user, passwd) = match user {
        Some(u) => {
            let (user, passwd) = super::parse::splitpasswd(u);
            (user, passwd.unwrap_or_default())
        }
        None => ("", ""),
    };
    let host = unquote(host);
    let host = client::gethostbyname(&host).map_err(|e| {
        if super::is_os_error(&e) {
            url_error(&e.message)
        } else {
            e
        }
    })?;
    let (path, attrs) = splitattr(&req.selector);
    let mut dirs: Vec<String> = path.split('/').map(unquote).collect();
    let file = dirs.pop().unwrap_or_default();
    if dirs.first().is_some_and(String::is_empty) {
        dirs.remove(0);
    }
    let opened = (|| {
        let mut wrapper = FtpWrapper::new(user.to_owned(), passwd.to_owned(), host, port, dirs)?;
        let mut type_ = if file.is_empty() { "D" } else { "I" }.to_owned();
        for attr in attrs {
            // `_splitvalue(attr)`.
            if let Some((name, value)) = attr.split_once('=')
                && name.eq_ignore_ascii_case("type")
                && ["a", "A", "i", "I", "d", "D"].contains(&value)
            {
                type_ = value.to_uppercase();
            }
        }
        let conn = wrapper.retrfile(&file, &type_)?;
        Ok(FtpBody {
            data: BufferedReader::new(conn),
            wrapper,
        })
    })();
    // `except ftplib.all_errors as exp: raise URLError(exp) from exp`.
    opened.map_err(|e: PyException| {
        if is_all_error(&e) {
            url_error(&e.message)
        } else {
            e
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replies_parse_as_ftplib_parses_them() {
        assert_eq!(parse257("257 \"/a\"\"b\" is cwd"), "/a\"b");
        assert_eq!(parse257("257 /x"), "");
        assert_eq!(parse257("257 \"/open"), "/open");
        assert_eq!(
            parse227("227 (1,2,3,4,5,6)").unwrap(),
            BigInt::from(5 * 256 + 6)
        );
        assert_eq!(
            parse227("227 x9 (227,0,0,1,1,2),5").unwrap(),
            BigInt::from(258)
        );
        assert_eq!(
            parse227("227 1,2,3,4,5").unwrap_err().class,
            "ftplib.error_proto"
        );
        assert_eq!(
            parse227("200 (1,2,3,4,5,6)").unwrap_err().class,
            "ftplib.error_reply"
        );
        assert_eq!(
            parse150("150 a (12 bytes) (34 BYTES)").unwrap(),
            Some(BigInt::from(34))
        );
        assert_eq!(parse150("150 (12 bytes)").unwrap(), None);
        assert_eq!(parse150("150  (12 bytes)").unwrap(), Some(BigInt::from(12)));
        assert_eq!(parse150("150 x\n (12 bytes)").unwrap(), None);
        assert_eq!(parse150("125 x (12 bytes)").unwrap(), None);
    }
}
