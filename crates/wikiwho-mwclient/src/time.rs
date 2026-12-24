//! Timestamps as MediaWiki writes them, `2024-03-14T15:09:26Z`.

const DAY: i64 = 86_400;

/// Seconds since 1970.
pub fn parse(timestamp: &str) -> Option<i64> {
    let number = |range: std::ops::Range<usize>| -> Option<i64> {
        let digits = timestamp.get(range)?;
        digits.bytes().all(|b| b.is_ascii_digit()).then(|| digits.parse().ok())?
    };
    let shape = timestamp.bytes().map(|b| if b.is_ascii_digit() { b'0' } else { b });
    if !shape.eq(*b"0000-00-00T00:00:00Z") {
        return None;
    }
    let (year, month, day) = (number(0..4)?, number(5..7)?, number(8..10)?);
    // Days since 1970, with years that begin in March.
    let shifted = year - i64::from(month <= 2);
    let day_of_year = (153 * ((month + 9) % 12) + 2) / 5 + day - 1;
    let days = 365 * shifted + shifted / 4 - shifted / 100 + shifted / 400 + day_of_year - 719_468;
    Some(days * DAY + number(11..13)? * 3600 + number(14..16)? * 60 + number(17..19)?)
}

pub fn format(seconds: i64) -> String {
    let (days, time) = (seconds.div_euclid(DAY) + 719_468, seconds.rem_euclid(DAY));
    // 400 years always have the same number of days.
    let (era, day) = (days.div_euclid(146_097), days.rem_euclid(146_097));
    let year = (day - day / 1460 + day / 36_524 - day / 146_096) / 365;
    let day_of_year = day - (365 * year + year / 4 - year / 100);
    let month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * month + 2) / 5 + 1;
    let month = (month + 2) % 12 + 1;
    let year = year + era * 400 + i64::from(month <= 2);
    let (hour, minute, second) = (time / 3600, time / 60 % 60, time % 60);
    format!("{year:04}-{month:02}-{day:02}T{hour:02}:{minute:02}:{second:02}Z")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_dates() {
        assert_eq!(parse("1970-01-01T00:00:00Z"), Some(0));
        assert_eq!(parse("2001-09-09T01:46:40Z"), Some(1_000_000_000));
        assert_eq!(parse("2024-02-29T23:59:59Z"), Some(1_709_251_199));
        for bad in ["", "2024-02-29", "2024-02-29T23:59:59+0", "2024-02-29 23:59:59Z", "２024-02-29T23:59Z"]
        {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn round_trip() {
        // Every day from 1970 to 2100, at different times.
        for day in 0..47_500 {
            let seconds = day * DAY + day * 7919 % DAY;
            assert_eq!(parse(&format(seconds)), Some(seconds), "{}", format(seconds));
        }
    }
}
