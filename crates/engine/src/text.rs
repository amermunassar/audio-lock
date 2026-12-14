//! User-facing English text.

use crate::types::Now;

pub fn join_names(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [rest @ .., last] => format!("{} and {last}", rest.join(", ")),
    }
}

/// `10:47 pm`, in local time.
pub fn clock_time(wall: i64, now: &Now) -> String {
    let minutes = (wall + now.local_offset)
        .div_euclid(60_000)
        .rem_euclid(24 * 60);
    let (hour, minute) = (minutes / 60, minutes % 60);
    let half = if hour < 12 { "am" } else { "pm" };
    let hour = match hour % 12 {
        0 => 12,
        h => h,
    };
    format!("{hour}:{minute:02} {half}")
}

pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn formats_names_and_times() {
        let names = |n: &[&str]| n.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(join_names(&names(&["Zoom"])), "Zoom");
        assert_eq!(join_names(&names(&["A", "B", "C"])), "A, B and C");
        let now = Now {
            local_offset: -5 * 3_600_000,
            ..Default::default()
        };
        let at = |h: i64, m: i64| clock_time((h * 60 + m) * 60_000, &now);
        assert_eq!(at(27, 47), "10:47 pm");
        assert_eq!(at(5, 0), "12:00 am");
        assert_eq!(at(17, 5), "12:05 pm");
    }
}
