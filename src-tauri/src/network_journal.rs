use std::ffi::c_void;
use std::ptr;
use windows::Win32::Foundation::{CloseHandle, ERROR_SUCCESS, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{GetSecurityInfo, SE_REGISTRY_KEY};
use windows::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, ACL_SIZE_INFORMATION, AclSizeInformation,
    DACL_SECURITY_INFORMATION, GetAce, GetAclInformation, IsValidSid, IsWellKnownSid,
    OWNER_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR, PSID, WinBuiltinAdministratorsSid,
    WinLocalSystemSid,
};
use windows::Win32::System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject};
use windows::core::w;
use winreg::enums::{
    HKEY_LOCAL_MACHINE, KEY_CREATE_SUB_KEY, KEY_READ, KEY_SET_VALUE, KEY_WOW64_64KEY, REG_BINARY,
};
use winreg::transaction::Transaction;
use winreg::{RegKey, RegValue};

const KEY_NAME: &str = "Gervex.AURORA.NetworkOptimizer.v2";
const VALUE_NAME: &str = "Journal";
const TRUST_ERROR: &str =
    "Не подтверждена защита системного журнала Network Optimizer. Изменения сети остановлены.";

fn trusted_sid(sid: PSID) -> bool {
    unsafe {
        !sid.0.is_null()
            && IsValidSid(sid).as_bool()
            && (IsWellKnownSid(sid, WinLocalSystemSid).as_bool()
                || IsWellKnownSid(sid, WinBuiltinAdministratorsSid).as_bool())
    }
}

fn read_only_ace(mask: u32) -> bool {
    const READ: u32 = 0x8000_0000 | 0x0010_0000 | 0x0002_0000 | 0x0019;
    mask & !READ == 0
}

fn verify_key(key: &RegKey) -> Result<(), String> {
    struct Descriptor(PSECURITY_DESCRIPTOR);
    impl Drop for Descriptor {
        fn drop(&mut self) {
            if !self.0.0.is_null() {
                unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
            }
        }
    }
    let mut descriptor = Descriptor(PSECURITY_DESCRIPTOR::default());
    let mut owner = PSID::default();
    let mut dacl: *mut ACL = ptr::null_mut();
    let rights = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let status = unsafe {
        GetSecurityInfo(
            HANDLE(key.raw_handle() as *mut c_void),
            SE_REGISTRY_KEY,
            rights,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor.0),
        )
    };
    if status != ERROR_SUCCESS || dacl.is_null() || !trusted_sid(owner) {
        return Err(TRUST_ERROR.into());
    }
    let mut info = ACL_SIZE_INFORMATION::default();
    unsafe {
        GetAclInformation(
            dacl,
            (&raw mut info).cast(),
            size_of::<ACL_SIZE_INFORMATION>() as u32,
            AclSizeInformation,
        )
    }
    .map_err(|_| TRUST_ERROR.to_owned())?;
    for index in 0..info.AceCount {
        let mut ace = ptr::null_mut();
        unsafe { GetAce(dacl, index, &mut ace) }.map_err(|_| TRUST_ERROR.to_owned())?;
        if ace.is_null() {
            return Err(TRUST_ERROR.into());
        }
        let header = unsafe { &*ace.cast::<ACE_HEADER>() };
        if header.AceFlags & 0x08 != 0 {
            continue;
        } // INHERIT_ONLY_ACE
        match header.AceType {
            0 if usize::from(header.AceSize) >= size_of::<ACCESS_ALLOWED_ACE>() => {
                let entry = unsafe { &*ace.cast::<ACCESS_ALLOWED_ACE>() };
                let sid = PSID((&raw const entry.SidStart).cast_mut().cast());
                if !trusted_sid(sid) && !read_only_ace(entry.Mask) {
                    return Err(TRUST_ERROR.into());
                }
            }
            1 => {} // ACCESS_DENIED_ACE
            _ => return Err(TRUST_ERROR.into()),
        }
    }
    Ok(())
}

fn open_key(write: bool) -> Result<Option<RegKey>, String> {
    let machine = RegKey::predef(HKEY_LOCAL_MACHINE);
    let flags = KEY_READ | KEY_WOW64_64KEY;
    let parent_access = flags | if write { KEY_CREATE_SUB_KEY } else { 0 };
    let software = machine
        .open_subkey_with_flags("SOFTWARE", parent_access)
        .map_err(|e| e.to_string())?;
    if write {
        // Verify the parent before opening or creating a durable journal.
        verify_key(&software)?;
    }
    let access = flags | if write { KEY_SET_VALUE } else { 0 };
    let key = match software.open_subkey_with_flags(KEY_NAME, access) {
        Ok(key) => key,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound && write => {
            software
                .create_subkey_with_flags(KEY_NAME, access)
                .map_err(|e| e.to_string())?
                .0
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(error) => return Err(format!("Не удалось открыть системный журнал сети: {error}")),
    };
    verify_key(&key)?;
    Ok(Some(key))
}

pub(crate) fn read() -> Result<Option<Vec<u8>>, String> {
    let Some(key) = open_key(false)? else {
        return Ok(None);
    };
    match key.get_raw_value(VALUE_NAME) {
        Ok(value) if value.vtype == REG_BINARY => Ok(Some(value.bytes)),
        Ok(_) => Err("Неизвестный формат системного журнала сети".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(format!(
            "Не удалось прочитать системный журнал сети: {error}"
        )),
    }
}

pub(crate) fn write(bytes: Vec<u8>) -> Result<(), String> {
    let _verified = open_key(true)?.ok_or(TRUST_ERROR)?;
    let transaction = Transaction::new()
        .map_err(|error| format!("Не удалось начать транзакцию журнала сети: {error}"))?;
    let key = RegKey::predef(HKEY_LOCAL_MACHINE)
        .open_subkey_transacted_with_flags(
            format!("SOFTWARE\\{KEY_NAME}"),
            &transaction,
            KEY_READ | KEY_SET_VALUE | KEY_WOW64_64KEY,
        )
        .map_err(|error| format!("Не удалось открыть журнал сети в транзакции: {error}"))?;
    let expected = RegValue {
        bytes,
        vtype: REG_BINARY,
    };
    key.set_raw_value(VALUE_NAME, &expected)
        .map_err(|error| format!("Не удалось сохранить системный журнал сети: {error}"))?;
    let actual = key
        .get_raw_value(VALUE_NAME)
        .map_err(|error| error.to_string())?;
    if actual.vtype != expected.vtype || actual.bytes != expected.bytes {
        return Err("Windows не подтвердила данные системного журнала сети".into());
    }
    drop(key);
    transaction
        .commit()
        .map_err(|error| format!("Запись журнала сети не подтверждена: {error}"))
}

pub(crate) struct RegistryGuard(HANDLE);

impl RegistryGuard {
    pub(crate) fn acquire() -> Result<Self, String> {
        let handle =
            unsafe { CreateMutexW(None, false, w!("Global\\Gervex.AURORA.NetworkOptimizer.v2")) }
                .map_err(|error| format!("Не удалось согласовать изменения сети: {error}"))?;
        match unsafe { WaitForSingleObject(handle, 0) }.0 {
            0 | 128 => Ok(Self(handle)), // WAIT_OBJECT_0 or WAIT_ABANDONED
            _ => {
                let _ = unsafe { CloseHandle(handle) };
                Err("Network Optimizer занят другим экземпляром".into())
            }
        }
    }
}

impl Drop for RegistryGuard {
    fn drop(&mut self) {
        let _ = unsafe { ReleaseMutex(self.0) };
        let _ = unsafe { CloseHandle(self.0) };
    }
}

#[test]
fn network_journal_acl_rejects_untrusted_mutation_permissions() {
    assert!(read_only_ace(0x0002_0019));
    for mask in [
        0x0002,
        0x0004,
        0x0001_0000,
        0x0004_0000,
        0x0008_0000,
        0x1000_0000,
    ] {
        assert!(!read_only_ace(mask));
    }
}
