use super::contracts::safe_text;

const SOURCE: &str = "GetSystemFirmwareTable · SMBIOS";
pub(super) const SMBIOS: &str = SOURCE;

#[derive(Clone, Debug, Default)]
pub(super) struct Board {
    pub manufacturer: Option<String>,
    pub model: Option<String>,
    pub revision: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct Bios {
    pub vendor: Option<String>,
    pub version: Option<String>,
    pub date: Option<String>,
}

#[derive(Clone, Debug, Default)]
pub(super) struct MemoryDevice {
    array: u16,
    pub slot: Option<String>,
    pub bank: Option<String>,
    pub manufacturer: Option<String>,
    pub part: Option<String>,
    pub bytes: Option<u64>,
    pub kind: Option<&'static str>,
    pub speed: Option<u32>,
    pub configured: Option<u32>,
    pub ranks: Option<u8>,
}

impl MemoryDevice {
    pub fn comparison_id(&self) -> Option<String> {
        let slot = self.slot.as_deref()?.trim().to_lowercase();
        if slot.is_empty() {
            return None;
        }
        let bank = self
            .bank
            .as_deref()
            .unwrap_or_default()
            .trim()
            .to_lowercase();
        Some(format!("{}:{}:{}", slot.len(), slot, bank))
    }
}

#[derive(Clone, Debug, Default)]
pub(super) struct FirmwareInventory {
    pub board: Board,
    pub bios: Bios,
    pub ram: Vec<MemoryDevice>,
    pub correction: Vec<u8>,
    pub slots: Option<u32>,
    pub version: (u8, u8),
    pub partial: bool,
}

fn number16(body: &[u8], offset: usize) -> Option<u16> {
    Some(u16::from_le_bytes(
        body.get(offset..offset + 2)?.try_into().ok()?,
    ))
}

fn number32(body: &[u8], offset: usize) -> Option<u32> {
    Some(u32::from_le_bytes(
        body.get(offset..offset + 4)?.try_into().ok()?,
    ))
}

fn text(body: &[u8], offset: usize, strings: &[u8]) -> Option<String> {
    let index = usize::from(*body.get(offset)?).checked_sub(1)?;
    let bytes = strings.split(|&c| c == 0).nth(index)?;
    safe_text(&String::from_utf8_lossy(bytes))
}

fn capacity(body: &[u8]) -> Option<Option<u64>> {
    let size = number16(body, 0x0c)?;
    match size {
        0 => None,
        0xffff => Some(None),
        0x7fff => Some(
            number32(body, 0x1c)
                .map(|n| n & 0x7fff_ffff)
                .filter(|&n| n > 0)
                .map(|n| u64::from(n) << 20),
        ),
        x if x & 0x8000 != 0 => Some(Some(u64::from(x & 0x7fff) << 10)),
        x => Some(Some(u64::from(x) << 20)),
    }
}

fn speed(body: &[u8], legacy: usize, extended: usize) -> Option<u32> {
    match number16(body, legacy)? {
        0 => None,
        0xffff => number32(body, extended).filter(|&n| n > 0 && n <= 0x7fff_ffff),
        value => Some(u32::from(value)),
    }
}

fn memory(body: &[u8], strings: &[u8], version: (u8, u8)) -> Option<MemoryDevice> {
    let bytes = capacity(body)?;
    let kind = match *body.get(0x12).unwrap_or(&0) {
        0x0f => Some("SDRAM"),
        0x12 => Some("DDR"),
        0x13 => Some("DDR2"),
        0x18 => Some("DDR3"),
        0x1a => Some("DDR4"),
        0x1b => Some("LPDDR"),
        0x1c => Some("LPDDR2"),
        0x1d => Some("LPDDR3"),
        0x1e => Some("LPDDR4"),
        0x22 => Some("DDR5"),
        0x23 => Some("LPDDR5"),
        0x24 => Some("HBM3"),
        _ => None,
    };
    let mt = version >= (3, 1);
    Some(MemoryDevice {
        array: number16(body, 4)?,
        slot: text(body, 0x10, strings),
        bank: text(body, 0x11, strings),
        manufacturer: text(body, 0x17, strings),
        part: text(body, 0x1a, strings),
        bytes,
        kind,
        speed: if mt { speed(body, 0x15, 0x54) } else { None },
        configured: if mt { speed(body, 0x20, 0x58) } else { None },
        ranks: body.get(0x1b).map(|&n| n & 15).filter(|&n| n > 0),
    })
}

pub(super) fn parse(data: &[u8]) -> Option<FirmwareInventory> {
    let expected = usize::try_from(number32(data, 4)?).ok()?;
    let mut table = data.get(8..8usize.checked_add(expected)?)?;
    let version = (*data.get(1)?, *data.get(2)?);
    let mut result = FirmwareInventory {
        version,
        ..Default::default()
    };
    let mut memory_arrays = Vec::new();
    let mut end = false;
    for _ in 0..4096 {
        let Some(header) = table.get(..4) else {
            break;
        };
        let len = usize::from(header[1]);
        if len < 4 {
            break;
        }
        let Some(body) = table.get(..len) else {
            break;
        };
        let Some(tail) = table.get(len..) else {
            break;
        };
        let Some(terminator) = tail.windows(2).position(|x| x == [0, 0]) else {
            break;
        };
        let strings = &tail[..terminator];
        match header[0] {
            0 => {
                result.bios = Bios {
                    vendor: text(body, 4, strings),
                    version: text(body, 5, strings),
                    date: text(body, 8, strings),
                }
            }
            2 => {
                let candidate = Board {
                    manufacturer: text(body, 4, strings),
                    model: text(body, 5, strings),
                    revision: text(body, 6, strings),
                };
                // Board Type 10 identifies the motherboard, when firmware supplies this field.
                if candidate.model.is_some()
                    && (result.board.model.is_none() || body.get(13) == Some(&10))
                {
                    result.board = candidate;
                }
            }
            16 if body.get(5) == Some(&3) => {
                if let Some(handle) = number16(body, 2) {
                    memory_arrays.push(handle);
                    if let Some(&correction) = body.get(6) {
                        result.correction.push(correction);
                    }
                    if let Some(n) = number16(body, 0x0d).filter(|&n| n > 0) {
                        result.slots = Some(result.slots.unwrap_or(0) + u32::from(n));
                    }
                }
            }
            17 if result.ram.len() < 128 => {
                if let Some(module) = memory(body, strings, version) {
                    result.ram.push(module);
                }
            }
            127 => {
                end = true;
                break;
            }
            _ => {}
        }
        table = &tail[terminator + 2..];
    }
    if !memory_arrays.is_empty() {
        result
            .ram
            .retain(|module| memory_arrays.contains(&module.array));
    }
    result.partial = !end;
    Some(result)
}

#[cfg(windows)]
pub(super) fn read() -> Option<FirmwareInventory> {
    use windows::Win32::System::SystemInformation::{
        FIRMWARE_TABLE_PROVIDER, GetSystemFirmwareTable,
    };
    let provider = FIRMWARE_TABLE_PROVIDER(u32::from_be_bytes(*b"RSMB"));
    let len = unsafe { GetSystemFirmwareTable(provider, 0, None) } as usize;
    if !(8..=1024 * 1024).contains(&len) {
        return None;
    }
    let mut bytes = vec![0; len];
    let actual = unsafe { GetSystemFirmwareTable(provider, 0, Some(&mut bytes)) } as usize;
    (actual == len).then(|| parse(&bytes)).flatten()
}

#[cfg(not(windows))]
pub(super) fn read() -> Option<FirmwareInventory> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn physical_memory_uses_smbios_transfers_and_never_reads_serial() {
        let mut device = [0_u8; 0x5c];
        device[0] = 17;
        device[1] = 0x5c;
        device[0x0c..0x0e].copy_from_slice(&16384_u16.to_le_bytes());
        device[0x12] = 0x22;
        device[0x15..0x17].copy_from_slice(&6000_u16.to_le_bytes());
        device[0x18] = 1;
        device[0x1a] = 2;
        device[0x20..0x22].copy_from_slice(&5600_u16.to_le_bytes());
        let mut raw = vec![0, 3, 6, 0, 0, 0, 0, 0];
        raw.extend_from_slice(&device);
        raw.extend_from_slice(b"FAKE-SERIAL\0PART-77\0\0");
        raw.extend_from_slice(&[127, 4, 0, 0, 0, 0]);
        let size = (raw.len() - 8) as u32;
        raw[4..8].copy_from_slice(&size.to_le_bytes());
        let info = parse(&raw).unwrap();
        assert_eq!(info.ram[0].bytes, Some(16 << 30));
        assert_eq!(info.ram[0].part.as_deref(), Some("PART-77"));
        assert_eq!(info.ram[0].configured, Some(5600));
        assert!(!format!("{info:?}").contains("FAKE-SERIAL"));
        raw[2] = 0;
        assert_eq!(parse(&raw).unwrap().ram[0].configured, None);
        assert!(parse(&raw[..20]).is_none());
    }
}
