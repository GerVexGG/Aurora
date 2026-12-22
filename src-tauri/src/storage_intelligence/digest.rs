use super::{files, hashing};
use crate::aurora_core::{
    contracts::{Category, Error},
    operations::Ticket,
};
use serde::Deserialize;
use sha2::{Digest, Sha256, Sha512};
use std::{
    path::Path,
    time::{Duration, Instant},
};

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(crate) enum Algorithm {
    Sha256,
    Sha512,
    Sha1,
    Md5,
}

fn hex(bytes: &[u8]) -> String {
    use std::fmt::Write;
    let mut text = String::with_capacity(bytes.len() * 2);
    for byte in bytes {
        let _ = write!(text, "{byte:02x}");
    }
    text
}

enum Hasher {
    Sha256(Sha256),
    Sha512(Box<Sha512>),
    #[cfg(windows)]
    Compatibility(cng::Hasher),
}
impl Hasher {
    fn new(algorithm: Algorithm) -> Result<Self, Error> {
        Ok(match algorithm {
            Algorithm::Sha256 => Self::Sha256(Sha256::new()),
            Algorithm::Sha512 => Self::Sha512(Box::default()),
            Algorithm::Sha1 | Algorithm::Md5 => {
                #[cfg(windows)]
                {
                    Self::Compatibility(cng::Hasher::new(algorithm)?)
                }
                #[cfg(not(windows))]
                {
                    return Err(Error::new(
                        "hash_provider",
                        Category::Unsupported,
                        "toolbox",
                        "Провайдер совместимости доступен в Windows.",
                    ));
                }
            }
        })
    }
    fn update(&mut self, data: &[u8]) -> Result<(), Error> {
        match self {
            Self::Sha256(h) => h.update(data),
            Self::Sha512(h) => h.update(data),
            #[cfg(windows)]
            Self::Compatibility(h) => h.update(data)?,
        }
        Ok(())
    }
    fn finish(self) -> Result<String, Error> {
        Ok(match self {
            Self::Sha256(h) => hex(&h.finalize()),
            Self::Sha512(h) => hex(&h.finalize()),
            #[cfg(windows)]
            Self::Compatibility(h) => hex(&h.finish()?),
        })
    }
}

#[cfg(windows)]
mod cng {
    use super::*;
    use windows::{
        Win32::{Foundation::NTSTATUS, Security::Cryptography::*},
        core::PCWSTR,
    };
    pub(super) struct Hasher {
        algorithm: BCRYPT_ALG_HANDLE,
        hash: BCRYPT_HASH_HANDLE,
        len: usize,
    }
    fn status(code: NTSTATUS) -> Result<(), Error> {
        if code.0 >= 0 {
            return Ok(());
        }
        let mut error = Error::new(
            "hash_provider",
            Category::DependencyUnavailable,
            "toolbox",
            "Windows не предоставила выбранный алгоритм совместимости.",
        );
        error.os_code = Some(code.0);
        Err(error)
    }
    impl Hasher {
        pub fn new(kind: Algorithm) -> Result<Self, Error> {
            let (name, len) = if matches!(kind, Algorithm::Md5) {
                (BCRYPT_MD5_ALGORITHM, 16)
            } else {
                (BCRYPT_SHA1_ALGORITHM, 20)
            };
            let mut algorithm = BCRYPT_ALG_HANDLE::default();
            status(unsafe {
                BCryptOpenAlgorithmProvider(
                    &mut algorithm,
                    name,
                    PCWSTR::null(),
                    BCRYPT_OPEN_ALGORITHM_PROVIDER_FLAGS(0),
                )
            })?;
            let mut value = Self {
                algorithm,
                hash: BCRYPT_HASH_HANDLE::default(),
                len,
            };
            status(unsafe { BCryptCreateHash(value.algorithm, &mut value.hash, None, None, 0) })?;
            Ok(value)
        }
        pub fn update(&mut self, data: &[u8]) -> Result<(), Error> {
            status(unsafe { BCryptHashData(self.hash, data, 0) })
        }
        pub fn finish(self) -> Result<Vec<u8>, Error> {
            let mut bytes = vec![0; self.len];
            status(unsafe { BCryptFinishHash(self.hash, &mut bytes, 0) })?;
            Ok(bytes)
        }
    }
    impl Drop for Hasher {
        fn drop(&mut self) {
            unsafe {
                if !self.hash.0.is_null() {
                    let _ = BCryptDestroyHash(self.hash);
                }
                let _ = BCryptCloseAlgorithmProvider(self.algorithm, 0);
            }
        }
    }
}

pub(crate) fn hash_bytes(bytes: &[u8], algorithm: Algorithm) -> Result<String, Error> {
    let mut hash = Hasher::new(algorithm)?;
    hash.update(bytes)?;
    hash.finish()
}

pub(crate) fn hash_file(
    path: &Path,
    algorithm: Algorithm,
    ticket: &Ticket,
) -> Result<(String, u64), Error> {
    use files::{changed, file_error, stamp, verify};
    let mut file =
        crate::cleanup_fs::open_indexed_storage_file(path).map_err(|e| file_error(&e))?;
    let fingerprint = stamp(&file)?;
    let size = fingerprint.size;
    let deadline = Instant::now() + Duration::from_secs(900);
    let progress = |read: u64| {
        ticket.progress(
            "Чтение файла",
            Some(if size == 0 {
                0
            } else {
                ((u128::from(read) * 99 / u128::from(size)).min(99)) as u8
            }),
        )
    };
    let mut total = 0;
    if matches!(algorithm, Algorithm::Sha256) {
        let hash = hashing::stream_with_deadline(
            &mut file,
            fingerprint,
            &mut total,
            ticket,
            Some(deadline),
            progress,
        )?;
        return Ok((hashing::hex(&hash), size));
    }
    let mut hash = Hasher::new(algorithm)?;
    let mut bytes = vec![0; files::CHUNK];
    loop {
        files::cancelled(ticket)?;
        if Instant::now() >= deadline {
            return Err(Error::new(
                "hash_timeout",
                Category::Timeout,
                "toolbox",
                "Истекло время вычисления хеша.",
            ));
        }
        let n = files::read(&mut file, &mut bytes, &mut total)?;
        if n == 0 {
            break;
        }
        if total > size {
            return Err(changed());
        }
        hash.update(&bytes[..n])?;
        progress(total);
    }
    if total != size {
        return Err(changed());
    }
    verify(&file, fingerprint)?;
    Ok((hash.finish()?, size))
}

#[cfg(test)]
mod tests {
    use super::*;
    #[cfg(windows)]
    #[test]
    fn file_hash_uses_streaming_and_history_keeps_only_counts() {
        use crate::aurora_core::{
            contracts::{Kind, Outcome, Status},
            operations::{Core, Done},
        };
        use std::{io::Write, sync::Arc};
        let dir = tempfile::tempdir().unwrap();
        let history = dir.path().join("history.json");
        let input_path = dir.path().join("local-private-marker");
        let mut input = std::fs::File::create(&input_path).unwrap();
        let block = vec![0u8; 256 * 1024];
        for _ in 0..128 {
            input.write_all(&block).unwrap();
        }
        drop(input);
        let core = Arc::new(Core::new(Some(history.clone())));
        let started = Instant::now();
        let (hash, size) = core
            .run(Kind::ToolboxHash, true, Arc::new(|| {}), |ticket| {
                let result = hash_file(&input_path, Algorithm::Sha256, ticket)?;
                Ok(Done::new(
                    result,
                    Outcome::counts(
                        "Хеш локального файла вычислен.",
                        1,
                        0,
                        Some(32 * 1024 * 1024),
                    ),
                ))
            })
            .map_err(|failure| failure.error)
            .unwrap();
        eprintln!(
            "toolbox_hash_ms={} bytes={size}",
            started.elapsed().as_millis()
        );
        assert_eq!(size, 32 * 1024 * 1024);
        let mut reference = Sha256::new();
        for _ in 0..128 {
            reference.update(&block);
        }
        assert_eq!(hash, hex(&reference.finalize()));
        let current = sysinfo::get_current_pid().unwrap();
        let mut system = sysinfo::System::new();
        system.refresh_processes(sysinfo::ProcessesToUpdate::Some(&[current]), false);
        eprintln!(
            "toolbox_hash_working_set_end={:?}",
            system.process(current).map(sysinfo::Process::memory)
        );
        let cancel_core = core.clone();
        let worker = std::thread::spawn(move || {
            cancel_core.run::<()>(Kind::ToolboxHash, true, Arc::new(|| {}), |ticket| {
                hash_file(&input_path, Algorithm::Sha512, ticket)?;
                Ok(Done::new((), Outcome::counts("Fixture", 1, 0, None)))
            })
        });
        let deadline = Instant::now() + Duration::from_secs(3);
        let job = loop {
            if let Some(job) = core.list().unwrap().into_iter().find(|job| {
                job.kind == Kind::ToolboxHash
                    && job.status == Status::Running
                    && job.progress.is_some_and(|value| value > 0)
            }) {
                break job;
            }
            assert!(
                Instant::now() < deadline,
                "hash progress did not reach the first reported chunk"
            );
            std::thread::yield_now();
        };
        let start = Instant::now();
        core.cancel(&job.id, &|| {}).unwrap();
        let result = worker.join().unwrap();
        eprintln!(
            "toolbox_cancel_ms={} progress_at_cancel={:?}",
            start.elapsed().as_millis(),
            job.progress
        );
        assert!(result.is_err_and(|failure| failure.error.category == Category::Cancelled));
        let raw = std::fs::read_to_string(history).unwrap();
        assert!(!raw.contains("local-private-marker"));
        assert!(!raw.contains(&hash));
        assert!(raw.contains("toolbox_hash"));
    }

    #[test]
    fn known_abc_vectors() {
        assert_eq!(
            hash_bytes(b"abc", Algorithm::Sha256).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hash_bytes(b"abc", Algorithm::Sha512).unwrap(),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        #[cfg(windows)]
        {
            assert_eq!(
                hash_bytes(b"abc", Algorithm::Sha1).unwrap(),
                "a9993e364706816aba3e25717850c26c9cd0d89d"
            );
            assert_eq!(
                hash_bytes(b"abc", Algorithm::Md5).unwrap(),
                "900150983cd24fb0d6963f7d28e17f72"
            );
        }
    }
}
