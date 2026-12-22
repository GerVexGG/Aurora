use super::files::{self, SOURCE, Stamp};
use crate::aurora_core::contracts::{Category, Error};
use serde::Serialize;
use std::{fs::File, io::Read, path::Path};

#[derive(Serialize)]
pub(crate) struct Section {
    name: String,
    raw_bytes: u32,
    virtual_bytes: u32,
}
#[derive(Serialize)]
pub(crate) struct Executable {
    architecture: &'static str,
    pe_type: &'static str,
    header_bytes: u32,
    sections: Vec<Section>,
    version: Version,
    signature: Signature,
}
#[derive(Default, Serialize)]
pub(crate) struct Version {
    product: Option<String>,
    description: Option<String>,
    file_version: Option<String>,
    product_version: Option<String>,
    pub(crate) company: Option<String>,
}
#[derive(Serialize)]
struct Signature {
    status: &'static str,
    code: String,
    publisher: Option<String>,
    timestamp_ms: Option<u64>,
    scope: &'static str,
}

fn malformed() -> Error {
    Error::new(
        "invalid_pe",
        Category::InvalidInput,
        SOURCE,
        "Заголовок PE повреждён или выходит за предел чтения.",
    )
}

pub(super) fn inspect(mut file: File, path: &Path, stamp: Stamp) -> Result<Executable, Error> {
    use object::{
        endian::LittleEndian as LE,
        read::pe::{ImageNtHeaders, ImageOptionalHeader, PeFile, PeFile32, PeFile64},
    };
    let mut header = Vec::new();
    (&mut file)
        .take(1024 * 1024)
        .read_to_end(&mut header)
        .map_err(|e| files::file_error(&e))?;
    if !header.starts_with(b"MZ") {
        return Err(Error::new(
            "unsupported_pe",
            Category::Unsupported,
            SOURCE,
            "Проверка исполняемого файла доступна для формата PE.",
        ));
    }
    fn fields<'a, P: ImageNtHeaders>(
        file: PeFile<'a, P>,
        kind: &'static str,
        len: u64,
    ) -> Result<(&'static str, &'static str, u32, Vec<Section>), Error> {
        let nt = file.nt_headers();
        let architecture = match nt.file_header().machine.get(LE).0 {
            0x14c => "x86",
            0x8664 => "x64",
            0xaa64 => "ARM64",
            0xa641 => "ARM64EC",
            _ => "Другая архитектура",
        };
        let header_bytes = nt.optional_header().size_of_headers();
        if header_bytes == 0 || u64::from(header_bytes) > len {
            return Err(malformed());
        }
        let table = file.section_table();
        if table.len() > 96 {
            return Err(malformed());
        }
        let mut secs = Vec::new();
        for section in table.iter() {
            let bytes = section.size_of_raw_data.get(LE);
            if bytes > 0 && u64::from(section.pointer_to_raw_data.get(LE)) + u64::from(bytes) > len
            {
                return Err(malformed());
            }
            secs.push(Section {
                name: String::from_utf8_lossy(&section.name)
                    .trim_matches('\0')
                    .to_owned(),
                raw_bytes: bytes,
                virtual_bytes: section.virtual_size.get(LE),
            });
        }
        Ok((architecture, kind, header_bytes, secs))
    }
    let (architecture, pe_type, header_bytes, sections) =
        match object::FileKind::parse(&*header).ok() {
            Some(object::FileKind::Pe32) => fields(
                PeFile32::parse(&*header).map_err(|_| malformed())?,
                "PE32",
                stamp.size,
            )?,
            Some(object::FileKind::Pe64) => fields(
                PeFile64::parse(&*header).map_err(|_| malformed())?,
                "PE32+",
                stamp.size,
            )?,
            _ => return Err(malformed()),
        };
    let (version, signature) = windows_details(&file, path);
    files::verify(&file, stamp)?;
    Ok(Executable {
        architecture,
        pe_type,
        header_bytes,
        sections,
        version,
        signature,
    })
}

#[cfg(windows)]
pub(crate) fn version_info(wide: &[u16]) -> Version {
    use std::ffi::c_void;
    use windows::{
        Win32::Storage::FileSystem::{
            GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW,
        },
        core::PCWSTR,
    };
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(wide.as_ptr()), None) };
    if size == 0 || size > 1024 * 1024 {
        return Version::default();
    }
    let mut data = vec![0u32; (size as usize).div_ceil(4)];
    if unsafe { GetFileVersionInfoW(PCWSTR(wide.as_ptr()), None, size, data.as_mut_ptr().cast()) }
        .is_err()
    {
        return Version::default();
    }
    let query = |key: &str| -> Option<(*mut c_void, u32)> {
        let key: Vec<u16> = key.encode_utf16().chain([0]).collect();
        let mut ptr = std::ptr::null_mut();
        let mut count = 0;
        unsafe {
            VerQueryValueW(
                data.as_ptr().cast(),
                PCWSTR(key.as_ptr()),
                &mut ptr,
                &mut count,
            )
        }
        .as_bool()
        .then_some((ptr, count))
        .filter(|(ptr, size)| !ptr.is_null() && *size != 0)
    };
    let mut translations = Vec::new();
    if let Some((ptr, len)) = query(r"\VarFileInfo\Translation") {
        let data = unsafe { std::slice::from_raw_parts(ptr.cast::<u8>(), len.min(128) as usize) };
        for lan in data.as_chunks::<4>().0 {
            translations.push((
                u16::from_le_bytes([lan[0], lan[1]]),
                u16::from_le_bytes([lan[2], lan[3]]),
            ));
        }
    }
    translations.push((0x0409, 0x04b0));
    let value = |name| {
        translations.iter().find_map(|(lang, code)| {
            let (p, len) = query(&format!(r"\StringFileInfo\{lang:04X}{code:04X}\{name}"))?;
            let data =
                unsafe { std::slice::from_raw_parts(p.cast::<u16>(), len.min(512) as usize) };
            let value = String::from_utf16_lossy(data)
                .trim_end_matches('\0')
                .to_owned();
            (!value.is_empty()).then_some(value)
        })
    };
    Version {
        product: value("ProductName"),
        description: value("FileDescription"),
        file_version: value("FileVersion"),
        product_version: value("ProductVersion"),
        company: value("CompanyName"),
    }
}

#[cfg(windows)]
fn windows_details(file: &File, path: &Path) -> (Version, Signature) {
    use std::os::windows::{ffi::OsStrExt, io::AsRawHandle};
    use windows::{
        Win32::{
            Foundation::{FILETIME, HANDLE, HWND},
            Security::{
                Cryptography::{CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW},
                WinTrust::*,
            },
        },
        core::PCWSTR,
    };
    let resolved = crate::cleanup_fs::final_path(file).unwrap_or_else(|_| path.to_path_buf());
    let wide: Vec<u16> = resolved.as_os_str().encode_wide().chain([0]).collect();
    fn unix(value: FILETIME) -> Option<u64> {
        let ticks = (u64::from(value.dwHighDateTime) << 32) | u64::from(value.dwLowDateTime);
        ticks
            .checked_sub(116_444_736_000_000_000)
            .map(|n| n / 10000)
    }
    let mut doc = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: PCWSTR(wide.as_ptr()),
        hFile: HANDLE(file.as_raw_handle()),
        ..Default::default()
    };
    let mut trust = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL | WTD_REVOCATION_CHECK_NONE,
        ..Default::default()
    };
    trust.Anonymous.pFile = &mut doc;
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    let code = unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut action,
            (&mut trust as *mut WINTRUST_DATA).cast(),
        )
    } as u32;
    let status = match code {
        0 => "valid",
        0x800b0100 => "unsigned",
        0x80096010 | 0x80096004 | 0x80096005 => "invalid",
        0x800b0004 | 0x800b0101 | 0x800b0109 | 0x800b010a | 0x800b010c | 0x800b0111 => "untrusted",
        0x800b0001..=0x800b0003 => "unsupported",
        _ => "verification_unavailable",
    };
    let mut publisher = None;
    let mut timestamp_ms = None;
    if !trust.hWVTStateData.0.is_null() {
        let provider = unsafe { WTHelperProvDataFromStateData(trust.hWVTStateData) };
        if !provider.is_null() {
            let signer = unsafe { WTHelperGetProvSignerFromChain(provider, 0, false, 0) };
            if !signer.is_null() {
                let cert = unsafe { WTHelperGetProvCertFromChain(signer, 0) };
                if !cert.is_null() && !unsafe { (*cert).pCert }.is_null() {
                    let mut name = [0u16; 512];
                    // The publisher is the subject. An issuer name is not a publisher identity.
                    let n = unsafe {
                        CertGetNameStringW(
                            (*cert).pCert,
                            CERT_NAME_SIMPLE_DISPLAY_TYPE,
                            0,
                            None,
                            Some(&mut name),
                        )
                    };
                    if n > 1 && n as usize <= name.len() {
                        publisher = Some(String::from_utf16_lossy(&name[..(n - 1) as usize]));
                    }
                }
                if code == 0 {
                    let timestamp = unsafe { WTHelperGetProvSignerFromChain(provider, 0, true, 0) };
                    if !timestamp.is_null() && unsafe { (*timestamp).dwError } == 0 {
                        timestamp_ms = unix(unsafe { (*signer).sftVerifyAsOf });
                    }
                }
            }
        }
    }
    trust.dwStateAction = WTD_STATEACTION_CLOSE;
    unsafe {
        WinVerifyTrust(
            HWND::default(),
            &mut action,
            (&mut trust as *mut WINTRUST_DATA).cast(),
        );
    }
    (
        version_info(&wide),
        Signature {
            status,
            code: format!("0x{code:08X}"),
            publisher,
            timestamp_ms,
            scope: "Встроенная Authenticode-подпись · локальное доверие Windows · проверка отзыва и подписей из каталогов не выполняется",
        },
    )
}

#[cfg(not(windows))]
fn windows_details(_: &File, _: &Path) -> (Version, Signature) {
    (
        Version::default(),
        Signature {
            status: "unsupported",
            code: String::new(),
            publisher: None,
            timestamp_ms: None,
            scope: "Authenticode проверяется в Windows.",
        },
    )
}
