use super::*;
use std::collections::HashSet;
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Instant;
use windows::Win32::{
    Foundation::HANDLE,
    Storage::FileSystem::{
        FILE_BASIC_INFO, FILE_ID_INFO, FILE_STANDARD_INFO, FileBasicInfo, FileIdInfo,
        FileStandardInfo, GetDriveTypeW,
    },
};
use windows::core::PCWSTR;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, serde::Serialize)]
pub(crate) struct Identity {
    volume: u64,
    file: [u8; 16],
}
#[derive(Clone, Copy, Debug, Eq, PartialEq, serde::Serialize)]
pub(crate) struct Stamp {
    identity: Identity,
    changed: i64,
    modified: u64,
    bytes: u64,
    allocation: u64,
    links: u32,
}
pub(crate) fn identity(file: &File) -> io::Result<Identity> {
    let value: FILE_ID_INFO =
        crate::storage_intelligence::file_details::query(HANDLE(file.as_raw_handle()), FileIdInfo)
            .ok_or_else(io::Error::last_os_error)?;
    Ok(Identity {
        volume: value.VolumeSerialNumber,
        file: value.FileId.Identifier,
    })
}

fn denied_attributes(meta: &Metadata) -> bool {
    const SKIP: u32 = 0x400 | 0x1000 | 0x40000 | 0x400000; // Reparse, offline or recall.
    !meta.is_file() || meta.file_attributes() & SKIP != 0 || meta.permissions().readonly()
}
pub(crate) fn stamp(file: &File, meta: &Metadata) -> io::Result<Stamp> {
    let handle = HANDLE(file.as_raw_handle());
    let basic: FILE_BASIC_INFO =
        crate::storage_intelligence::file_details::query(handle, FileBasicInfo)
            .ok_or_else(io::Error::last_os_error)?;
    let standard: FILE_STANDARD_INFO =
        crate::storage_intelligence::file_details::query(handle, FileStandardInfo)
            .ok_or_else(io::Error::last_os_error)?;
    let allocation = u64::try_from(standard.AllocationSize).map_err(|_| protected())?;
    if standard.DeletePending || standard.Directory {
        return Err(protected());
    }
    Ok(Stamp {
        identity: identity(file)?,
        changed: basic.ChangeTime,
        modified: meta.last_write_time(),
        bytes: meta.len(),
        allocation,
        links: standard.NumberOfLinks,
    })
}

fn pinned(root: &Path) -> io::Result<Vec<File>> {
    use std::os::windows::ffi::OsStrExt;
    let prefix = root.components().next().ok_or_else(protected)?;
    let disk: Vec<u16> = prefix.as_os_str().encode_wide().chain([92, 0]).collect();
    if unsafe { GetDriveTypeW(PCWSTR(disk.as_ptr())) } != 3 {
        return Err(protected());
    }
    pin_root(root)
}
pub(crate) fn chain_ids(chain: &[File]) -> io::Result<Vec<Identity>> {
    chain.iter().map(identity).collect()
}
fn file_age(meta: &Metadata, now: SystemTime) -> Option<u64> {
    let modified = meta.modified().ok()?;
    now.duration_since(modified).ok().map(|d| d.as_secs())
}
#[derive(Clone)]
pub(crate) struct Candidate {
    path: PathBuf,
    relative: PathBuf,
    stamp: Stamp,
    pub age_seconds: Option<u64>,
}
impl Candidate {
    pub fn path(&self) -> &Path {
        &self.path
    }
    pub fn relative(&self) -> &Path {
        &self.relative
    }
    pub fn bytes(&self) -> u64 {
        self.stamp.bytes
    }
    pub fn allocated(&self) -> u64 {
        self.stamp.allocation
    }
    pub fn single_link(&self) -> bool {
        self.stamp.links == 1
    }
}

pub(crate) struct RootPlan {
    root: PathBuf,
    identity: Vec<Identity>,
    pub candidates: Vec<Candidate>,
    pub skipped: Skipped,
    pub partial: bool,
}
fn reason(results: &mut Skipped, error: io::Error) {
    results.record(error);
}
#[derive(Default)]
pub(crate) struct Scan {
    seen: HashSet<Identity>,
    files: usize,
}
pub(crate) struct Scope<'a> {
    pub recursive: bool,
    pub age: Duration,
    pub cancel: Option<&'a AtomicBool>,
    pub deadline: Instant,
    pub budget: usize,
}
pub(crate) fn preview(
    root: &Path,
    scope: Scope<'_>,
    include: impl Fn(&Path, bool) -> bool,
    scan: &mut Scan,
) -> RootPlan {
    let mut result = RootPlan {
        root: root.to_path_buf(),
        identity: vec![],
        candidates: vec![],
        skipped: Skipped::default(),
        partial: false,
    };
    let chain = match pinned(root).and_then(|chain| {
        result.identity = chain_ids(&chain)?;
        Ok(chain)
    }) {
        Ok(chain) => chain,
        Err(e) => {
            reason(&mut result.skipped, e);
            return result;
        }
    };
    let now = SystemTime::now();
    // Keep only pending directory names. Each directory is checked again with pinned ancestors.
    let mut pending = vec![(root.to_path_buf(), 0u8)];
    let mut visited = 0;
    'scan: while let Some((dir, depth)) = pending.pop() {
        if scope.cancel.is_some_and(|t| t.load(Ordering::Relaxed))
            || Instant::now() >= scope.deadline
        {
            result.partial = true;
            break;
        }
        let local_chain;
        let parent = if dir == root {
            chain.last()
        } else {
            local_chain = match pinned(&dir) {
                Ok(c) => c,
                Err(e) => {
                    reason(&mut result.skipped, e);
                    continue;
                }
            };
            local_chain.last()
        };
        let parent = match parent.ok_or_else(protected).and_then(final_path) {
            Ok(p) => p,
            Err(e) => {
                reason(&mut result.skipped, e);
                continue;
            }
        };
        let entries = match fs::read_dir(&dir) {
            Ok(e) => e,
            Err(e) => {
                reason(&mut result.skipped, e);
                continue;
            }
        };
        for entry in entries {
            if scope.cancel.is_some_and(|t| t.load(Ordering::Relaxed))
                || Instant::now() >= scope.deadline
                || visited >= scope.budget
                || scan.files >= 40000
            {
                result.partial = true;
                break 'scan;
            }
            visited += 1;
            let entry = match entry {
                Ok(e) => e,
                Err(e) => {
                    reason(&mut result.skipped, e);
                    continue;
                }
            };
            let path = entry.path();
            let inspected = (|| -> io::Result<Option<Candidate>> {
                let initial = entry.metadata()?;
                if crate::metadata_is_reparse(&initial) || !include(&path, initial.is_dir()) {
                    return Err(protected());
                }
                if initial.is_dir() {
                    if scope.recursive && depth < 40 {
                        pending.push((path.clone(), depth + 1));
                    }
                    if scope.recursive && depth >= 40 {
                        result.partial = true;
                    }
                    return Ok(None);
                }
                let handle = open_entry(&path, false, OPEN_NO_RECALL, 0)?;
                let meta = handle.metadata()?;
                if denied_attributes(&meta) || !old_enough(&meta, now, scope.age) {
                    return Err(protected());
                }
                require_final_parent(&final_path(&handle)?, &parent)?;
                let stamp = stamp(&handle, &meta)?;
                if !scan.seen.insert(stamp.identity) {
                    result.skipped.duplicate += 1;
                    return Ok(None);
                }
                Ok(Some(Candidate {
                    relative: path
                        .strip_prefix(root)
                        .map_err(|_| protected())?
                        .to_path_buf(),
                    path,
                    stamp,
                    age_seconds: file_age(&meta, now),
                }))
            })();
            match inspected {
                Ok(Some(file)) => {
                    scan.files += 1;
                    result.candidates.push(file);
                }
                Ok(None) => {}
                Err(e) => reason(&mut result.skipped, e),
            }
        }
    }
    result
}
#[derive(Default)]
pub(crate) struct Applied {
    pub files: u64,
    pub logical: u64,
    pub allocated: u64,
    pub skipped: Skipped,
}
fn pinned_plan(plan: &RootPlan) -> io::Result<Vec<File>> {
    let chain = pinned(&plan.root)?;
    if chain_ids(&chain)? != plan.identity {
        return Err(changed());
    }
    Ok(chain)
}
#[derive(Debug)]
struct Changed;

impl std::fmt::Display for Changed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Cleanup object changed")
    }
}
impl std::error::Error for Changed {}

fn changed() -> io::Error {
    io::Error::other(Changed)
}
fn is_changed(e: &io::Error) -> bool {
    e.get_ref().is_some_and(|cause| cause.is::<Changed>())
}

fn recheck(candidate: &Candidate, remove: bool) -> io::Result<(Vec<File>, File)> {
    let parents = pinned(candidate.path.parent().ok_or_else(protected)?)?;
    let parent = final_path(parents.last().ok_or_else(protected)?)?;
    let handle = open_entry(&candidate.path, remove, OPEN_NO_RECALL, 0)?;
    let meta = handle.metadata()?;
    if denied_attributes(&meta) {
        return Err(protected());
    }
    require_final_parent(&final_path(&handle)?, &parent)?;
    if stamp(&handle, &meta)? != candidate.stamp {
        return Err(changed());
    }
    Ok((parents, handle))
}
pub(crate) fn pin_for_inspector(
    plan: &RootPlan,
    candidate: &Candidate,
) -> io::Result<(Vec<File>, File)> {
    let mut paths = pinned_plan(plan)?;
    let (parent, file) = recheck(candidate, false)?;
    paths.extend(parent);
    Ok((paths, file))
}
pub(crate) fn apply(
    plan: &RootPlan,
    indexes: &[usize],
    cancel: &AtomicBool,
    eligible: impl Fn(&Path) -> bool,
    mut progress: impl FnMut(),
) -> Applied {
    let mut report = Applied::default();
    let _chain = match pinned_plan(plan) {
        Ok(c) => c,
        Err(e) => {
            let count = indexes.len() as u64;
            if is_changed(&e) {
                report.skipped.changed = count;
            } else if e.kind() == io::ErrorKind::NotFound {
                report.skipped.missing = count;
            } else if e.kind() == io::ErrorKind::PermissionDenied {
                report.skipped.access = count;
            } else {
                report.skipped.protected = count;
            }
            return report;
        }
    };
    for &i in indexes {
        if cancel.load(Ordering::Relaxed) {
            break;
        }
        progress();
        let candidate = &plan.candidates[i];
        let completed = (|| -> io::Result<bool> {
            if !candidate.single_link()
                || !candidate.path.starts_with(&plan.root)
                || !eligible(&candidate.path)
            {
                return Err(protected());
            }
            let (_parents, file) = recheck(candidate, true)?;
            if cancel.load(Ordering::Relaxed) {
                return Ok(false);
            }
            delete_open_file(&file)?;
            drop(file);
            // Confirmation is about the exact directory entry after the delete disposition closed.
            match fs::symlink_metadata(&candidate.path) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(true),
                _ => {
                    report.skipped.unverified += 1;
                    Ok(false)
                }
            }
        })();
        match completed {
            Ok(true) => {
                report.files += 1;
                report.logical += candidate.bytes();
                report.allocated += candidate.allocated();
            }
            Ok(false) => {}
            Err(e) if is_changed(&e) => report.skipped.changed += 1,
            Err(e) if e.kind() == io::ErrorKind::NotFound => report.skipped.missing += 1,
            Err(e) => reason(&mut report.skipped, e),
        }
    }
    report
}

#[test]
fn preview_rejects_hardlinks_and_changed_files_and_verifies_removal() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Разрешено");
    fs::create_dir(&root).unwrap();
    let keep = tmp.path().join("keep");
    fs::write(&keep, "data").unwrap();
    fs::hard_link(&keep, root.join("hard")).unwrap();
    let old = root.join("old");
    let good = root.join("good");
    fs::write(&old, "old").unwrap();
    fs::write(&good, "good").unwrap();
    let token = AtomicBool::new(false);
    let p = preview(
        &root,
        Scope {
            recursive: true,
            age: Duration::ZERO,
            cancel: None,
            deadline: Instant::now() + Duration::from_secs(5),
            budget: 100,
        },
        |_, _| true,
        &mut Scan::default(),
    );
    fs::write(&old, "updated").unwrap();
    let r = apply(
        &p,
        &(0..p.candidates.len()).collect::<Vec<_>>(),
        &token,
        |_| true,
        || {},
    );
    assert_eq!((r.files, r.skipped.changed, r.skipped.protected), (1, 1, 1));
    assert!(!good.exists());
    assert!(old.exists());
    assert_eq!(fs::read_to_string(keep).unwrap(), "data");
}
#[test]
fn cleanup_inspector_refuses_replaced_object() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("preview");
    fs::create_dir(&root).unwrap();
    let file = root.join("item.txt");
    fs::write(&file, b"first").unwrap();
    let saved = preview(
        &root,
        Scope {
            recursive: false,
            age: Duration::ZERO,
            cancel: None,
            deadline: Instant::now() + Duration::from_secs(5),
            budget: 10,
        },
        |_, _| true,
        &mut Scan::default(),
    );
    assert!(pin_for_inspector(&saved, &saved.candidates[0]).is_ok());
    fs::rename(&file, fixture.path().join("prior.txt")).unwrap();
    fs::write(&file, b"other").unwrap();
    assert!(pin_for_inspector(&saved, &saved.candidates[0]).is_err());
    assert_eq!(fs::read(&file).unwrap(), b"other");
}

#[test]
fn replaced_root_fails_closed() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("root");
    fs::create_dir(&root).unwrap();
    let file = root.join("item");
    fs::write(&file, "old").unwrap();
    let p = preview(
        &root,
        Scope {
            recursive: true,
            age: Duration::ZERO,
            cancel: None,
            deadline: Instant::now() + Duration::from_secs(5),
            budget: 100,
        },
        |_, _| true,
        &mut Scan::default(),
    );
    fs::rename(&root, tmp.path().join("first")).unwrap();
    fs::create_dir(&root).unwrap();
    fs::write(&file, "new").unwrap();
    let r = apply(&p, &[0], &AtomicBool::new(false), |_| true, || {});
    assert_eq!(r.skipped.changed, 1);
    assert_eq!(fs::read_to_string(file).unwrap(), "new");
}

#[test]
fn shared_preview_detects_overlap_and_apply_honors_cancellation_and_scope() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("root");
    let nested = root.join("nested");
    fs::create_dir_all(&nested).unwrap();
    let a = nested.join("a.tmp");
    let b = nested.join("b.tmp");
    fs::write(&a, "first").unwrap();
    fs::write(&b, "second").unwrap();
    let scope = || Scope {
        recursive: true,
        age: Duration::ZERO,
        cancel: None,
        deadline: Instant::now() + Duration::from_secs(5),
        budget: 100,
    };
    let mut scan = Scan::default();
    let empty = preview(&nested, scope(), |_, _| false, &mut scan);
    assert!(empty.candidates.is_empty());
    let first = preview(&root, scope(), |_, _| true, &mut scan);
    assert_eq!(first.candidates.len(), 2);
    let shared = preview(&nested, scope(), |_, _| true, &mut scan);
    assert_eq!(shared.skipped.duplicate, 2);
    assert!(shared.candidates.is_empty());

    let cancel = AtomicBool::new(false);
    let scope_rejected = apply(&first, &[0, 1], &cancel, |_| false, || {});
    assert_eq!(scope_rejected.skipped.protected, 2);
    assert!(a.exists() && b.exists());

    let mut started = 0;
    let partial = apply(
        &first,
        &[0, 1],
        &cancel,
        |_| true,
        || {
            started += 1;
            if started == 2 {
                cancel.store(true, Ordering::Relaxed);
            }
        },
    );
    assert_eq!(partial.files, 1);
    assert_ne!(a.exists(), b.exists());
}

#[test]
fn replaced_and_missing_files_are_reported_separately() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("root");
    fs::create_dir(&root).unwrap();
    let a = root.join("a");
    let b = root.join("b");
    fs::write(&a, "old").unwrap();
    fs::write(&b, "gone").unwrap();
    let plan = preview(
        &root,
        Scope {
            recursive: true,
            age: Duration::ZERO,
            cancel: None,
            deadline: Instant::now() + Duration::from_secs(5),
            budget: 100,
        },
        |_, _| true,
        &mut Scan::default(),
    );
    fs::rename(&a, fixture.path().join("original")).unwrap();
    fs::write(&a, "new").unwrap();
    fs::remove_file(b).unwrap();
    let result = apply(&plan, &[0, 1], &AtomicBool::new(false), |_| true, || {});
    assert_eq!(result.files, 0);
    assert_eq!(result.skipped.changed, 1);
    assert_eq!(result.skipped.missing, 1);
    assert_eq!(fs::read_to_string(a).unwrap(), "new");
}
