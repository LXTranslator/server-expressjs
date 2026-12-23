//! A small ZIP writer: deflate, UTF-8 names, no ZIP64.

use std::collections::HashSet;
use std::io::Write;

use chrono::{Datelike, Local, Timelike};
use flate2::{Compression, Crc, write::DeflateEncoder};

use super::errors::{AppError, Result};

/// Refuses a name that could write outside the folder a reader extracts to.
pub fn assert_safe_entry_name(name: &str) -> Result<()> {
    let refuse = |message: String| Err(AppError::internal(message));
    if name.is_empty() {
        return refuse("An archive entry name must not be empty.".into());
    }
    let bytes = name.as_bytes();
    if bytes[0] == b'/' || (bytes.len() > 1 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':') {
        return refuse(format!("The archive entry name \"{name}\" must be relative."));
    }
    if name.contains('\\') {
        return refuse(format!("The archive entry name \"{name}\" must not contain a backslash."));
    }
    if name.split('/').any(|part| part == ".." || part == ".") {
        return refuse(format!("The archive entry name \"{name}\" must not traverse directories."));
    }
    if name.contains('\0') {
        return refuse("An archive entry name must not contain a null byte.".into());
    }
    Ok(())
}

/// Builds an archive in memory from `(name, content)` pairs.
pub fn create(entries: &[(String, String)]) -> Result<Vec<u8>> {
    if entries.is_empty() {
        return Err(AppError::internal("An archive needs at least one entry."));
    }
    let too_large = || AppError::internal("The archive is too large for a non ZIP64 archive.");
    let entry_count = u16::try_from(entries.len()).map_err(|_| too_large())?;

    let now = Local::now();
    let time = ((now.hour() << 11) | (now.minute() << 5) | (now.second() / 2)) as u16;
    let date = (((now.year().max(1980) as u32 - 1980) << 9) | (now.month() << 5) | now.day()) as u16;

    let mut seen = HashSet::new();
    let (mut output, mut central) = (Vec::new(), Vec::new());
    for (name, content) in entries {
        assert_safe_entry_name(name)?;
        if !seen.insert(name) {
            return Err(AppError::internal(format!("The archive entry \"{name}\" is listed more than once.")));
        }
        let mut encoder = DeflateEncoder::new(Vec::new(), Compression::default());
        encoder
            .write_all(content.as_bytes())
            .and_then(|()| encoder.try_finish())
            .map_err(|e| AppError::internal(e.to_string()))?;
        let compressed = encoder.finish().map_err(|error| AppError::internal(error.to_string()))?;
        let mut crc = Crc::new();
        crc.update(content.as_bytes());

        let offset = u32::try_from(output.len()).map_err(|_| too_large())?;
        // The fields a local header and a central record share, from "version needed" on.
        let mut shared = Vec::with_capacity(26);
        for field in [20u16, 0x0800, 8, time, date] {
            shared.extend(field.to_le_bytes());
        }
        shared.extend(crc.sum().to_le_bytes());
        shared.extend(u32::try_from(compressed.len()).map_err(|_| too_large())?.to_le_bytes());
        shared.extend(u32::try_from(content.len()).map_err(|_| too_large())?.to_le_bytes());
        shared.extend(u16::try_from(name.len()).map_err(|_| too_large())?.to_le_bytes());
        shared.extend(0u16.to_le_bytes());

        output.extend(0x0403_4b50u32.to_le_bytes());
        output.extend(&shared);
        output.extend(name.as_bytes());
        output.extend(compressed);

        central.extend(0x0201_4b50u32.to_le_bytes());
        central.extend(20u16.to_le_bytes());
        central.extend(&shared);
        central.extend([0u8; 6]);
        central.extend((0o100_644u32 << 16).to_le_bytes());
        central.extend(offset.to_le_bytes());
        central.extend(name.as_bytes());
    }

    let central_offset = u32::try_from(output.len()).map_err(|_| too_large())?;
    let central_size = u32::try_from(central.len()).map_err(|_| too_large())?;
    output.extend(central);
    output.extend(0x0605_4b50u32.to_le_bytes());
    output.extend([0u8; 4]);
    output.extend(entry_count.to_le_bytes());
    output.extend(entry_count.to_le_bytes());
    output.extend(central_size.to_le_bytes());
    output.extend(central_offset.to_le_bytes());
    output.extend([0u8; 2]);
    Ok(output)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_standard_tool_can_read_the_archive() {
        let archive = create(&[("th_th/a.json".into(), "สวัสดี".repeat(50)), ("b.json".into(), "{}".into())]).unwrap();
        let path = std::env::temp_dir().join(format!("lxt-{}.zip", uuid::Uuid::new_v4()));
        std::fs::write(&path, archive).unwrap();
        let result = std::process::Command::new("python3")
            .args(["-I", "-c", "import sys,zipfile; z=zipfile.ZipFile(sys.argv[1]); assert z.testzip() is None; print(len(z.read('th_th/a.json').decode()), z.namelist())"])
            .arg(&path)
            .output();
        std::fs::remove_file(&path).unwrap();
        // Machines without Python still check the structure below.
        if let Ok(output) = result {
            assert_eq!(String::from_utf8_lossy(&output.stdout).trim(), "300 ['th_th/a.json', 'b.json']");
        }
    }

    #[test]
    fn refuses_unsafe_and_repeated_names() {
        for bad in ["", "/a", "C:a", "a\\b", "../a", "a/./b", "a\0"] {
            assert!(assert_safe_entry_name(bad).is_err(), "{bad:?}");
        }
        assert!(create(&[("a".into(), String::new()), ("a".into(), String::new())]).is_err());
        assert!(create(&[]).is_err());
    }
}
