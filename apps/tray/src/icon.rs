//! Draws the padlock icon at any size, so every display scale is sharp and no
//! image files are needed.

use audiolock_engine::state::Status;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Look {
    pub status: Status,
    /// A change was put back in the last second.
    pub pulse: bool,
    /// The taskbar is light, so draw dark.
    pub light_taskbar: bool,
}

type Rgb = [u8; 3];
const WHITE: Rgb = [255, 255, 255];
const BLACK: Rgb = [28, 28, 28];
const GREEN: Rgb = [84, 200, 120];
const ORANGE: Rgb = [247, 150, 30];

/// Samples per pixel along each axis.
const SAMPLES: u32 = 4;

/// Straight-alpha BGRA rows, top to bottom.
pub fn draw(size: u32, look: Look) -> Vec<u8> {
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let mut sum = [0u32; 3];
            let mut hits = 0;
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let at = |p: u32, s: u32| {
                        (p as f32 + (s as f32 + 0.5) / SAMPLES as f32) / size as f32
                    };
                    if let Some(color) = sample(at(x, sx), at(y, sy), look) {
                        hits += 1;
                        for (total, part) in sum.iter_mut().zip(color) {
                            *total += u32::from(part);
                        }
                    }
                }
            }
            let part = |i: usize| sum[i].checked_div(hits).unwrap_or(0) as u8;
            let alpha = (hits * 255 / (SAMPLES * SAMPLES)) as u8;
            pixels.extend([part(2), part(1), part(0), alpha]);
        }
    }
    pixels
}

/// The color at a point of the unit square, or `None` where it is clear.
fn sample(x: f32, y: f32, look: Look) -> Option<Rgb> {
    let ink = if look.light_taskbar { BLACK } else { WHITE };
    let badge = match look.status {
        Status::Paused => Some(ink),
        Status::Attention | Status::NotResponding => Some(ORANGE),
        _ => None,
    };
    if let Some(color) = badge {
        let (cx, cy) = (0.75, 0.75);
        let from_center = (x - cx).hypot(y - cy);
        if from_center < 0.25 {
            let bar = |at: f32| (x - cx - at).abs() < 0.045 && (y - cy).abs() < 0.12;
            let pause = look.status == Status::Paused && (bar(-0.08) || bar(0.08));
            return (!pause).then_some(color);
        }
        // A clear ring keeps the badge apart from the padlock.
        if from_center < 0.32 {
            return None;
        }
    }
    let open = look.status == Status::NothingLocked;
    let body = rounded_box(x, y, (0.16, 0.44), (0.84, 0.94), 0.09);
    let shackle = shackle(x, if open { y + 0.06 } else { y }, open);
    let color = if look.pulse { GREEN } else { ink };
    (body || shackle).then_some(color)
}

fn rounded_box(x: f32, y: f32, min: (f32, f32), max: (f32, f32), r: f32) -> bool {
    let dx = (min.0 + r - x).max(x - (max.0 - r)).max(0.0);
    let dy = (min.1 + r - y).max(y - (max.1 - r)).max(0.0);
    dx.hypot(dy) <= r
}

fn shackle(x: f32, y: f32, open: bool) -> bool {
    let (center, outer, inner) = (0.32, 0.25, 0.15);
    let across = (x - 0.5).abs();
    if y <= center {
        let r = across.hypot(y - center);
        return (inner..=outer).contains(&r);
    }
    // An open padlock's right leg stops short of the body.
    let end = if open && x > 0.5 { center + 0.04 } else { 0.5 };
    y <= end && (inner..=outer).contains(&across)
}

#[cfg(test)]
mod tests {
    use super::*;

    const STATES: [Status; 5] = [
        Status::Protecting,
        Status::Paused,
        Status::Attention,
        Status::NothingLocked,
        Status::NotResponding,
    ];

    fn look(status: Status) -> Look {
        Look {
            status,
            pulse: false,
            light_taskbar: false,
        }
    }

    #[test]
    fn every_size_and_state_draws_something_with_clear_corners() {
        for size in [16, 20, 24, 32, 40] {
            for status in STATES {
                let p = draw(size, look(status));
                assert_eq!(p.len(), (size * size * 4) as usize);
                assert_eq!(p[3], 0, "top left corner is clear");
                let solid = p.chunks(4).filter(|px| px[3] == 255).count();
                assert!(solid > p.len() / 4 / 8, "{status:?} at {size}");
            }
        }
    }

    #[test]
    fn states_look_different() {
        let drawn = |l| draw(16, l);
        let normal = look(Status::Protecting);
        for status in &STATES[1..4] {
            assert_ne!(drawn(normal), drawn(look(*status)), "{status:?}");
        }
        for other in [
            Look {
                pulse: true,
                ..normal
            },
            Look {
                light_taskbar: true,
                ..normal
            },
        ] {
            assert_ne!(drawn(normal), drawn(other));
        }
    }
}
