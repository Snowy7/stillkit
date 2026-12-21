//! All ordinals are Gregorian days since 1970. Apply the sighting correction only
//! at the conversion boundary so paging and event keys always use the actual day.
use super::Date;

// Generate in Windows PowerShell. Each low bit marks a 30-day month, Muharram first.
// $c = [Globalization.UmAlQuraCalendar]::new()
// 1318..1500 | % { $y=$_; $bits=0; 1..12 | % { $bits += ($c.GetDaysInMonth($y,$_)-29) -shl ($_-1) }; $bits }
const MONTHS: [u16; 183] = include!("umm_al_qura.in");
const STARTS: [i64; 184] = {
    let mut days = [0; 184];
    days[0] = -25448; // 30 April 1900
    let mut i = 0;
    while i < MONTHS.len() {
        days[i + 1] = days[i] + 348 + MONTHS[i].count_ones() as i64;
        i += 1;
    }
    days
};

/// Source of the month boundaries.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Method {
    /// Official AH 1318–1500, civil elsewhere.
    UmmAlQura,
    /// Tabular Islamic calendar, Friday epoch.
    Civil,
}

/// Year, one-based month and day in the Islamic calendar.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HijriDate {
    /// Year AH.
    pub year: i32,
    /// Muharram is 1.
    pub month: u32,
    /// First day is 1.
    pub day: u32,
}

const EPOCH: i64 = -492148; // 19 July 622 Gregorian

impl Method {
    fn start(self, year: i32, month: u32) -> i64 {
        let m = month - 1;
        if self == Self::UmmAlQura && (1318..=1500).contains(&year) {
            let i = (year - 1318) as usize;
            let extra = (MONTHS[i] & ((1 << m) - 1)).count_ones();
            return STARTS[i] + i64::from(m * 29 + extra);
        }
        let y = i64::from(year);
        EPOCH + (y - 1) * 354 + (3 + 11 * y).div_euclid(30) + i64::from((59 * m).div_ceil(2))
    }

    /// Convert a local Gregorian date, adding the user's sighting offset.
    pub fn from_date(self, date: Date, offset: i8) -> HijriDate {
        let day = date.ordinal() + i64::from(offset);
        let year = if self == Self::UmmAlQura && (STARTS[0]..STARTS[183]).contains(&day) {
            1317 + STARTS.partition_point(|&start| start <= day) as i32
        } else {
            (30 * (day - EPOCH) + 10646).div_euclid(10631) as i32
        };
        let month = (1..=12)
            .rev()
            .find(|&m| self.start(year, m) <= day)
            .unwrap_or(1);
        HijriDate {
            year,
            month,
            day: (day - self.start(year, month) + 1) as u32,
        }
    }

    /// Gregorian month anchor for paging relative to the month containing this date.
    pub fn shift_month(self, date: Date, offset: i8, delta: i32) -> Date {
        let h = self.from_date(date, offset);
        let m = h.month as i32 - 1 + delta;
        Date::from_ordinal(
            self.start(h.year + m.div_euclid(12), m.rem_euclid(12) as u32 + 1) - i64::from(offset),
        )
    }

    /// Reject non-existent days, including the overlap at the first official month.
    pub fn to_date(self, h: HijriDate, offset: i8) -> Option<Date> {
        if !(1..=12).contains(&h.month) || !(1..=30).contains(&h.day) {
            return None;
        }
        let date = Date::from_ordinal(
            self.start(h.year, h.month) + i64::from(h.day - 1) - i64::from(offset),
        );
        (self.from_date(date, offset) == h).then_some(date)
    }
}

impl HijriDate {
    /// Full Arabic or English name for the month.
    pub fn month_name(self, arabic: bool) -> &'static str {
        let names = if arabic {
            [
                "محرم",
                "صفر",
                "ربيع الأول",
                "ربيع الآخر",
                "جمادى الأولى",
                "جمادى الآخرة",
                "رجب",
                "شعبان",
                "رمضان",
                "شوال",
                "ذو القعدة",
                "ذو الحجة",
            ]
        } else {
            [
                "Muharram",
                "Safar",
                "Rabi al-Awwal",
                "Rabi al-Thani",
                "Jumada al-Ula",
                "Jumada al-Thani",
                "Rajab",
                "Sha'ban",
                "Ramadan",
                "Shawwal",
                "Dhu al-Qi'dah",
                "Dhu al-Hijjah",
            ]
        };
        names
            .get(self.month.wrapping_sub(1) as usize)
            .copied()
            .unwrap_or("")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn official_dates_and_sighting_offsets() {
        let method = Method::UmmAlQura;
        for (date, year, month) in [("2026-02-18", 1447, 9), ("2026-06-16", 1448, 1)] {
            let d = Date::parse(date).unwrap();
            let h = HijriDate {
                year,
                month,
                day: 1,
            };
            for offset in -2..=2 {
                let local = d.add_days(-i64::from(offset));
                assert_eq!(method.from_date(local, offset), h);
                assert_eq!(method.to_date(h, offset), Some(local));
            }
        }
        assert_eq!(
            Method::Civil
                .from_date(Date::parse("2026-06-17").unwrap(), 0)
                .day,
            1
        );
        for method in [Method::Civil, Method::UmmAlQura] {
            for n in -40000..50000 {
                let d = Date::from_ordinal(n);
                assert_eq!(method.to_date(method.from_date(d, 1), 1), Some(d));
            }
        }
    }

    #[cfg(windows)]
    #[test]
    fn every_month_matches_windows() {
        let result = std::process::Command::new("powershell.exe")
            .args(["-NoProfile", "-NonInteractive", "-Command",
                "$c=[Globalization.UmAlQuraCalendar]::new(); 1318..1500 | % { $y=$_; 1..12 | % { $c.ToDateTime($y,$_,1,0,0,0,0).ToString('yyyy-MM-dd',[cultureinfo]::InvariantCulture) } }"])
            .output().unwrap();
        assert!(result.status.success());
        let lines = String::from_utf8(result.stdout).unwrap();
        assert_eq!(lines.lines().count(), 183 * 12);
        for (i, first) in lines.lines().enumerate() {
            let h = HijriDate {
                year: 1318 + (i / 12) as i32,
                month: (i % 12 + 1) as u32,
                day: 1,
            };
            assert_eq!(Method::UmmAlQura.to_date(h, 0), Date::parse(first));
        }
    }
}
