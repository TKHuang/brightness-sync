use super::{Icon, TrayStatus, TrayTextColor};
use zeno::{Cap, Join, Mask, Stroke, Transform};

// Design in a 16×16 grid, with extra resolution for Windows display scaling.
const SIZE: u32 = 32;
const SCALE: f32 = SIZE as f32 / 16.0;
const TILE: &str = "M5 0H11Q16 0 16 5V11Q16 16 11 16H5Q0 16 0 11V5Q0 0 5 0Z";
const INSET: &str = "M5 1.3H11Q15 1.3 15 5V11Q15 14.7 11 14.7H5Q1 14.7 1 11V5Q1 1.3 5 1.3Z";

// Centerline paths with rounded terminals. Keep the counters open at tray size.
const DIGITS: [&str; 10] = [
    "M0 3Q0 0 2 0T4 3V5Q4 8 2 8T0 5Z",
    "M.4 1.5L2.5 0V8M.6 8H4",
    "M0 1.4C.6 -.8 4 -.4 4 1.9Q4 3.4 2.5 4.9L0 8H4",
    "M0 .5Q4 -1 4 1.9Q4 4 1.6 4Q4 4 4 6Q4 9 0 7.5",
    "M3.2 8V0L0 5.4H4.3",
    "M4 0H.4L.1 3.6C5 2 5 9.5 0 7.6",
    "M3.6 0Q0 0 0 5.1C0 9 4 8.9 4 5.6C4 2.6 .8 2.6 0 5",
    "M0 0H4L1 8",
    "M2 4C-.6 4 -.6 0 2 0S4.6 4 2 4C-.7 4 -.7 8 2 8S4.7 4 2 4Z",
    "M.4 8Q4 8 4 2.9C4 -1 0 -.9 0 2.4C0 5.4 3.2 5.4 4 3",
];

pub fn icon(status: TrayStatus, color: TrayTextColor) -> anyhow::Result<Icon> {
    Ok(Icon::from_rgba(render(status, color), SIZE, SIZE)?)
}

fn render(status: TrayStatus, color: TrayTextColor) -> Vec<u8> {
    let (start, end) = match status {
        TrayStatus::Active(_) => ([255, 228, 154], [255, 120, 99]),
        TrayStatus::Paused(_) => ([220, 215, 255], [153, 139, 247]),
        TrayStatus::Error => ([255, 182, 181], [255, 84, 108]),
    };
    let shape = |path: &str| {
        Mask::new(path)
            .size(SIZE, SIZE)
            .transform(Some(Transform::scale(SCALE, SCALE)))
            .render()
            .0
    };
    let tile = shape(TILE);
    let inset = (color != TrayTextColor::Black).then(|| shape(INSET));
    let mut ink = vec![0; tile.len()];
    let mut draw = |path: &str, x: f32, width: f32, weight: f32| {
        let transform =
            Transform::scale(width * SCALE, SCALE).then_translate(x * SCALE, 4.0 * SCALE);
        let (mask, _) = Mask::new(path)
            .size(SIZE, SIZE)
            .style(Stroke::new(weight).cap(Cap::Round).join(Join::Round))
            .transform(Some(transform))
            .render();
        for (dst, src) in ink.iter_mut().zip(mask) {
            *dst = (*dst).max(src);
        }
    };
    match status {
        TrayStatus::Active(100..) => {
            draw("M0 1.5L1.2 0V8", 2.45, 1.0, 1.45);
            draw(DIGITS[0], 5.7, 0.68, 1.62);
            draw(DIGITS[0], 10.1, 0.68, 1.62);
        }
        TrayStatus::Active(n) if n < 10 => draw(DIGITS[n as usize], 5.4, 1.3, 1.85),
        TrayStatus::Active(n) => {
            draw(DIGITS[(n / 10) as usize], 2.8, 1.0, 1.65);
            draw(DIGITS[(n % 10) as usize], 9.2, 1.0, 1.65);
        }
        TrayStatus::Paused(_) => draw("M0 1V7M5 1V7", 5.5, 1.0, 2.6),
        TrayStatus::Error => draw("M0 0V4.6M0 7.8V8", 8.0, 1.0, 2.2),
    }
    let dark = [20, 21, 36, 255];
    let fg = if inset.is_some() { color.rgba() } else { dark };
    let mut pixels = Vec::with_capacity(tile.len() * 4);
    for (i, alpha) in tile.into_iter().enumerate() {
        let t = (i as u32 % SIZE + i as u32 / SIZE) as f32 / (2 * SIZE - 2) as f32;
        let inner = inset.as_ref().map_or(0, |m| m[i]) as f32 / 255.0;
        let coverage = ink[i] as f32 / 255.0;
        for c in 0..3 {
            let gradient = start[c] as f32 * (1.0 - t) + end[c] as f32 * t;
            let bg = gradient * (1.0 - inner) + dark[c] as f32 * inner;
            pixels.push((bg * (1.0 - coverage) + fg[c] as f32 * coverage).round() as u8);
        }
        pixels.push(alpha);
    }
    pixels
}

#[test]
fn every_level_and_status_has_a_distinct_badge() {
    for &color in TrayTextColor::ALL {
        let mut seen = std::collections::HashSet::new();
        for status in (0..=100)
            .map(TrayStatus::Active)
            .chain([TrayStatus::Paused(None), TrayStatus::Error])
        {
            let pixels = render(status, color);
            assert_eq!(pixels.len(), (SIZE * SIZE * 4) as usize);
            assert_eq!(pixels[3], 0, "corner must be transparent");
            assert!(seen.insert(pixels), "{color:?} {status:?}");
        }
    }
}
