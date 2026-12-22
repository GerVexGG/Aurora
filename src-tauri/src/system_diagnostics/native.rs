use super::contracts::Availability;
use std::collections::BTreeMap;

pub(super) const FIRMWARE: &str = "GetFirmwareType";
pub(super) const TPM: &str = "Windows TBS · Tbsi_GetDeviceInfo";
pub(super) const EFFICIENCY: &str = "GetLogicalProcessorInformationEx · EfficiencyClass";

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Boot {
    Uefi,
    Legacy,
    Unknown,
}

impl Boot {
    pub fn label(self) -> Option<&'static str> {
        match self {
            Self::Uefi => Some("UEFI"),
            Self::Legacy => Some("Legacy"),
            Self::Unknown => None,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum Tpm {
    Version(&'static str),
    NotPresent,
    Unknown(u32),
}

pub(super) fn tpm_result(result: u32, version: u32) -> Tpm {
    match (result, version) {
        (0, 1) => Tpm::Version("1.2"),
        (0, 2) => Tpm::Version("2.0"),
        (0x8028_400f, _) => Tpm::NotPresent,
        _ => Tpm::Unknown(result),
    }
}

#[cfg(windows)]
#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetFirmwareType(result: *mut u32) -> i32;
    fn GetLogicalProcessorInformationEx(relation: u32, buffer: *mut u8, length: *mut u32) -> i32;
}

#[cfg(windows)]
pub(super) fn boot() -> Boot {
    let mut kind = 0_u32;
    if unsafe { GetFirmwareType(&mut kind) } == 0 {
        return Boot::Unknown;
    }
    match kind {
        1 => Boot::Legacy,
        2 => Boot::Uefi,
        _ => Boot::Unknown,
    }
}

#[cfg(not(windows))]
pub(super) fn boot() -> Boot {
    Boot::Unknown
}

#[cfg(windows)]
pub(super) fn tpm() -> Tpm {
    #[link(name = "tbs")]
    unsafe extern "system" {
        fn Tbsi_GetDeviceInfo(size: u32, output: *mut u32) -> u32;
    }
    let mut data = [0_u32; 4];
    let result = unsafe { Tbsi_GetDeviceInfo(16, data.as_mut_ptr()) };
    tpm_result(result, data[1])
}

#[cfg(not(windows))]
pub(super) fn tpm() -> Tpm {
    Tpm::Unknown(0)
}

pub(super) fn parse_efficiency(mut items: &[u8]) -> Option<BTreeMap<u8, u32>> {
    let mut classes = BTreeMap::new();
    while !items.is_empty() {
        let kind = u32::from_le_bytes(items.get(..4)?.try_into().ok()?);
        let length = u32::from_le_bytes(items.get(4..8)?.try_into().ok()?) as usize;
        if kind != 0 || length < 32 || length > items.len() {
            return None;
        }
        *classes.entry(items[9]).or_default() += 1;
        items = &items[length..];
    }
    (!classes.is_empty()).then_some(classes)
}

#[cfg(windows)]
pub(super) fn efficiency() -> Option<BTreeMap<u8, u32>> {
    let mut length = 0_u32;
    unsafe { GetLogicalProcessorInformationEx(0, std::ptr::null_mut(), &mut length) };
    if !(32..=1024 * 1024).contains(&length) {
        return None;
    }
    // PROCESSOR_RELATIONSHIP is aligned to pointer width.
    let mut words = vec![0_u64; (length as usize).div_ceil(8)];
    let ptr = words.as_mut_ptr().cast::<u8>();
    if unsafe { GetLogicalProcessorInformationEx(0, ptr, &mut length) } == 0
        || length as usize > words.len() * 8
    {
        return None;
    }
    parse_efficiency(unsafe { std::slice::from_raw_parts(ptr, length as usize) })
}

#[cfg(not(windows))]
pub(super) fn efficiency() -> Option<BTreeMap<u8, u32>> {
    None
}

pub(super) fn instruction_sets() -> Vec<&'static str> {
    #[cfg(any(target_arch = "x86", target_arch = "x86_64"))]
    {
        use std::is_x86_feature_detected as feature;
        [
            ("SSE2", feature!("sse2")),
            ("SSE3", feature!("sse3")),
            ("SSSE3", feature!("ssse3")),
            ("SSE4.1", feature!("sse4.1")),
            ("SSE4.2", feature!("sse4.2")),
            ("AES", feature!("aes")),
            ("AVX", feature!("avx")),
            ("AVX2", feature!("avx2")),
            ("AVX-512F", feature!("avx512f")),
            ("FMA", feature!("fma")),
            ("BMI1", feature!("bmi1")),
            ("BMI2", feature!("bmi2")),
        ]
        .into_iter()
        .filter_map(|(name, active)| active.then_some(name))
        .collect()
    }
    #[cfg(not(any(target_arch = "x86", target_arch = "x86_64")))]
    Vec::new()
}

#[cfg(target_arch = "x86_64")]
pub(super) fn intel_hybrid() -> bool {
    use std::arch::x86_64::{__cpuid, __cpuid_count};
    let leaf = __cpuid(0);
    leaf.eax >= 7
        && [leaf.ebx, leaf.edx, leaf.ecx] == [0x756e6547, 0x49656e69, 0x6c65746e]
        && (__cpuid_count(7, 0).edx & (1 << 15)) != 0
}

#[cfg(not(target_arch = "x86_64"))]
pub(super) fn intel_hybrid() -> bool {
    false
}

pub(super) fn secure_boot(
    boot: Boot,
    value: Option<bool>,
    status: Availability,
) -> (Option<bool>, Availability) {
    if boot == Boot::Legacy {
        return (None, Availability::Unsupported);
    }
    (
        value,
        if value.is_some() {
            Availability::Available
        } else {
            status
        },
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn firmware_and_tpm_preserve_unknown_and_negative_results() {
        assert_eq!(Boot::Uefi.label(), Some("UEFI"));
        assert_eq!(Boot::Legacy.label(), Some("Legacy"));
        assert_eq!(
            secure_boot(Boot::Uefi, Some(true), Availability::Unknown),
            (Some(true), Availability::Available)
        );
        assert_eq!(
            secure_boot(Boot::Uefi, Some(false), Availability::Unknown),
            (Some(false), Availability::Available)
        );
        assert_eq!(
            secure_boot(Boot::Uefi, None, Availability::AccessDenied),
            (None, Availability::AccessDenied)
        );
        assert_eq!(
            secure_boot(Boot::Legacy, None, Availability::Unknown).1,
            Availability::Unsupported
        );
        assert_eq!(tpm_result(0, 1), Tpm::Version("1.2"));
        assert_eq!(tpm_result(0, 2), Tpm::Version("2.0"));
        assert_eq!(tpm_result(0x8028_400f, 0), Tpm::NotPresent);
        assert_eq!(tpm_result(5, 0), Tpm::Unknown(5));
    }

    #[test]
    fn efficiency_counts_cores_across_two_classes() {
        let mut core = [0_u8; 32];
        core[4] = 32;
        let mut list = core.repeat(8);
        core[9] = 1;
        list.extend(core.repeat(8));
        assert_eq!(
            parse_efficiency(&list),
            Some(BTreeMap::from([(0, 8), (1, 8)]))
        );
        assert!(parse_efficiency(&list[..list.len() - 1]).is_none());
    }
}
