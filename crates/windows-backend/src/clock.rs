use std::sync::OnceLock;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use audiolock_engine::Now;
use windows::Win32::System::Time::{GetTimeZoneInformation, TIME_ZONE_INFORMATION};

const DAYLIGHT: u32 = 2;

/// The engine's clock. On Windows `Instant` keeps counting during sleep, so a
/// one-hour pause ends on time.
pub fn now() -> Now {
    static START: OnceLock<Instant> = OnceLock::new();
    let mono = START.get_or_init(Instant::now).elapsed().as_millis() as u64;
    let since_1970 = SystemTime::now().duration_since(UNIX_EPOCH);
    Now {
        mono,
        wall: since_1970.map_or(0, |d| d.as_millis() as i64),
        local_offset: local_offset(),
    }
}

fn local_offset() -> i64 {
    let mut zone = TIME_ZONE_INFORMATION::default();
    // SAFETY: fills in the struct we pass.
    let kind = unsafe { GetTimeZoneInformation(&mut zone) };
    let season = if kind == DAYLIGHT {
        zone.DaylightBias
    } else {
        zone.StandardBias
    };
    // Windows counts minutes from local time to UTC; we want the opposite.
    -i64::from(zone.Bias + season) * 60_000
}
