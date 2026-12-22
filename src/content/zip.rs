//! A ZIP writer for the one thing this program archives: the files a
//! message carries, handed to the reader as a single download. Entries are
//! stored uncompressed — mail attachments arrive as already-compressed
//! images, PDFs and office documents, so a deflate pass would spend the
//! whole archive's time to save nothing — which keeps the format down to
//! three fixed-layout records and no compressor.

use chrono::{Datelike, Timelike};

/// PKZip's own field order, little-endian throughout.
const LOCAL_HEADER: u32 = 0x0403_4b50;
const CENTRAL_HEADER: u32 = 0x0201_4b50;
const END_OF_DIRECTORY: u32 = 0x0605_4b50;
/// The version that introduced the features used here (2.0), and stored
/// entries need nothing newer.
const VERSION: u16 = 20;
/// Method 0: the bytes are the entry.
const STORED: u16 = 0;
/// Bit 11 says the file names are UTF-8, which is what mail gives us.
const UTF8_NAMES: u16 = 1 << 11;

/// Every entry archived under its own name, in the order given. A name
/// repeated is archived twice, as the caller wrote it — attachments named
/// alike are two files and the reader unpacks whichever they meant.
pub fn archive(entries: &[(&str, &[u8])], now: chrono::DateTime<chrono::Local>) -> Vec<u8> {
    let (time, date) = dos_stamp(now);
    let mut out = Vec::new();
    // Where each entry's local header started, for the directory that
    // points back at it.
    let mut offsets = Vec::with_capacity(entries.len());
    for (name, content) in entries {
        offsets.push(out.len() as u32);
        let crc = crc32(content);
        push_u32(&mut out, LOCAL_HEADER);
        push_u16(&mut out, VERSION);
        push_u16(&mut out, UTF8_NAMES);
        push_u16(&mut out, STORED);
        push_u16(&mut out, time);
        push_u16(&mut out, date);
        push_u32(&mut out, crc);
        push_u32(&mut out, content.len() as u32);
        push_u32(&mut out, content.len() as u32);
        push_u16(&mut out, name.len() as u16);
        push_u16(&mut out, 0);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(content);
    }

    let directory = out.len() as u32;
    for ((name, content), offset) in entries.iter().zip(&offsets) {
        push_u32(&mut out, CENTRAL_HEADER);
        push_u16(&mut out, VERSION);
        push_u16(&mut out, VERSION);
        push_u16(&mut out, UTF8_NAMES);
        push_u16(&mut out, STORED);
        push_u16(&mut out, time);
        push_u16(&mut out, date);
        push_u32(&mut out, crc32(content));
        push_u32(&mut out, content.len() as u32);
        push_u32(&mut out, content.len() as u32);
        push_u16(&mut out, name.len() as u16);
        // No extra field, no comment, disk zero, no attributes.
        for _ in 0..4 {
            push_u16(&mut out, 0);
        }
        push_u32(&mut out, 0);
        push_u32(&mut out, *offset);
        out.extend_from_slice(name.as_bytes());
    }
    let directory_size = out.len() as u32 - directory;

    push_u32(&mut out, END_OF_DIRECTORY);
    push_u16(&mut out, 0);
    push_u16(&mut out, 0);
    push_u16(&mut out, entries.len() as u16);
    push_u16(&mut out, entries.len() as u16);
    push_u32(&mut out, directory_size);
    push_u32(&mut out, directory);
    push_u16(&mut out, 0);
    out
}

fn push_u16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}

fn push_u32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// The MS-DOS time and date fields: seconds in units of two, and a year
/// counted from 1980. A moment before 1980 has no representation, so it
/// archives as the first one that has.
fn dos_stamp(now: chrono::DateTime<chrono::Local>) -> (u16, u16) {
    if now.year() < 1980 {
        return (0, (1 << 5) | 1);
    }
    let time = ((now.hour() as u16) << 11) | ((now.minute() as u16) << 5) | (now.second() as u16 / 2);
    let date = (((now.year() - 1980) as u16) << 9) | ((now.month() as u16) << 5) | now.day() as u16;
    (time, date)
}

/// CRC-32 as the format spells it: the reflected polynomial, table-driven
/// over one byte at a time.
fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= *byte as u32;
        for _ in 0..8 {
            let carry = crc & 1;
            crc >>= 1;
            if carry != 0 {
                crc ^= 0xEDB8_8320;
            }
        }
    }
    !crc
}

#[cfg(test)]
mod tests {
    use chrono::TimeZone;

    use super::*;

    /// The one CRC-32 value every implementation is checked against.
    #[test]
    fn the_checksum_matches_the_standard_check_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn a_moment_is_stamped_in_two_second_steps_from_1980() {
        let noon = chrono::Local.with_ymd_and_hms(2026, 9, 1, 12, 30, 45).unwrap();
        let (time, date) = dos_stamp(noon);
        assert_eq!((time >> 11, (time >> 5) & 0x3f, (time & 0x1f) * 2), (12, 30, 44));
        assert_eq!((1980 + (date >> 9), (date >> 5) & 0xf, date & 0x1f), (2026, 9, 1));
    }

    #[test]
    fn a_moment_before_the_format_existed_stamps_as_its_first_day() {
        let ancient = chrono::Local.with_ymd_and_hms(1970, 1, 1, 0, 0, 0).unwrap();
        let (time, date) = dos_stamp(ancient);
        assert_eq!(time, 0);
        assert_eq!((1980 + (date >> 9), (date >> 5) & 0xf, date & 0x1f), (1980, 1, 1));
    }
}
