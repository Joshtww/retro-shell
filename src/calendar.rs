//! Date math for the clock's calendar flyout.

pub fn leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

pub fn days_in_month(y: i32, m: u32) -> u32 {
    match m {
        1 | 3 | 5 | 7 | 8 | 10 | 12 => 31,
        4 | 6 | 9 | 11 => 30,
        _ if leap(y) => 29,
        _ => 28,
    }
}

/// Day of the week, 0 = Sunday (Sakamoto's method).
pub fn weekday(y: i32, m: u32, d: u32) -> u32 {
    const T: [i32; 12] = [0, 3, 2, 5, 0, 3, 5, 1, 4, 6, 2, 4];
    let y = if m < 3 { y - 1 } else { y };
    ((y + y / 4 - y / 100 + y / 400 + T[(m - 1) as usize] + d as i32).rem_euclid(7)) as u32
}

/// Move `delta` months from (y, m).
pub fn add_months(y: i32, m: u32, delta: i32) -> (i32, u32) {
    let i = y * 12 + (m as i32 - 1) + delta;
    (i.div_euclid(12), (i.rem_euclid(12) + 1) as u32)
}

/// The user's first day of the week (Windows region setting), 0 = Sunday.
pub fn first_day_of_week() -> u32 {
    use windows::core::w;
    use windows::Win32::System::Registry::{RegGetValueW, HKEY_CURRENT_USER, RRF_RT_REG_SZ};
    let mut buf = [0u16; 8];
    let mut len = (buf.len() * 2) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Control Panel\\International"),
            w!("iFirstDayOfWeek"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr() as *mut _),
            Some(&mut len),
        )
        .is_ok()
    };
    // Windows stores 0 = Monday … 6 = Sunday
    match (ok, buf[0]) {
        (true, c @ 0x30..=0x36) => (c as u32 - 0x30 + 1) % 7,
        _ => 0,
    }
}

/// The 6×7 grid for a month: (year, month, day) of each cell, starting on `first` (0 = Sunday).
pub fn grid(y: i32, m: u32, first: u32) -> [(i32, u32, u32); 42] {
    let lead = (weekday(y, m, 1) + 7 - first) % 7;
    let (py, pm) = add_months(y, m, -1);
    let (ny, nm) = add_months(y, m, 1);
    let pdays = days_in_month(py, pm);
    let days = days_in_month(y, m);
    let mut out = [(0, 0, 0); 42];
    for (i, cell) in out.iter_mut().enumerate() {
        let i = i as u32;
        *cell = if i < lead {
            (py, pm, pdays - lead + i + 1)
        } else if i - lead < days {
            (y, m, i - lead + 1)
        } else {
            (ny, nm, i - lead - days + 1)
        };
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn dates() {
        assert_eq!(weekday(2026, 12, 18), 5); // Friday
        assert_eq!(weekday(2000, 1, 1), 6); // Saturday
        assert_eq!(weekday(2024, 2, 29), 4); // Thursday
        assert_eq!(days_in_month(2024, 2), 29);
        assert_eq!(days_in_month(2100, 2), 28);
        assert_eq!(add_months(2026, 12, 1), (2027, 1));
        assert_eq!(add_months(2026, 1, -1), (2025, 12));
        assert_eq!(add_months(2026, 5, -17), (2024, 12));
    }
    #[test]
    fn grids() {
        // December 2026 starts on a Tuesday
        let g = grid(2026, 12, 0); // Sunday first
        assert_eq!(g[0], (2026, 11, 29));
        assert_eq!(g[2], (2026, 12, 1));
        assert_eq!(g[32], (2026, 12, 31));
        assert_eq!(g[33], (2027, 1, 1));
        let g = grid(2026, 12, 1); // Monday first
        assert_eq!(g[1], (2026, 12, 1));
        let g = grid(2026, 12, 6); // Saturday first
        assert_eq!(g[3], (2026, 12, 1));
        let g = grid(2026, 2, 0); // Feb 2026 starts on Sunday: no leading days
        assert_eq!(g[0], (2026, 2, 1));
    }
}
