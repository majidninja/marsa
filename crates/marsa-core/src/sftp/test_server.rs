//! An SFTP server over an in-memory file system, for tests.

use std::collections::{BTreeMap, HashMap};

use russh_sftp::protocol::{
    Attrs, Data, File, FileAttributes, Handle, Name, OpenFlags, SftpHandle, SftpString, Status,
    StatusCode, Version,
};

enum Node {
    Dir,
    File(Vec<u8>),
}

enum Open {
    File(String),
    /// A directory's entries, until they have been sent.
    Dir(Option<Vec<File>>),
}

/// Absolute paths (`/`, `/a`, `/a/b`) to directories and files.
pub struct MemoryFs {
    nodes: BTreeMap<String, Node>,
    open: HashMap<Vec<u8>, Open>,
    next_handle: u64,
}

impl Default for MemoryFs {
    fn default() -> MemoryFs {
        let nodes = BTreeMap::from([("/".to_owned(), Node::Dir)]);
        MemoryFs { nodes, open: HashMap::new(), next_handle: 0 }
    }
}

fn ok(id: u32) -> Status {
    let (error_message, language_tag) = ("Ok".to_owned(), "en-US".to_owned());
    Status { id, status_code: StatusCode::Ok, error_message, language_tag }
}

fn path(path: &SftpString) -> String {
    let path = path.trim_end_matches('/');
    if path.is_empty() || path == "." { "/".to_owned() } else { path.to_owned() }
}

fn parent(path: &str) -> &str {
    match path.rsplit_once('/') {
        Some(("", _)) | None => "/",
        Some((parent, _)) => parent,
    }
}

fn attrs(node: &Node) -> FileAttributes {
    let (size, permissions) = match node {
        Node::Dir => (0, 0o040755),
        Node::File(data) => (data.len() as u64, 0o100644),
    };
    let size = Some(size);
    FileAttributes { size, permissions: Some(permissions), mtime: Some(0), ..Default::default() }
}

impl MemoryFs {
    fn handle(&mut self, id: u32, open: Open) -> Handle {
        self.next_handle += 1;
        let handle = self.next_handle.to_string().into_bytes();
        self.open.insert(handle.clone(), open);
        Handle { id, handle: handle.into() }
    }

    fn is_dir(&self, path: &str) -> bool {
        matches!(self.nodes.get(path), Some(Node::Dir))
    }

    fn file(&mut self, handle: &SftpHandle) -> Result<&mut Vec<u8>, StatusCode> {
        let Some(Open::File(path)) = self.open.get(handle.as_bytes()) else {
            return Err(StatusCode::Failure);
        };
        match self.nodes.get_mut(path) {
            Some(Node::File(data)) => Ok(data),
            _ => Err(StatusCode::NoSuchFile),
        }
    }
}

impl russh_sftp::server::Handler for MemoryFs {
    type Error = StatusCode;

    fn unimplemented(&self) -> StatusCode {
        StatusCode::OpUnsupported
    }

    async fn init(&mut self, _: u32, _: HashMap<String, String>) -> Result<Version, StatusCode> {
        Ok(Version::new())
    }

    async fn realpath(&mut self, id: u32, name: SftpString) -> Result<Name, StatusCode> {
        let name = path(&name);
        Ok(Name { id, files: vec![File::dummy(name)] })
    }

    async fn open(
        &mut self,
        id: u32,
        name: SftpString,
        flags: OpenFlags,
        _: FileAttributes,
    ) -> Result<Handle, StatusCode> {
        let name = path(&name);
        let parent_is_dir = self.is_dir(parent(&name));
        match self.nodes.get_mut(&name) {
            Some(Node::File(data)) if flags.contains(OpenFlags::TRUNCATE) => data.clear(),
            Some(Node::File(_)) => {}
            Some(Node::Dir) => return Err(StatusCode::Failure),
            None if flags.contains(OpenFlags::CREATE) && parent_is_dir => {
                self.nodes.insert(name.clone(), Node::File(Vec::new()));
            }
            None => return Err(StatusCode::NoSuchFile),
        }
        Ok(self.handle(id, Open::File(name)))
    }

    async fn read(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        len: u32,
    ) -> Result<Data, StatusCode> {
        let data = self.file(&handle)?;
        let start = usize::try_from(offset).map_err(|_| StatusCode::Eof)?;
        if start >= data.len() {
            return Err(StatusCode::Eof);
        }
        let end = data.len().min(start + len as usize);
        Ok(Data { id, data: data[start..end].to_vec() })
    }

    async fn write(
        &mut self,
        id: u32,
        handle: SftpHandle,
        offset: u64,
        bytes: Vec<u8>,
    ) -> Result<Status, StatusCode> {
        let data = self.file(&handle)?;
        let start = usize::try_from(offset).map_err(|_| StatusCode::Failure)?;
        if data.len() < start + bytes.len() {
            data.resize(start + bytes.len(), 0);
        }
        data[start..start + bytes.len()].copy_from_slice(&bytes);
        Ok(ok(id))
    }

    async fn close(&mut self, id: u32, handle: SftpHandle) -> Result<Status, StatusCode> {
        self.open.remove(handle.as_bytes()).map(|_| ok(id)).ok_or(StatusCode::Failure)
    }

    async fn fstat(&mut self, id: u32, handle: SftpHandle) -> Result<Attrs, StatusCode> {
        let data = self.file(&handle)?;
        let size = Some(data.len() as u64);
        Ok(Attrs { id, attrs: FileAttributes { size, ..attrs(&Node::File(Vec::new())) } })
    }

    async fn stat(&mut self, id: u32, name: SftpString) -> Result<Attrs, StatusCode> {
        let node = self.nodes.get(&path(&name)).ok_or(StatusCode::NoSuchFile)?;
        Ok(Attrs { id, attrs: attrs(node) })
    }

    async fn lstat(&mut self, id: u32, name: SftpString) -> Result<Attrs, StatusCode> {
        self.stat(id, name).await
    }

    async fn opendir(&mut self, id: u32, name: SftpString) -> Result<Handle, StatusCode> {
        let dir = path(&name);
        if !self.is_dir(&dir) {
            return Err(StatusCode::NoSuchFile);
        }
        let mut files = vec![File::new(".", attrs(&Node::Dir)), File::new("..", attrs(&Node::Dir))];
        for (child, node) in &self.nodes {
            if child != "/" && parent(child) == dir {
                let name = child.rsplit('/').next().unwrap_or_default();
                files.push(File::new(name, attrs(node)));
            }
        }
        Ok(self.handle(id, Open::Dir(Some(files))))
    }

    async fn readdir(&mut self, id: u32, handle: SftpHandle) -> Result<Name, StatusCode> {
        match self.open.get_mut(handle.as_bytes()) {
            Some(Open::Dir(files)) => match files.take() {
                Some(files) => Ok(Name { id, files }),
                None => Err(StatusCode::Eof),
            },
            _ => Err(StatusCode::Failure),
        }
    }

    async fn mkdir(
        &mut self,
        id: u32,
        name: SftpString,
        _: FileAttributes,
    ) -> Result<Status, StatusCode> {
        let name = path(&name);
        if self.nodes.contains_key(&name) || !self.is_dir(parent(&name)) {
            return Err(StatusCode::Failure);
        }
        self.nodes.insert(name, Node::Dir);
        Ok(ok(id))
    }

    async fn rmdir(&mut self, id: u32, name: SftpString) -> Result<Status, StatusCode> {
        let name = path(&name);
        if !self.is_dir(&name) {
            return Err(StatusCode::NoSuchFile);
        }
        if self.nodes.keys().any(|child| child != "/" && parent(child) == name) {
            return Err(StatusCode::Failure);
        }
        self.nodes.remove(&name);
        Ok(ok(id))
    }

    async fn remove(&mut self, id: u32, name: SftpString) -> Result<Status, StatusCode> {
        match self.nodes.get(&path(&name)) {
            Some(Node::File(_)) => {
                self.nodes.remove(&path(&name));
                Ok(ok(id))
            }
            _ => Err(StatusCode::NoSuchFile),
        }
    }

    async fn rename(
        &mut self,
        id: u32,
        from: SftpString,
        to: SftpString,
    ) -> Result<Status, StatusCode> {
        let (from, to) = (path(&from), path(&to));
        // Files only: enough for the tests.
        if self.nodes.contains_key(&to) || !self.is_dir(parent(&to)) {
            return Err(StatusCode::Failure);
        }
        match self.nodes.remove(&from) {
            Some(node @ Node::File(_)) => {
                self.nodes.insert(to, node);
                Ok(ok(id))
            }
            Some(node) => {
                self.nodes.insert(from, node);
                Err(StatusCode::OpUnsupported)
            }
            None => Err(StatusCode::NoSuchFile),
        }
    }
}
