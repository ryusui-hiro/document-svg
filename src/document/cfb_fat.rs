//! Repairs one kind of damage in Compound File Binary (CFB) headers that
//! Word, PowerPoint and LibreOffice tolerate but the `cfb` crate rejects.

const END_OF_CHAIN: u32 = 0xFFFF_FFFE;
const FREE_SECTOR: u32 = 0xFFFF_FFFF;
const HEADER_DIFAT_OFFSET: usize = 0x4C;
const HEADER_DIFAT_ENTRIES: usize = 109;

/// Some writers end the last FAT sector with end-of-chain markers instead of
/// free-sector markers for sectors past the end of the file. No chain can
/// reach those sectors, but `cfb` only strips free (and a few other) entries
/// past the end and then fails with "FAT has 128 entries, but file has only
/// N sectors", so the whole document is refused.
///
/// Returns a copy with those entries marked free, or `None` when nothing
/// needs changing. Only FAT sectors listed in the header are examined, which
/// covers files up to about 7 MiB with 512-byte sectors.
pub(crate) fn free_end_of_chain_entries_past_end(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.len() < 512 {
        return None;
    }
    let sector_shift = u16::from_le_bytes([bytes[0x1E], bytes[0x1F]]);
    if !matches!(sector_shift, 9 | 12) {
        return None;
    }
    let sector_len = 1usize << sector_shift;
    let num_sectors = bytes.len().saturating_sub(sector_len).div_ceil(sector_len);
    let fat_sectors = u32::from_le_bytes(bytes[0x2C..0x30].try_into().ok()?) as usize;
    let entries_per_sector = sector_len / 4;
    let mut repaired: Option<Vec<u8>> = None;
    for position in 0..fat_sectors.min(HEADER_DIFAT_ENTRIES) {
        let offset = HEADER_DIFAT_OFFSET + position * 4;
        let sector = u32::from_le_bytes(bytes[offset..offset + 4].try_into().ok()?);
        if sector as usize >= num_sectors {
            continue;
        }
        let start = (sector as usize + 1) * sector_len;
        for entry in 0..entries_per_sector {
            let index = position * entries_per_sector + entry;
            if index < num_sectors {
                continue;
            }
            let at = start + entry * 4;
            let Some(raw) = bytes.get(at..at + 4) else {
                break;
            };
            if u32::from_le_bytes(raw.try_into().ok()?) == END_OF_CHAIN {
                repaired.get_or_insert_with(|| bytes.to_vec())[at..at + 4]
                    .copy_from_slice(&FREE_SECTOR.to_le_bytes());
            }
        }
    }
    repaired
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A one-sector file whose FAT sector marks every missing sector as the
    /// end of a chain.
    fn file_with_end_of_chain_padding() -> Vec<u8> {
        let mut bytes = vec![0u8; 1024];
        bytes[..8].copy_from_slice(&[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1]);
        bytes[0x1E..0x20].copy_from_slice(&9u16.to_le_bytes());
        bytes[0x2C..0x30].copy_from_slice(&1u32.to_le_bytes());
        bytes[HEADER_DIFAT_OFFSET..HEADER_DIFAT_OFFSET + 4].copy_from_slice(&0u32.to_le_bytes());
        for entry in 0..128 {
            let value = if entry == 0 {
                0xFFFF_FFFD
            } else {
                END_OF_CHAIN
            };
            bytes[512 + entry * 4..516 + entry * 4].copy_from_slice(&value.to_le_bytes());
        }
        bytes
    }

    #[test]
    fn frees_end_of_chain_entries_past_the_last_sector() {
        let bytes = file_with_end_of_chain_padding();
        let repaired = free_end_of_chain_entries_past_end(&bytes).unwrap();
        assert_eq!(&repaired[512..516], &0xFFFF_FFFDu32.to_le_bytes());
        assert!(
            repaired[516..1024]
                .chunks(4)
                .all(|entry| entry == FREE_SECTOR.to_le_bytes())
        );
        assert!(free_end_of_chain_entries_past_end(&repaired).is_none());
    }
}
