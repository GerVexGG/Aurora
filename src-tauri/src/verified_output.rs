use std::fs::File;
use std::io;
use std::path::{Component, Path, PathBuf};

#[cfg(windows)]
use crate::cleanup_fs::{self, plan};

pub(crate) struct Directory {
    path: PathBuf,
    #[cfg(windows)]
    handles: Vec<File>,
}

pub(crate) struct Staged<'a> {
    dir: &'a Directory,
    file: File,
    published: bool,
}

fn unsupported() -> io::Error {
    io::Error::new(
        io::ErrorKind::Unsupported,
        "Проверенное сохранение доступно только на поддерживаемом локальном диске Windows",
    )
}

impl Directory {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        #[cfg(windows)]
        {
            let handles = cleanup_fs::pin_directories(path, true)?;
            let path = cleanup_fs::final_path(handles.last().ok_or_else(unsupported)?)?;
            Ok(Self { path, handles })
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            Err(unsupported())
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn verify(&self) -> io::Result<()> {
        #[cfg(windows)]
        {
            let chain = cleanup_fs::pin_directories(&self.path, true)?;
            if plan::chain_ids(&self.handles)? == plan::chain_ids(&chain)? {
                return Ok(());
            }
            Err(io::Error::other("Каталог назначения изменился"))
        }
        #[cfg(not(windows))]
        Err(unsupported())
    }

    pub(crate) fn identity(&self) -> io::Result<String> {
        #[cfg(windows)]
        {
            use sha2::{Digest, Sha256};
            let bytes =
                serde_json::to_vec(&plan::chain_ids(&self.handles)?).map_err(io::Error::other)?;
            Ok(format!("{:x}", Sha256::digest(bytes)))
        }
        #[cfg(not(windows))]
        Err(unsupported())
    }

    pub(crate) fn stage(&self) -> io::Result<Staged<'_>> {
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            self.verify()?;
            let name = crate::drop_server::generate_secure_token().map_err(io::Error::other)?;
            let path = self.path.join(format!(".aurora-{name}.part"));
            let file = File::options()
                .access_mode(0xC001_0000)
                .share_mode(1)
                .create_new(true)
                .write(true)
                .open(path)?;
            let staged = Staged {
                dir: self,
                file,
                published: false,
            };
            cleanup_fs::require_final_parent(&cleanup_fs::final_path(&staged.file)?, &self.path)?;
            Ok(staged)
        }
        #[cfg(not(windows))]
        Err(unsupported())
    }
}

impl Staged<'_> {
    pub(crate) fn file_mut(&mut self) -> &mut File {
        &mut self.file
    }

    pub(crate) fn publish(&mut self, name: &std::ffi::OsStr) -> io::Result<PathBuf> {
        let mut components = Path::new(name).components();
        if !matches!(components.next(), Some(Component::Normal(_)))
            || components.next().is_some()
            || name.to_string_lossy().contains([':', '\0', '/', '\\'])
        {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        self.dir.verify()?;
        let path = self.dir.path.join(name);
        #[cfg(windows)]
        {
            rename_open(&self.file, &path)?;
            self.published = true;
            Ok(path)
        }
        #[cfg(not(windows))]
        {
            let _ = path;
            Err(unsupported())
        }
    }
}

#[cfg(windows)]
fn rename_open(file: &File, path: &Path) -> io::Result<()> {
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows::Win32::{
        Foundation::HANDLE,
        Storage::FileSystem::{FILE_RENAME_INFO, FileRenameInfo, SetFileInformationByHandle},
    };
    let name: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
    let tail = std::mem::offset_of!(FILE_RENAME_INFO, FileName);
    let bytes = tail + name.len() * size_of::<u16>();
    let mut aligned = vec![
        0usize;
        bytes
            .max(size_of::<FILE_RENAME_INFO>())
            .div_ceil(size_of::<usize>())
    ];
    let ptr = aligned.as_mut_ptr().cast::<FILE_RENAME_INFO>();
    unsafe {
        (*ptr).FileNameLength = ((name.len() - 1) * size_of::<u16>()) as u32;
        std::ptr::copy_nonoverlapping(name.as_ptr(), ptr.cast::<u8>().add(tail).cast(), name.len());
        SetFileInformationByHandle(
            HANDLE(file.as_raw_handle()),
            FileRenameInfo,
            ptr.cast(),
            bytes as u32,
        )
        .map_err(|_| io::Error::last_os_error())
    }
}

impl Drop for Staged<'_> {
    fn drop(&mut self) {
        #[cfg(windows)]
        if !self.published {
            let _ = cleanup_fs::delete_open_file(&self.file);
        }
    }
}

#[cfg(all(test, windows))]
#[test]
fn publication_conflict_preserves_existing_object_and_removes_only_staging() {
    use std::io::Write;
    let temp = tempfile::tempdir().unwrap();
    let dir = Directory::open(temp.path()).unwrap();
    let existing = dir.path().join("existing.txt");
    std::fs::write(&existing, b"existing").unwrap();
    {
        let mut staged = dir.stage().unwrap();
        staged.file_mut().write_all(b"new").unwrap();
        assert!(staged.publish(existing.file_name().unwrap()).is_err());
        staged.publish(std::ffi::OsStr::new("new.txt")).unwrap();
    }
    assert_eq!(std::fs::read(existing).unwrap(), b"existing");
    assert_eq!(std::fs::read(dir.path().join("new.txt")).unwrap(), b"new");
    drop(dir.stage().unwrap());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
}
