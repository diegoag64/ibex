//! @ref LLP 0019.004#where-module-loading-stops — the resolver sees only granted inputs.
use super::*;
use oxc_resolver::{FileMetadata, FileSystem, FileSystemOs, ResolveError};
use std::io::Read;

pub(crate) type Resolver = oxc_resolver::ResolverGeneric<SourceFs>;
pub(crate) struct SourceFs(FileSystemOs);
impl FileSystem for SourceFs {
    fn new() -> Self {
        Self(FileSystemOs::new())
    }
    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        let Some(p) = current() else {
            return self.0.read(path);
        };
        let mut out = Vec::new();
        p.load(path, true)?.0.read_to_end(&mut out)?;
        Ok(out)
    }
    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        if !restricted() {
            return self.0.read_to_string(path);
        }
        String::from_utf8(self.read(path)?).map_err(|_| io::ErrorKind::InvalidData.into())
    }
    fn metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        let Some(p) = current() else {
            return self.0.metadata(path);
        };
        Ok(p.load(path, true)?.0.metadata()?.into())
    }
    fn symlink_metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        if restricted() {
            self.metadata(path)
        } else {
            self.0.symlink_metadata(path)
        }
    }
    fn read_link(&self, path: &Path) -> Result<PathBuf, ResolveError> {
        if restricted() {
            Err(io::Error::from(io::ErrorKind::InvalidInput).into())
        } else {
            self.0.read_link(path)
        }
    }
    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        if let Some(p) = current() {
            Ok(p.load(path, true)?.1)
        } else {
            self.0.canonicalize(path)
        }
    }
}
pub(crate) fn read_to_string(path: &Path) -> io::Result<String> {
    let Some(p) = current() else {
        return std::fs::read_to_string(path);
    };
    let mut text = String::new();
    p.load(path, false)?.0.read_to_string(&mut text)?;
    Ok(text)
}
pub(crate) fn canonicalize(path: &Path) -> io::Result<PathBuf> {
    if let Some(p) = current() {
        Ok(p.load(path, false)?.1)
    } else {
        std::fs::canonicalize(path)
    }
}
