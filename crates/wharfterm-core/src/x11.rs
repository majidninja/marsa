//! The local X server behind `DISPLAY`, for X11 forwarding over SSH.
//!
//! `DISPLAY` reads `[host]:number[.screen]`. With no host (or `unix`) the
//! server is on this machine: its Unix socket `/tmp/.X11-unix/X<number>`
//! on Linux and macOS, TCP port `6000 + number` on loopback on Windows
//! (VcXsrv, Xming). macOS XQuartz also sets a socket path as the host
//! (`/private/tmp/com.apple.launchd.../org.xquartz:0`). Any other host is
//! reached over TCP at `6000 + number`.

use std::path::PathBuf;

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

/// The first TCP port of X displays: display `n` listens on `6000 + n`.
pub const TCP_BASE: u16 = 6000;

/// Where an X server listens.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Address {
    /// A Unix socket (Linux, macOS).
    Unix(PathBuf),
    Tcp {
        host: String,
        port: u16,
    },
}

/// A parsed `DISPLAY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Display {
    pub address: Address,
    pub number: u16,
    pub screen: u32,
}

/// Read a `DISPLAY` value. `None` for one this cannot use: empty, no
/// display number, DECnet (`host::0`), or a number past the TCP range.
pub fn parse(display: &str) -> Option<Display> {
    let (host, rest) = display.trim().rsplit_once(':')?;
    if host.ends_with(':') {
        return None; // DECnet
    }
    let (number, screen) = match rest.split_once('.') {
        Some((number, screen)) => (number, screen.parse().ok()?),
        None => (rest, 0),
    };
    let number: u16 = number.parse().ok()?;
    let port = TCP_BASE.checked_add(number)?;
    let address = match host {
        "" | "unix" => local(number),
        // The file's name has the number in it.
        path if path.starts_with('/') => Address::Unix(PathBuf::from(format!("{path}:{number}"))),
        host => {
            let host = host.trim_start_matches('[').trim_end_matches(']');
            Address::Tcp { host: host.to_owned(), port }
        }
    };
    Some(Display { address, number, screen })
}

/// The address of local display `number` on this platform.
#[cfg(unix)]
fn local(number: u16) -> Address {
    Address::Unix(PathBuf::from(format!("/tmp/.X11-unix/X{number}")))
}

/// The address of local display `number` on this platform.
#[cfg(not(unix))]
fn local(number: u16) -> Address {
    Address::Tcp { host: "127.0.0.1".to_owned(), port: TCP_BASE + number }
}

/// A connection to an X server.
pub trait Stream: AsyncRead + AsyncWrite + Unpin + Send {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send> Stream for T {}

/// Connect to the X server at `address`.
pub async fn connect(address: &Address) -> std::io::Result<Box<dyn Stream>> {
    match address {
        Address::Tcp { host, port } => {
            let tcp = tokio::net::TcpStream::connect((host.as_str(), *port)).await?;
            tcp.set_nodelay(true)?;
            Ok(Box::new(tcp))
        }
        Address::Unix(path) => connect_unix(path).await,
    }
}

#[cfg(unix)]
async fn connect_unix(path: &std::path::Path) -> std::io::Result<Box<dyn Stream>> {
    Ok(Box::new(tokio::net::UnixStream::connect(path).await?))
}

#[cfg(not(unix))]
async fn connect_unix(path: &std::path::Path) -> std::io::Result<Box<dyn Stream>> {
    let message = format!("{}: Unix sockets are not available here", path.display());
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, message))
}

/// The only X authorization protocol carried through a forward.
pub const MIT_MAGIC_COOKIE: &str = "MIT-MAGIC-COOKIE-1";

/// `.Xauthority` address families (Xauth.h).
const FAMILY_INTERNET: u16 = 0;
const FAMILY_INTERNET6: u16 = 6;
const FAMILY_LOCAL: u16 = 256;
const FAMILY_WILD: u16 = 65535;

/// One entry of an `.Xauthority` file. `Debug` leaves the cookie out.
#[derive(Clone, PartialEq, Eq)]
pub struct AuthEntry {
    pub family: u16,
    /// A host name (local family) or address bytes (Internet families).
    pub address: Vec<u8>,
    /// The display number as text; empty matches any.
    pub number: String,
    /// The protocol, such as [`MIT_MAGIC_COOKIE`].
    pub name: String,
    pub data: Vec<u8>,
}

impl AuthEntry {
    /// The MIT cookie `data` for display `number`, from any address.
    pub fn for_any_host(number: u16, data: Vec<u8>) -> AuthEntry {
        let (number, name) = (number.to_string(), MIT_MAGIC_COOKIE.to_owned());
        AuthEntry { family: FAMILY_WILD, address: Vec::new(), number, name, data }
    }

    /// The entry as it stands in an `.Xauthority` file.
    pub fn to_bytes(&self) -> Vec<u8> {
        let mut out = self.family.to_be_bytes().to_vec();
        for field in [&self.address[..], self.number.as_bytes(), self.name.as_bytes(), &self.data] {
            // Names and cookies are short.
            out.extend((field.len() as u16).to_be_bytes());
            out.extend(field);
        }
        out
    }
}

impl std::fmt::Debug for AuthEntry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AuthEntry")
            .field("family", &self.family)
            .field("address", &String::from_utf8_lossy(&self.address))
            .field("number", &self.number)
            .field("name", &self.name)
            .field("data", &format_args!("<{} bytes>", self.data.len()))
            .finish()
    }
}

/// The entries of an `.Xauthority` file, up to the first one cut short.
pub fn parse_xauthority(mut bytes: &[u8]) -> Vec<AuthEntry> {
    fn field<'a>(bytes: &mut &'a [u8]) -> Option<&'a [u8]> {
        let (len, rest) = bytes.split_first_chunk::<2>()?;
        let (value, rest) = rest.split_at_checked(usize::from(u16::from_be_bytes(*len)))?;
        *bytes = rest;
        Some(value)
    }
    fn entry(bytes: &mut &[u8]) -> Option<AuthEntry> {
        let (family, rest) = bytes.split_first_chunk::<2>()?;
        *bytes = rest;
        let family = u16::from_be_bytes(*family);
        let address = field(bytes)?.to_vec();
        let number = String::from_utf8_lossy(field(bytes)?).into_owned();
        let name = String::from_utf8_lossy(field(bytes)?).into_owned();
        let data = field(bytes)?.to_vec();
        Some(AuthEntry { family, address, number, name, data })
    }
    std::iter::from_fn(|| entry(&mut bytes)).collect()
}

/// Where the X authority file is: `$XAUTHORITY`, else `.Xauthority` in
/// the home directory.
pub fn xauthority_path() -> Option<PathBuf> {
    match std::env::var_os("XAUTHORITY") {
        Some(path) if !path.is_empty() => Some(PathBuf::from(path)),
        _ => directories::BaseDirs::new().map(|dirs| dirs.home_dir().join(".Xauthority")),
    }
}

/// The MIT cookie for `display` among `entries`, as Xlib picks it: the
/// first entry for this display number (or any number) whose address is
/// this machine (`hostname`, when known, for local displays), the
/// display's IP address, or any address (the wild family).
pub fn cookie_for(
    entries: &[AuthEntry],
    display: &Display,
    hostname: Option<&str>,
) -> Option<Vec<u8>> {
    let local = match &display.address {
        Address::Unix(_) => true,
        Address::Tcp { host, .. } => matches!(host.as_str(), "localhost" | "127.0.0.1" | "::1"),
    };
    let ip = match &display.address {
        Address::Tcp { host, .. } => host.parse::<std::net::IpAddr>().ok(),
        Address::Unix(_) => None,
    };
    let number = display.number.to_string();
    let address_matches = |entry: &AuthEntry| match entry.family {
        FAMILY_WILD => true,
        FAMILY_LOCAL => local && hostname.is_none_or(|name| entry.address == name.as_bytes()),
        FAMILY_INTERNET | FAMILY_INTERNET6 => match ip {
            Some(std::net::IpAddr::V4(ip)) => entry.address == ip.octets(),
            Some(std::net::IpAddr::V6(ip)) => entry.address == ip.octets(),
            None => false,
        },
        _ => false,
    };
    entries
        .iter()
        .filter(|entry| entry.name == MIT_MAGIC_COOKIE)
        .filter(|entry| entry.number.is_empty() || entry.number == number)
        .find(|entry| address_matches(entry))
        .map(|entry| entry.data.clone())
}

/// Bytes after `len` bytes of padding to a multiple of four.
fn padded(len: usize) -> usize {
    len.div_ceil(4) * 4
}

/// The X client's setup packet: the 12-byte header, the authorization
/// protocol name and data, each padded to four bytes.
async fn read_setup<S: AsyncRead + Unpin>(stream: &mut S) -> std::io::Result<Vec<u8>> {
    let mut setup = vec![0u8; 12];
    stream.read_exact(&mut setup).await?;
    let (name, data) = setup_lengths(&setup)?;
    setup.resize(12 + padded(name) + padded(data), 0);
    stream.read_exact(&mut setup[12..]).await?;
    Ok(setup)
}

/// The lengths of the authorization name and data in a setup header, in
/// the byte order the client chose (`B`: big-endian, `l`: little-endian).
fn setup_lengths(header: &[u8]) -> std::io::Result<(usize, usize)> {
    let read: fn([u8; 2]) -> u16 = match header[0] {
        b'B' => u16::from_be_bytes,
        b'l' => u16::from_le_bytes,
        _ => return Err(refused("not an X11 setup packet")),
    };
    let name = read([header[6], header[7]]);
    let data = read([header[8], header[9]]);
    Ok((usize::from(name), usize::from(data)))
}

fn refused(why: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::PermissionDenied, format!("X11: {why}"))
}

/// The setup packet with the `fake` MIT cookie replaced by `real`, or with
/// no authorization when there is no real cookie. Refused unless the packet
/// carries exactly the fake cookie.
fn swap_cookie(setup: &[u8], fake: &[u8], real: Option<&[u8]>) -> std::io::Result<Vec<u8>> {
    let (name_len, data_len) = setup_lengths(setup)?;
    let name = &setup[12..12 + name_len];
    let data_at = 12 + padded(name_len);
    let data = &setup[data_at..data_at + data_len];
    // Every byte is compared, whatever the first difference.
    let same =
        data.len() == fake.len() && data.iter().zip(fake).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
    if name != MIT_MAGIC_COOKIE.as_bytes() || !same {
        return Err(refused("the client did not present the forwarded cookie"));
    }
    let (name, data): (&[u8], &[u8]) = match real {
        Some(real) => (MIT_MAGIC_COOKIE.as_bytes(), real),
        None => (&[], &[]),
    };
    let lengths = [u16::try_from(name.len()), u16::try_from(data.len())];
    let [Ok(name_len), Ok(data_len)] = lengths else { return Err(refused("cookie too long")) };
    let write: fn(u16) -> [u8; 2] =
        if setup[0] == b'B' { u16::to_be_bytes } else { u16::to_le_bytes };
    let mut out = setup[..6].to_vec();
    out.extend(write(name_len));
    out.extend(write(data_len));
    out.extend(&setup[10..12]);
    for field in [name, data] {
        out.extend(field);
        out.resize(out.len() + padded(field.len()) - field.len(), 0);
    }
    Ok(out)
}

/// X11 forwarding for one SSH connection: the server is given a random
/// fake cookie; only X clients presenting it are carried to the local
/// display, which sees the real cookie instead.
///
/// The forwarding is trusted, as with `ssh -Y` (and `ssh -X` on systems
/// that set `ForwardX11Trusted`, such as Debian's): a forwarded program
/// has the rights of any program on the display, so it can read the keys
/// typed into other windows and look at them. It is for servers the
/// person trusts; the untrusted kind (the X SECURITY extension) is not
/// done here. `Debug` leaves
/// both cookies out.
#[derive(Clone)]
pub struct Forwarding {
    pub display: Display,
    real: Option<Vec<u8>>,
    fake: [u8; 16],
}

impl Forwarding {
    /// Forward to `display`, whose real MIT cookie is `real` (`None`: the
    /// display needs none).
    pub fn new(display: Display, real: Option<Vec<u8>>) -> std::io::Result<Self> {
        let mut fake = [0u8; 16];
        getrandom::fill(&mut fake).map_err(std::io::Error::other)?;
        Ok(Forwarding { display, real, fake })
    }

    /// Forward to the display named by `display` (a `DISPLAY` value), with
    /// its cookie from the `.Xauthority` contents `xauthority`, if any. The
    /// error is a message for the user.
    pub fn from_values(display: Option<&str>, xauthority: Option<&[u8]>) -> Result<Self, String> {
        let text = display.filter(|d| !d.trim().is_empty()).ok_or("DISPLAY is not set")?;
        let display = parse(text).ok_or_else(|| format!("cannot use DISPLAY {text}"))?;
        let entries = xauthority.map(parse_xauthority).unwrap_or_default();
        // No host name crate: the first local entry for the display wins.
        let real = cookie_for(&entries, &display, None);
        Forwarding::new(display, real).map_err(|e| format!("no random fake X11 cookie: {e}"))
    }

    /// [`Forwarding::from_values`] with this process's `DISPLAY` and
    /// [`xauthority_path`] (a file that cannot be read counts as none).
    pub fn from_env() -> Result<Self, String> {
        let display = std::env::var("DISPLAY").ok();
        let xauthority = xauthority_path().and_then(|path| std::fs::read(path).ok());
        Forwarding::from_values(display.as_deref(), xauthority.as_deref())
    }

    /// Does the display ask for a cookie that is known?
    pub fn has_cookie(&self) -> bool {
        self.real.is_some()
    }

    /// What a client sends first, with the real cookie or none.
    #[cfg(test)]
    pub(crate) fn setup_for_test(&self, with_cookie: bool) -> Vec<u8> {
        let name = MIT_MAGIC_COOKIE.as_bytes();
        let mut sent = [&[b'l', 0, 11, 0, 0, 0, name.len() as u8, 0, 16, 0, 0, 0], name].concat();
        sent.resize(12 + padded(name.len()), 0);
        sent.extend(self.fake);
        let real = self.real.as_deref().filter(|_| with_cookie);
        swap_cookie(&sent, &self.fake, real).unwrap()
    }

    /// The fake cookie in hex, as the SSH `x11-req` carries it.
    pub fn fake_hex(&self) -> String {
        self.fake.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    /// Carry one X client to the display. See [`forward`].
    pub async fn carry<S: AsyncRead + AsyncWrite + Unpin>(&self, client: S) -> std::io::Result<()> {
        forward(client, &self.fake, self.real.as_deref(), &self.display.address).await
    }
}

impl std::fmt::Debug for Forwarding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Forwarding").field("display", &self.display).finish_non_exhaustive()
    }
}

/// Carry one forwarded X11 connection to the display at `address`: its
/// setup packet must present the `fake` cookie, which is replaced by the
/// `real` one before the display sees it. Returns when either side closes.
pub async fn forward<S: AsyncRead + AsyncWrite + Unpin>(
    mut client: S,
    fake: &[u8],
    real: Option<&[u8]>,
    address: &Address,
) -> std::io::Result<()> {
    let setup = read_setup(&mut client).await?;
    let setup = swap_cookie(&setup, fake, real)?;
    let mut display = connect(address).await?;
    display.write_all(&setup).await?;
    tokio::io::copy_bidirectional(&mut client, &mut display).await?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A setup packet as an X client sends it (protocol 11.0).
    fn setup(order: u8, name: &[u8], data: &[u8]) -> Vec<u8> {
        let write: fn(u16) -> [u8; 2] =
            if order == b'B' { u16::to_be_bytes } else { u16::to_le_bytes };
        let mut out = vec![order, 0];
        out.extend(write(11));
        out.extend(write(0));
        out.extend(write(u16::try_from(name.len()).unwrap()));
        out.extend(write(u16::try_from(data.len()).unwrap()));
        out.extend([0, 0]);
        for field in [name, data] {
            out.extend(field);
            out.resize(out.len() + padded(field.len()) - field.len(), 0);
        }
        out
    }

    #[test]
    fn forwarding_from_the_environment() {
        let file = entry(FAMILY_WILD, b"", "", MIT_MAGIC_COOKIE, &[5; 16]);
        let one = Forwarding::from_values(Some(":0"), Some(&file)).unwrap();
        assert_eq!(one.real.as_deref(), Some(&[5u8; 16][..]));
        assert_eq!(one.fake_hex().len(), 32);
        let other = Forwarding::from_values(Some("localhost:1.0"), None).unwrap();
        assert_eq!((other.display.number, other.real), (1, None));
        assert_ne!(one.fake, other.fake);
        assert!(!format!("{one:?}").contains("5, 5"));
        assert_eq!(Forwarding::from_values(None, None).unwrap_err(), "DISPLAY is not set");
        assert_eq!(Forwarding::from_values(Some(" "), None).unwrap_err(), "DISPLAY is not set");
        assert!(Forwarding::from_values(Some("x"), None).unwrap_err().contains("DISPLAY x"));
    }

    #[test]
    fn cookies_are_swapped_only_for_the_fake_one() {
        let mit = MIT_MAGIC_COOKIE.as_bytes();
        let (fake, real) = ([7u8; 16], [9u8; 16]);
        for order in *b"Bl" {
            let sent = setup(order, mit, &fake);
            assert_eq!(swap_cookie(&sent, &fake, Some(&real)).unwrap(), setup(order, mit, &real));
            assert_eq!(swap_cookie(&sent, &fake, None).unwrap(), setup(order, b"", b""));
        }
        let wrong = [
            setup(b'B', mit, &[8; 16]),
            setup(b'B', mit, &fake[..15]),
            setup(b'B', b"XDM-AUTHORIZATION-1", &fake),
            setup(b'B', b"", b""),
        ];
        for sent in wrong {
            let error = swap_cookie(&sent, &fake, Some(&real)).unwrap_err();
            assert_eq!(error.kind(), std::io::ErrorKind::PermissionDenied);
        }
        assert!(swap_cookie(&setup(b'x', mit, &fake), &fake, None).is_err());
    }

    #[tokio::test]
    async fn forwards_a_client_to_the_display_with_the_real_cookie() {
        let mit = MIT_MAGIC_COOKIE.as_bytes();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let display = tcp("127.0.0.1", listener.local_addr().unwrap().port());
        let (client, mut far) = tokio::io::duplex(256);
        let forwarding =
            tokio::spawn(async move { forward(client, &[7; 16], Some(&[9; 16]), &display).await });

        far.write_all(&setup(b'l', mit, &[7; 16])).await.unwrap();
        far.write_all(b"request").await.unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        let expected = [setup(b'l', mit, &[9; 16]), b"request".to_vec()].concat();
        let mut got = vec![0u8; expected.len()];
        server.read_exact(&mut got).await.unwrap();
        assert_eq!(got, expected);
        server.write_all(b"reply").await.unwrap();
        let mut got = [0u8; 5];
        far.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"reply");
        drop(server);
        drop(far);
        let done = tokio::time::timeout(std::time::Duration::from_secs(10), forwarding).await;
        done.unwrap().unwrap().unwrap();

        // A wrong cookie never reaches the display.
        let (client, mut far) = tokio::io::duplex(256);
        let display = tcp("127.0.0.1", 1);
        far.write_all(&setup(b'B', mit, &[8; 16])).await.unwrap();
        let refused = forward(client, &[7; 16], None, &display).await.unwrap_err();
        assert_eq!(refused.kind(), std::io::ErrorKind::PermissionDenied);
    }

    fn entry(family: u16, address: &[u8], number: &str, name: &str, data: &[u8]) -> Vec<u8> {
        let mut out = family.to_be_bytes().to_vec();
        for field in [address, number.as_bytes(), name.as_bytes(), data] {
            out.extend(u16::try_from(field.len()).unwrap().to_be_bytes());
            out.extend(field);
        }
        out
    }

    #[test]
    fn xauthority_entries_and_cookies() {
        let mut file = entry(FAMILY_LOCAL, b"other", "0", MIT_MAGIC_COOKIE, &[1; 16]);
        file.extend(entry(FAMILY_LOCAL, b"box", "0", "XDM-AUTHORIZATION-1", &[2; 16]));
        file.extend(entry(FAMILY_LOCAL, b"box", "0", MIT_MAGIC_COOKIE, &[3; 16]));
        file.extend(entry(FAMILY_INTERNET, &[10, 0, 0, 5], "1", MIT_MAGIC_COOKIE, &[4; 16]));
        file.extend(entry(FAMILY_WILD, b"", "", MIT_MAGIC_COOKIE, &[5; 16]));
        let mut cut = entry(FAMILY_LOCAL, b"box", "9", MIT_MAGIC_COOKIE, &[6; 16]);
        cut.truncate(cut.len() - 1);
        file.extend(cut);

        let entries = parse_xauthority(&file);
        assert_eq!(entries.len(), 5);
        assert_eq!((entries[2].family, entries[2].number.as_str()), (FAMILY_LOCAL, "0"));
        let shown = format!("{:?}", entries[2]);
        assert!(shown.contains("<16 bytes>") && !shown.contains("3, 3"), "{shown}");

        let local = parse(":0").unwrap();
        assert_eq!(cookie_for(&entries, &local, Some("box")), Some(vec![3; 16]));
        assert_eq!(cookie_for(&entries, &local, None), Some(vec![1; 16]));
        let remote = parse("10.0.0.5:1").unwrap();
        assert_eq!(cookie_for(&entries, &remote, Some("box")), Some(vec![4; 16]));
        // Nothing specific for display 7: the wild entry.
        assert_eq!(cookie_for(&entries, &parse(":7").unwrap(), None), Some(vec![5; 16]));
        assert_eq!(cookie_for(&entries[..4], &parse("far:0").unwrap(), None), None);
    }

    fn tcp(host: &str, port: u16) -> Address {
        Address::Tcp { host: host.to_owned(), port }
    }

    #[test]
    fn displays() {
        let local = parse(":0").unwrap();
        assert_eq!((local.number, local.screen), (0, 0));
        assert_eq!(local.address, super::local(0));
        assert_eq!(
            parse("unix:1.2").unwrap(),
            Display { address: super::local(1), number: 1, screen: 2 }
        );
        if cfg!(unix) {
            assert_eq!(super::local(3), Address::Unix("/tmp/.X11-unix/X3".into()));
        } else {
            assert_eq!(super::local(3), tcp("127.0.0.1", 6003));
        }
        assert_eq!(parse("localhost:10.0").unwrap().address, tcp("localhost", 6010));
        assert_eq!(parse("[::1]:2").unwrap().address, tcp("::1", 6002));
        let xquartz = "/private/tmp/com.apple.launchd.AbC/org.xquartz:0";
        let path = PathBuf::from("/private/tmp/com.apple.launchd.AbC/org.xquartz:0");
        assert_eq!(parse(xquartz).unwrap().address, Address::Unix(path));
        for bad in ["", "0", "host:", ":x", ":0.x", "decnet::0", ":60000"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[tokio::test]
    async fn connects_over_tcp() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let mut client = connect(&tcp("127.0.0.1", port)).await.unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        client.write_all(b"l\0").await.unwrap();
        let mut got = [0u8; 2];
        server.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"l\0");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn connects_over_a_unix_socket() {
        let path = std::env::temp_dir().join(format!("wharfterm-x11-{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let listener = tokio::net::UnixListener::bind(&path).unwrap();
        let mut client = connect(&Address::Unix(path.clone())).await.unwrap();
        let (mut server, _) = listener.accept().await.unwrap();
        client.write_all(b"B\0").await.unwrap();
        let mut got = [0u8; 2];
        server.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"B\0");
        std::fs::remove_file(&path).unwrap();
    }
}
