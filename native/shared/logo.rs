use slint::{Color, Image, Rgba8Pixel, SharedPixelBuffer};

const SIZE: usize = 256;
// Raster lettering extracted from the original Photoshop logo.
const MARK: &[u8; SIZE * SIZE] = include_bytes!("../ui/assets/laa-mark.alpha");

pub fn icon(accent: Color, original_green: bool) -> Image {
    let mut pixels = SharedPixelBuffer::<Rgba8Pixel>::new(SIZE as u32, SIZE as u32);
    for (index, pixel) in pixels.make_mut_slice().iter_mut().enumerate() {
        let x = index % SIZE;
        let y = index / SIZE;
        let distance_x = x.min(SIZE - 1 - x) as f32;
        let distance_y = y.min(SIZE - 1 - y) as f32;
        let corner = if distance_x < 44.0 && distance_y < 44.0 {
            let dx = 44.0 - distance_x;
            let dy = 44.0 - distance_y;
            (44.0 - (dx * dx + dy * dy).sqrt()).clamp(0.0, 1.0)
        } else {
            1.0
        };
        let t = y as f32 / (SIZE - 1) as f32;
        let (r, g, b) = if original_green {
            (0.0, 75.0 + 110.0 * t, 2.0 + 15.0 * t)
        } else {
            let shade = 0.47 + 0.44 * t;
            (
                accent.red() as f32 * shade,
                accent.green() as f32 * shade,
                accent.blue() as f32 * shade,
            )
        };
        let mark = MARK[index] as f32 / 255.0;
        let blend = |base: f32| (base * (1.0 - mark) + 255.0 * mark).round() as u8;
        *pixel = Rgba8Pixel {
            r: blend(r),
            g: blend(g),
            b: blend(b),
            a: (corner * 255.0).round() as u8,
        };
    }
    Image::from_rgba8(pixels)
}
