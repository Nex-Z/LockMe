use windows_sys::Win32::{
    Foundation::{FILETIME, SYSTEMTIME},
    System::Time::SystemTimeToFileTime,
};

/// Both services serialize Snapshot.Utc with an explicit +00:00 offset.
/// System.Text.Json omits trailing fractional zeros, Rust writes milliseconds.
pub(crate) fn utc_ms(value: &str) -> Option<u64> {
    const STAMP: &[u8] = b"0000-00-00T00:00:00";
    if !(25..=33).contains(&value.len()) {
        return None;
    }
    let value = value.strip_suffix("+00:00")?;
    let (stamp, millis) = match value.split_once('.') {
        None => (value, 0),
        Some((stamp, digits)) => {
            if !(1..=7).contains(&digits.len()) || !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            // Truncate 100 ns precision like UnixTimeMilliseconds, never round up.
            let mut ms = 0;
            for (digit, scale) in digits.bytes().zip([100, 10, 1]) {
                ms += u16::from(digit - b'0') * scale;
            }
            (stamp, ms)
        }
    };
    if stamp.len() != STAMP.len()
        || !stamp.bytes().zip(STAMP).all(|(byte, &expected)| {
            if expected == b'0' {
                byte.is_ascii_digit()
            } else {
                byte == expected
            }
        })
    {
        return None;
    }
    let utc = SYSTEMTIME {
        wYear: stamp[..4].parse().ok()?,
        wMonth: stamp[5..7].parse().ok()?,
        wDay: stamp[8..10].parse().ok()?,
        wHour: stamp[11..13].parse().ok()?,
        wMinute: stamp[14..16].parse().ok()?,
        wSecond: stamp[17..19].parse().ok()?,
        wMilliseconds: millis,
        wDayOfWeek: 0,
    };
    if utc.wYear < 1970 || utc.wHour > 23 || utc.wMinute > 59 || utc.wSecond > 59 {
        return None;
    }
    let mut file = FILETIME::default();
    // SAFETY: both pointers refer to initialized local structures. Windows
    // validates calendar dates, including month lengths and leap years.
    if unsafe { SystemTimeToFileTime(&utc, &mut file) } == 0 {
        return None;
    }
    let ticks = (u64::from(file.dwHighDateTime) << 32) | u64::from(file.dwLowDateTime);
    (ticks / 10_000).checked_sub(11_644_473_600_000)
}

#[cfg(test)]
mod tests {
    use super::utc_ms;

    #[test]
    fn accepts_both_services_and_truncates_submillisecond_digits() {
        assert_eq!(utc_ms("1970-01-01T00:00:00+00:00"), Some(0));
        assert_eq!(
            utc_ms("2000-02-29T00:00:00.000+00:00"),
            Some(951_782_400_000)
        );
        for (fraction, ms) in [
            ("1", 100),
            ("04", 40),
            ("321", 321),
            ("9999999", 999),
            ("0000001", 0),
        ] {
            assert_eq!(
                utc_ms(&format!("1970-01-01T01:02:03.{fraction}+00:00")),
                Some(3_723_000 + ms)
            );
        }
    }

    #[test]
    fn rejects_invalid_dates_and_non_snapshot_formats() {
        for bad in [
            "1969-12-31T23:59:59.999+00:00",
            "2100-02-29T00:00:00+00:00",
            "2024-04-31T00:00:00+00:00",
            "2024-00-01T00:00:00+00:00",
            "2024-01-01T24:00:00+00:00",
            "2024-01-01T00:60:00+00:00",
            "2024-01-01T00:00:60+00:00",
            "2024-01-01T00:00:00.+00:00",
            "2024-01-01T00:00:00.00000001+00:00",
            "2024-01-01T00:00:00.123x+00:00",
            "2024-01-01T00:00:00.123+08:00",
            "2024-01-01T00:00:00.123-00:00",
            "2024-01-01T00:00:00.1234567Z",
            "2024-01-01 00:00:00+00:00",
            "2024-01-01T00:00:00+00:00 ",
            "2024-01-01T00:00:秒+00:00",
        ] {
            assert_eq!(utc_ms(bad), None, "{bad}");
        }
    }
}
