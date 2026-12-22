use crate::aurora_core::contracts::Error;
use serde::Serialize;
use std::fs::File;

#[derive(Serialize)]
pub(crate) struct Ace {
    kind: &'static str,
    ace_type: u8,
    sid: Option<String>,
    mask: Option<String>,
    inherited: bool,
    flags: u8,
}
#[derive(Serialize)]
pub(crate) struct Security {
    owner: Option<String>,
    owner_sid: Option<String>,
    acl_status: &'static str,
    aces: Vec<Ace>,
    truncated: bool,
    integrity: Vec<Ace>,
    integrity_available: bool,
}

#[cfg(windows)]
pub(super) fn read(file: &File) -> Result<Security, Error> {
    use std::{ffi::c_void, os::windows::io::AsRawHandle};
    use windows::{
        Win32::{
            Foundation::{HANDLE, HLOCAL, LocalFree},
            Security::{self, Authorization::*},
        },
        core::{PCWSTR, PWSTR},
    };
    struct Local(*mut c_void);
    impl Drop for Local {
        fn drop(&mut self) {
            if !self.0.is_null() {
                unsafe {
                    let _ = LocalFree(Some(HLOCAL(self.0)));
                }
            }
        }
    }
    fn sid_string(sid: Security::PSID) -> Option<String> {
        if sid.0.is_null() {
            return None;
        }
        let mut text = PWSTR::null();
        unsafe {
            ConvertSidToStringSidW(sid, &mut text).ok()?;
        }
        let _memory = Local(text.0.cast());
        unsafe { text.to_string().ok() }
    }
    fn owner_name(sid: Security::PSID) -> Option<String> {
        if sid.0.is_null() {
            return None;
        }
        // Resolve standard local principals without contacting a domain controller.
        let id = sid_string(sid)?;
        match id.as_str() {
            "S-1-5-18" => Some("SYSTEM".into()),
            "S-1-5-19" => Some("LOCAL SERVICE".into()),
            "S-1-5-20" => Some("NETWORK SERVICE".into()),
            "S-1-5-32-544" => Some("BUILTIN\\Administrators".into()),
            "S-1-5-32-545" => Some("BUILTIN\\Users".into()),
            _ => {
                let mut sid_type = Security::SID_NAME_USE::default();
                let machine: Vec<u16> = std::env::var_os("COMPUTERNAME")
                    .map(|n| {
                        use std::os::windows::ffi::OsStrExt;
                        n.encode_wide().chain([0]).collect()
                    })
                    .unwrap_or_default();
                if machine.is_empty() {
                    return None;
                }
                let mut account = [0u16; 256];
                let mut domain = [0u16; 256];
                let mut n = account.len() as u32;
                let mut d = domain.len() as u32;
                unsafe {
                    Security::LookupAccountSidW(
                        PCWSTR(machine.as_ptr()),
                        sid,
                        Some(PWSTR(account.as_mut_ptr())),
                        &mut n,
                        Some(PWSTR(domain.as_mut_ptr())),
                        &mut d,
                        &mut sid_type,
                    )
                    .ok()?;
                }
                let account = String::from_utf16_lossy(account.get(..n as usize)?);
                let domain = String::from_utf16_lossy(domain.get(..d as usize)?);
                Some(if domain.is_empty() {
                    account
                } else {
                    format!("{domain}\\{account}")
                })
            }
        }
    }
    fn parse_acl(acl: *mut Security::ACL) -> (Vec<Ace>, bool) {
        if acl.is_null() {
            return (Vec::new(), false);
        }
        let count = unsafe { (*acl).AceCount as u32 };
        let mut output = Vec::new();
        for i in 0..count.min(256) {
            let mut ace = std::ptr::null_mut::<c_void>();
            if unsafe { Security::GetAce(acl, i, &mut ace) }.is_err() || ace.is_null() {
                return (output, true);
            }
            let head = unsafe { &*ace.cast::<Security::ACE_HEADER>() };
            let kind = match head.AceType {
                0 | 5 | 9 | 11 => "allow",
                1 | 6 | 10 | 12 => "deny",
                17 => "mandatory_label",
                _ => "other",
            };
            let bytes =
                unsafe { std::slice::from_raw_parts(ace.cast::<u8>(), usize::from(head.AceSize)) };
            let mask = bytes
                .get(4..8)
                .map(|bytes| format!("0x{:08X}", u32::from_le_bytes(bytes.try_into().unwrap())));
            let sid_at = match head.AceType {
                0 | 1 | 2 | 3 | 9 | 10 | 13 | 17 => Some(8),
                5 | 6 | 7 | 8 | 11 | 12 | 15 | 16 => bytes.get(8..12).map(|data| {
                    let flags = u32::from_le_bytes(data.try_into().unwrap());
                    12 + 16 * usize::from(flags & 1 != 0) + 16 * usize::from(flags & 2 != 0)
                }),
                _ => None,
            };
            let sid = sid_at.and_then(|n| {
                let data = bytes.get(n..)?;
                let num = *data.get(1)? as usize;
                if data.len() < 8 + 4 * num {
                    return None;
                }
                let sid = Security::PSID(data.as_ptr().cast_mut().cast());
                (unsafe { Security::IsValidSid(sid) }.as_bool())
                    .then(|| sid_string(sid))
                    .flatten()
            });
            output.push(Ace {
                kind,
                ace_type: head.AceType,
                sid,
                mask,
                inherited: head.AceFlags & 16 != 0,
                flags: head.AceFlags,
            });
        }
        (output, count > 256)
    }
    let handle = HANDLE(file.as_raw_handle());
    let mut owner = Security::PSID::default();
    let mut descriptor = Security::PSECURITY_DESCRIPTOR::default();
    let mut dacl = std::ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            Security::OWNER_SECURITY_INFORMATION | Security::DACL_SECURITY_INFORMATION,
            Some(&mut owner),
            None,
            Some(&mut dacl),
            None,
            Some(&mut descriptor),
        )
    };
    let _memory = Local(descriptor.0);
    if status.0 != 0 {
        return Err(super::files::file_error(
            &std::io::Error::from_raw_os_error(status.0 as i32),
        ));
    }
    let (aces, truncated) = parse_acl(dacl);
    let mut labels = std::ptr::null_mut();
    let mut label_desc = Security::PSECURITY_DESCRIPTOR::default();
    let label_status = unsafe {
        GetSecurityInfo(
            handle,
            SE_FILE_OBJECT,
            Security::LABEL_SECURITY_INFORMATION,
            None,
            None,
            None,
            Some(&mut labels),
            Some(&mut label_desc),
        )
    };
    let _labels = Local(label_desc.0);
    let (integrity, more) = if label_status.0 == 0 {
        parse_acl(labels)
    } else {
        (Vec::new(), false)
    };
    Ok(self::Security {
        owner: owner_name(owner),
        owner_sid: sid_string(owner),
        acl_status: if dacl.is_null() {
            "null_acl"
        } else {
            "available"
        },
        aces,
        truncated: truncated || more,
        integrity,
        integrity_available: label_status.0 == 0,
    })
}

#[cfg(not(windows))]
pub(super) fn read(_: &File) -> Result<Security, Error> {
    Err(Error::new(
        "acl_unsupported",
        crate::aurora_core::contracts::Category::Unsupported,
        "storage",
        "ACL доступен в Windows.",
    ))
}
