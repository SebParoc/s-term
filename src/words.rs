//! How S-term writes a duration, a time to come and a part of a whole: one form each, everywhere in the window. A duration
//! has its unit ("22 min", never "22:54", which reads as a time of day) and changes once a minute after the first.

/// How long: "40 s", "22 min", "1 h 5 min", "3 d 11 h".
pub fn span(secs: i64) -> String {
    let s = secs.max(0);
    let two = |a: i64, unit: &str, b: i64, small: &str| if b == 0 { format!("{a} {unit}") } else { format!("{a} {unit} {b} {small}") };
    match s {
        0..=59 => format!("{s} s"),
        60..=3599 => format!("{} min", s / 60),
        3600..=86399 => two(s / 3600, "h", s % 3600 / 60, "min"),
        _ => two(s / 86400, "d", s % 86400 / 3600, "h"),
    }
}

/// The same in as little room as there is beside a name, by its largest unit: "40 s", "22 min", "3 h", "2 d". What goes on
/// says no seconds that tick ("< 1 min"): only what needs the user may move.
pub fn short(secs: i64) -> String {
    match secs.max(0) {
        0..=59 => "< 1 min".into(),
        s @ 60..=3599 => format!("{} min", s / 60),
        s @ 3600..=86399 => format!("{} h", s / 3600),
        s => format!("{} d", s / 86400),
    }
}

/// How long ago: "now", "22 min ago", "3 h ago".
pub fn ago(secs: i64) -> String {
    if secs < 60 { "now".into() } else { format!("{} ago", short(secs)) }
}

/// A part of a whole, given in hundredths: "71 %".
pub fn percent(pct: f32) -> String {
    format!("{} %", pct.round() as i64)
}

/// A time to come, by how far it is: "14:00", "tomorrow 09:00", "Tue 12:00" (unix seconds, in the local time).
pub fn when(t: i64, now: i64) -> String {
    let local = t + crate::usage::local_offset(t);
    let clock = format!("{:02}:{:02}", local.rem_euclid(86400) / 3600, local.rem_euclid(3600) / 60);
    let day = local.div_euclid(86400);
    match day - (now + crate::usage::local_offset(now)).div_euclid(86400) {
        0 => clock,
        1 => format!("tomorrow {clock}"),
        // (1970-01-01 was a Thursday.)
        _ => format!("{} {clock}", ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"][(day + 3).rem_euclid(7) as usize]),
    }
}

/// The same as the end of a sentence: "at 14:00", "tomorrow at 09:00", "Tue at 12:00".
pub fn at(t: i64, now: i64) -> String {
    let w = when(t, now);
    w.rsplit_once(' ').map_or(format!("at {w}"), |(day, clock)| format!("{day} at {clock}"))
}

/// "1 file", "5 files".
pub fn count(n: usize, what: &str) -> String {
    format!("{n} {what}{}", if n == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_duration_is_never_a_time_of_day() {
        assert_eq!([0, 40, 60, 22 * 60 + 54].map(span), ["0 s", "40 s", "1 min", "22 min"]);
        assert_eq!([3600, 3900, 86400, 86400 * 3 + 3600 * 11].map(span), ["1 h", "1 h 5 min", "1 d", "3 d 11 h"]);
        assert_eq!([5, 61, 7300, 200_000].map(short), ["< 1 min", "1 min", "2 h", "2 d"]);
        assert_eq!([5, 61, 7300].map(ago), ["now", "1 min ago", "2 h ago"]);
        for s in [0, 59, 60, 1374, 3599, 3600, 86_399, 86_400, 9_000_000] {
            assert!(!span(s).contains(':') && !short(s).contains(':'));
        }
    }

    #[test]
    fn a_time_to_come_says_its_day_when_it_isnt_today() {
        let now = 1_766_491_200 - crate::usage::local_offset(1_766_491_200); // a local noon
        assert_eq!(when(now + 3600, now), "13:00");
        assert_eq!(when(now + 86400 - 3 * 3600, now), "tomorrow 09:00");
        assert!(when(now + 3 * 86400, now).ends_with(" 12:00") && when(now + 3 * 86400, now).len() == 9);
        assert_eq!([3600, 86400 - 3 * 3600].map(|s| at(now + s, now)), ["at 13:00", "tomorrow at 09:00"]);
        assert!(at(now + 3 * 86400, now).ends_with(" at 12:00"));
        assert_eq!((percent(70.6), count(1, "file"), count(5, "file")), ("71 %".into(), "1 file".into(), "5 files".into()));
    }
}
