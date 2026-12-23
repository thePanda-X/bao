use tray_icon::Icon;

type Point = (f32, f32);

const PAUSE_BARS: [(Point, Point); 2] = [((6.0, 5.5), (6.0, 10.5)), ((10.0, 5.5), (10.0, 10.5))];

const GREY: [f32; 3] = [120.0; 3];

/// Samples per pixel along each axis.
const SAMPLES: u32 = 4;

/// A grey tile with pause bars, shown instead of the app icon.
pub fn paused(size: u32) -> Icon {
    Icon::from_rgba(pixels(size), size, size).expect("the size matches")
}

/// Drawn on a 16 by 16 grid, whatever the size.
fn pixels(size: u32) -> Vec<u8> {
    let step = 16.0 / (size * SAMPLES) as f32;
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut tile, mut line) = (0.0, 0.0);
            for sample in 0..SAMPLES * SAMPLES {
                let point = (
                    ((x * SAMPLES + sample % SAMPLES) as f32 + 0.5) * step,
                    ((y * SAMPLES + sample / SAMPLES) as f32 + 0.5) * step,
                );
                if is_in_tile(point) {
                    tile += 1.0;
                    line += f32::from(PAUSE_BARS.iter().any(|&line| distance(point, line) <= 1.0));
                }
            }
            let white = if tile > 0.0 { line / tile } else { 0.0 };
            pixels.extend(GREY.map(|channel| (channel + (255.0 - channel) * white) as u8));
            pixels.push((tile * 255.0 / (SAMPLES * SAMPLES) as f32) as u8);
        }
    }
    pixels
}

fn is_in_tile((x, y): Point) -> bool {
    const HALF: f32 = 7.5;
    const RADIUS: f32 = 3.5;
    let beyond = |along: f32| ((along - 8.0).abs() - (HALF - RADIUS)).max(0.0);
    beyond(x).hypot(beyond(y)) <= RADIUS
}

fn distance((x, y): Point, ((x1, y1), (x2, y2)): (Point, Point)) -> f32 {
    let (dx, dy) = (x2 - x1, y2 - y1);
    let along = (((x - x1) * dx + (y - y1) * dy) / (dx * dx + dy * dy)).clamp(0.0, 1.0);
    (x - x1 - along * dx).hypot(y - y1 - along * dy)
}
