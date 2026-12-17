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
        match p.load(path, true) {
            Ok((file, _)) => Ok(file.metadata()?.into()),
            Err(e) if e.kind() == io::ErrorKind::NotFound && p.module_search_prefix(path) => {
                Ok(FileMetadata::new(false, true, false))
            }
            Err(e) => Err(e),
        }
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

impl Policy {
    /// A denied package lookup and an absent package in an authorized
    /// search path have different error channels. Never probe other roots.
    pub(crate) fn may_resolve(&self, base: &Path, spec: &str) -> bool {
        if spec.starts_with(['.', '/']) {
            return self.can_load(&base.join(spec));
        }
        base.ancestors()
            .any(|dir| self.can_load(&dir.join("node_modules").join(spec)))
            || self.can_load(&base.join("package.json"))
    }

    // @ref LLP 0019.004#6-how-an-agent-fixes-a-denial — on the first
    // denied edge, collect independent static requests from this importer.
    // Do not execute any code, follow dynamic edges or probe denied files.
    pub(crate) fn report_siblings(&self, importer: &str, base: &Path, first: &str) {
        if self.report.is_none() {
            return;
        }
        let path = Path::new(importer);
        if !path.is_absolute() {
            return;
        }
        let Ok((mut file, _)) = self.load(path, true) else {
            return;
        };
        let mut source = String::new();
        if file.read_to_string(&mut source).is_err() {
            return;
        }
        let requests = ibex_compile::static_module_requests(importer, &source);
        let mut fields = requests.iter();
        let mut seen = BTreeSet::from([first]);
        while let (Some(_offset), Some(spec), Some(attributes)) =
            (fields.next(), fields.next(), fields.next())
        {
            let Ok(count) = attributes.parse::<usize>() else {
                break;
            };
            // Each attribute contributes two fields to static_module_requests.
            for _ in 0..count {
                fields.next();
                fields.next();
            }
            if seen.insert(spec)
                && crate::normalize_node_specifier(spec).is_none()
                && !spec.starts_with("data:")
                && !self.may_resolve(base, spec)
            {
                self.record("module.load", spec);
            }
        }
    }
}
