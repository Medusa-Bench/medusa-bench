// SPDX-License-Identifier: GPL-3.0-or-later
//! A minimal ZIP writer: stored (no compression), UTF-8 names, no ZIP64, fixed
//! 1980-01-01 timestamps (so the bytes depend on the content only). Plus a
//! reader for the central directory, used to verify what was written.

fn crc_table() -> &'static [u32; 256] {
    static T: std::sync::OnceLock<[u32; 256]> = std::sync::OnceLock::new();
    T.get_or_init(|| {
        let mut t = [0u32; 256];
        for (i, e) in t.iter_mut().enumerate() {
            let mut c = i as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { 0xEDB8_8320 ^ (c >> 1) } else { c >> 1 };
            }
            *e = c;
        }
        t
    })
}

pub fn crc32(b: &[u8]) -> u32 {
    let t = crc_table();
    !b.iter().fold(!0u32, |c, &x| t[((c ^ u32::from(x)) & 0xff) as usize] ^ (c >> 8))
}

/// Size in bytes of the archive [`write`] would produce.
pub fn size_of(files: &[(String, Vec<u8>)]) -> u64 {
    22 + files.iter().map(|(n, b)| 30 + 46 + 2 * n.len() as u64 + b.len() as u64).sum::<u64>()
}

/// Build the archive. Names must be 1..=255 bytes with no `\`, drive or `..`.
pub fn write(files: &[(String, Vec<u8>)]) -> Result<Vec<u8>, &'static str> {
    if files.len() > 65_000 {
        return Err("too many entries");
    }
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for (name, data) in files {
        if name.is_empty() || name.len() > 255 || name.contains(['\\', ':']) || name.starts_with('/') || name.split('/').any(|c| c == ".." || c.is_empty()) {
            return Err("bad entry name");
        }
        if data.len() as u64 > u64::from(u32::MAX) / 2 {
            return Err("entry too large");
        }
        let (crc, len, off) = (crc32(data), data.len() as u32, out.len() as u32);
        // local header
        out.extend_from_slice(&0x0403_4b50u32.to_le_bytes());
        out.extend_from_slice(&[20, 0, 0, 8, 0, 0, 0, 0, 0x21, 0]); // version, flags (UTF-8), stored, time 0, date 1980-01-01
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(data);
        // central entry
        central.extend_from_slice(&0x0201_4b50u32.to_le_bytes());
        central.extend_from_slice(&[20, 0, 20, 0, 0, 8, 0, 0, 0, 0, 0x21, 0]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&len.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0u8; 8]); // extra, comment, disk, internal attrs
        central.extend_from_slice(&0u32.to_le_bytes()); // external attrs
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_off = out.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(&0x0605_4b50u32.to_le_bytes());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(files.len() as u16).to_le_bytes());
    out.extend_from_slice(&(central.len() as u32).to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    Ok(out)
}

fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}

fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}

/// Read a stored archive back: every entry's name and bytes, CRC checked.
pub fn read(b: &[u8]) -> Option<Vec<(String, Vec<u8>)>> {
    let eocd = b.len().checked_sub(22)?;
    if u32_at(b, eocd)? != 0x0605_4b50 {
        return None;
    }
    let n = u16_at(b, eocd + 10)? as usize;
    let mut p = u32_at(b, eocd + 16)? as usize;
    let mut v = Vec::new();
    for _ in 0..n {
        if u32_at(b, p)? != 0x0201_4b50 || u16_at(b, p + 10)? != 0 {
            return None;
        }
        let (crc, len, nl, off) = (u32_at(b, p + 16)?, u32_at(b, p + 24)? as usize, u16_at(b, p + 28)? as usize, u32_at(b, p + 42)? as usize);
        let name = String::from_utf8(b.get(p + 46..p + 46 + nl)?.to_vec()).ok()?;
        if u32_at(b, off)? != 0x0403_4b50 {
            return None;
        }
        let start = off + 30 + u16_at(b, off + 26)? as usize + u16_at(b, off + 28)? as usize;
        let data = b.get(start..start + len)?.to_vec();
        if crc32(&data) != crc {
            return None;
        }
        v.push((name, data));
        p += 46 + nl + u16_at(b, p + 30)? as usize + u16_at(b, p + 32)? as usize;
    }
    Some(v)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crc_known_value() {
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(crc32(b""), 0);
    }

    #[test]
    fn round_trip_and_size() {
        let f = vec![("a.txt".to_string(), b"hello".to_vec()), ("d/b.json".to_string(), vec![0u8; 1000]), ("empty".to_string(), Vec::new())];
        let z = write(&f).unwrap();
        assert_eq!(z.len() as u64, size_of(&f));
        assert_eq!(read(&z).unwrap(), f);
        let mut bad = z.clone();
        bad[40] ^= 1;
        assert!(read(&bad).is_none() || read(&bad).unwrap() != f);
    }

    #[test]
    fn bad_names_refused() {
        for n in ["", "../x", "a\\b", "C:x", "/abs", "a//b"] {
            assert!(write(&[(n.to_string(), vec![])]).is_err(), "{n}");
        }
    }

    /// Deterministic: same input, same bytes.
    #[test]
    fn deterministic() {
        let f = vec![("x".to_string(), b"1".to_vec())];
        assert_eq!(write(&f).unwrap(), write(&f).unwrap());
    }
}
