//! SCP client: copy one file to or from a server.
//!
//! The functions run over any byte stream whose far side runs `scp -t
//! <path>` (for [`upload`]) or `scp -f <path>` (for [`download`]): an SSH
//! exec channel in the application, an in-memory pipe in tests.

use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use crate::Error;

type Result<T> = std::result::Result<T, Error>;

/// Longest protocol line accepted (file header or error message).
const MAX_LINE: usize = 4096;
const CHUNK: usize = 64 * 1024;

/// A file as SCP announces it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileHeader {
    /// Unix permission bits.
    pub mode: u32,
    pub size: u64,
    /// A plain file name: no `/`, not `.` or `..`.
    pub name: String,
}

/// Send `header.size` bytes of `data` as file `header.name`. `progress` gets
/// (bytes sent, size) as it goes.
pub async fn upload<S, R>(
    stream: &mut S,
    header: &FileHeader,
    data: &mut R,
    mut progress: impl FnMut(u64, u64),
) -> Result<()>
where
    S: AsyncRead + AsyncWrite + Unpin,
    R: AsyncRead + Unpin,
{
    check_name(&header.name)?;
    ack(stream).await?;
    let line = format!("C{:04o} {} {}\n", header.mode & 0o7777, header.size, header.name);
    stream.write_all(line.as_bytes()).await?;
    stream.flush().await?;
    ack(stream).await?;
    copy(data, stream, header.size, &mut progress).await?;
    send_ok(stream).await?;
    ack(stream).await
}

/// Receive the file the server sends into `out` and return its header.
/// `progress` gets (bytes received, size) as it goes.
pub async fn download<S, W>(
    stream: &mut S,
    out: &mut W,
    mut progress: impl FnMut(u64, u64),
) -> Result<FileHeader>
where
    S: AsyncRead + AsyncWrite + Unpin,
    W: AsyncWrite + Unpin,
{
    send_ok(stream).await?;
    let header = loop {
        let line = read_line(stream).await?;
        match line.first() {
            Some(b'C') => break parse_header(&line[1..])?,
            // Modification times (`scp -p`): not kept.
            Some(b'T') => send_ok(stream).await?,
            Some(1 | 2) => return Err(remote_error(&line[1..])),
            Some(b'D') => return Err(Error::Scp("that is a directory".into())),
            _ => return Err(unexpected(&line)),
        }
    };
    send_ok(stream).await?;
    copy(stream, out, header.size, &mut progress).await?;
    ack(stream).await?;
    send_ok(stream).await?;
    Ok(header)
}

/// Parse `mode size name` (the part of a `C` line after the `C`).
fn parse_header(line: &[u8]) -> Result<FileHeader> {
    let text = std::str::from_utf8(line).map_err(|_| unexpected(line))?;
    let mut parts = text.splitn(3, ' ');
    let (Some(mode), Some(size), Some(name)) = (parts.next(), parts.next(), parts.next()) else {
        return Err(unexpected(line));
    };
    let mode = u32::from_str_radix(mode, 8).map_err(|_| unexpected(line))?;
    let size = size.parse().map_err(|_| unexpected(line))?;
    check_name(name)?;
    Ok(FileHeader { mode, size, name: name.to_owned() })
}

fn check_name(name: &str) -> Result<()> {
    if name.is_empty() || name == "." || name == ".." || name.contains(['/', '\n']) {
        return Err(Error::Scp(format!("not a plain file name: {name:?}")));
    }
    Ok(())
}

/// Wait for the far side's answer: 0 is fine, 1 and 2 come with a message.
async fn ack<S: AsyncRead + Unpin>(stream: &mut S) -> Result<()> {
    match read_byte(stream).await? {
        0 => Ok(()),
        1 | 2 => Err(remote_error(&read_line(stream).await?)),
        other => Err(unexpected(&[other])),
    }
}

async fn send_ok<S: AsyncWrite + Unpin>(stream: &mut S) -> Result<()> {
    stream.write_all(&[0]).await?;
    stream.flush().await?;
    Ok(())
}

async fn read_byte<S: AsyncRead + Unpin>(stream: &mut S) -> Result<u8> {
    let mut byte = [0];
    if stream.read(&mut byte).await? == 0 {
        return Err(Error::Scp("the server ended the transfer".into()));
    }
    Ok(byte[0])
}

/// One line, without its `\n`.
async fn read_line<S: AsyncRead + Unpin>(stream: &mut S) -> Result<Vec<u8>> {
    let mut line = Vec::new();
    loop {
        match read_byte(stream).await? {
            b'\n' => return Ok(line),
            _ if line.len() >= MAX_LINE => return Err(Error::Scp("answer line too long".into())),
            byte => line.push(byte),
        }
    }
}

/// Copy exactly `size` bytes.
async fn copy<R, W>(
    from: &mut R,
    to: &mut W,
    size: u64,
    progress: &mut impl FnMut(u64, u64),
) -> Result<()>
where
    R: AsyncRead + Unpin,
    W: AsyncWrite + Unpin,
{
    let mut buffer = vec![0; CHUNK];
    let mut done = 0;
    progress(0, size);
    while done < size {
        let want = (size - done).min(CHUNK as u64) as usize;
        let read = from.read(&mut buffer[..want]).await?;
        if read == 0 {
            return Err(Error::Scp("the data ended before its announced size".into()));
        }
        to.write_all(&buffer[..read]).await?;
        done += read as u64;
        progress(done, size);
    }
    to.flush().await?;
    Ok(())
}

fn remote_error(message: &[u8]) -> Error {
    Error::Scp(String::from_utf8_lossy(message).trim().to_owned())
}

fn unexpected(answer: &[u8]) -> Error {
    Error::Scp(format!("unexpected answer {:?}", String::from_utf8_lossy(answer)))
}

/// The far side of SCP over an in-memory file map, for tests.
#[cfg(test)]
pub(crate) mod test_remote {
    use super::*;
    use std::collections::HashMap;
    use std::sync::{Arc, Mutex};

    /// Remote files by path.
    pub(crate) type Files = Arc<Mutex<HashMap<String, Vec<u8>>>>;

    /// `scp -t path`: store one file at `path`, or under it if it ends in
    /// `/`. Paths starting with `/denied` are refused.
    pub(crate) async fn sink<S>(mut stream: S, files: Files, path: String) -> Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        send_ok(&mut stream).await?;
        let line = read_line(&mut stream).await?;
        let header = parse_header(&line[1..])?;
        if path.starts_with("/denied") {
            stream.write_all(format!("\x01scp: {path}: Permission denied\n").as_bytes()).await?;
            return Ok(());
        }
        send_ok(&mut stream).await?;
        let mut data = Vec::new();
        copy(&mut stream, &mut data, header.size, &mut |_, _| {}).await?;
        ack(&mut stream).await?;
        let target = match path.strip_suffix('/') {
            Some(dir) => format!("{dir}/{}", header.name),
            None => path,
        };
        files.lock().unwrap().insert(target, data);
        send_ok(&mut stream).await
    }

    /// `scp -f path`: send the file at `path`.
    pub(crate) async fn source<S>(mut stream: S, files: Files, path: String) -> Result<()>
    where
        S: AsyncRead + AsyncWrite + Unpin,
    {
        ack(&mut stream).await?;
        let data = files.lock().unwrap().get(&path).cloned();
        let Some(data) = data else {
            let message = format!("\x01scp: {path}: No such file or directory\n");
            stream.write_all(message.as_bytes()).await?;
            return Ok(());
        };
        let name = path.rsplit('/').next().unwrap_or(&path);
        stream.write_all(format!("C0640 {} {name}\n", data.len()).as_bytes()).await?;
        ack(&mut stream).await?;
        stream.write_all(&data).await?;
        send_ok(&mut stream).await?;
        ack(&mut stream).await
    }
}

#[cfg(test)]
mod tests {
    use super::test_remote::{Files, sink, source};
    use super::*;

    fn header(name: &str, size: u64) -> FileHeader {
        FileHeader { mode: 0o100644, size, name: name.into() }
    }

    #[tokio::test]
    async fn uploads_and_downloads_a_file() {
        let files = Files::default();
        let data: Vec<u8> = (0..200_000u32).map(|i| i as u8).collect();
        let (mut near, far) = tokio::io::duplex(1024);
        let remote = tokio::spawn(sink(far, files.clone(), "/srv/".into()));
        let mut seen = Vec::new();
        let size = data.len() as u64;
        upload(&mut near, &header("a.bin", size), &mut &data[..], |done, total| {
            seen.push((done, total))
        })
        .await
        .unwrap();
        remote.await.unwrap().unwrap();
        assert_eq!(files.lock().unwrap()["/srv/a.bin"], data);
        assert_eq!((seen[0], *seen.last().unwrap()), ((0, size), (size, size)));

        let (mut near, far) = tokio::io::duplex(1024);
        let remote = tokio::spawn(source(far, files.clone(), "/srv/a.bin".into()));
        let mut out = Vec::new();
        let got = download(&mut near, &mut out, |_, _| {}).await.unwrap();
        remote.await.unwrap().unwrap();
        assert_eq!(got, FileHeader { mode: 0o640, size, name: "a.bin".into() });
        assert_eq!(out, data);
    }

    #[tokio::test]
    async fn the_servers_errors_are_reported() {
        let files = Files::default();
        let (mut near, far) = tokio::io::duplex(1024);
        tokio::spawn(source(far, files.clone(), "/no/such".into()));
        let error = download(&mut near, &mut Vec::new(), |_, _| {}).await.unwrap_err();
        assert_eq!(error.to_string(), "SCP: scp: /no/such: No such file or directory");

        let (mut near, far) = tokio::io::duplex(1024);
        tokio::spawn(sink(far, files.clone(), "/denied/x".into()));
        let error = upload(&mut near, &header("x", 1), &mut &b"x"[..], |_, _| {}).await;
        assert_eq!(error.unwrap_err().to_string(), "SCP: scp: /denied/x: Permission denied");
        assert!(files.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn short_data_and_bad_names_are_refused() {
        let (mut near, far) = tokio::io::duplex(1024);
        tokio::spawn(sink(far, Files::default(), "/srv/".into()));
        let error = upload(&mut near, &header("x", 10), &mut &b"short"[..], |_, _| {}).await;
        assert!(error.unwrap_err().to_string().contains("ended before"));

        let (mut near, _far) = tokio::io::duplex(1024);
        let error = upload(&mut near, &header("../x", 1), &mut &b"x"[..], |_, _| {}).await;
        assert!(error.unwrap_err().to_string().contains("not a plain file name"));
    }

    #[test]
    fn headers() {
        assert_eq!(parse_header(b"0755 12 run me.sh").unwrap(), {
            FileHeader { mode: 0o755, size: 12, name: "run me.sh".into() }
        });
        for bad in [&b"0644 5 ../x"[..], b"0644 5 a/b", b"0644 x a", b"9 5 a", b"0644 5", b""] {
            assert!(parse_header(bad).is_err(), "{:?}", String::from_utf8_lossy(bad));
        }
    }
}
