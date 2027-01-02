//! `kandong --render <folder>`: the Reading as pictures at 100, 150 and 200%, light and dark, drawn by
//! the same code as the panel.

use std::collections::HashSet;
use std::path::Path;

use kandong_core::reading::{Layout, Style};
use windows_canvas::{GpuDevice, Matrix3x2, Result};

use crate::typeset::{self, Palette};

const TEXT: &str = "上次的钱我还没还你，@Lily 你别着急。这一行字写错了，女儿说要重写一遍，绿色的LOGO也得改。";

pub fn requested() -> bool {
    std::env::args().any(|a| a == "--render")
}

pub fn run() {
    let folder = std::env::args().skip_while(|a| a != "--render").nth(1).expect("a folder to write to");
    let analysis = crate::analyzer().expect("Data/").analyze(TEXT);
    let fonts = crate::fonts(Style::SHORT);
    let layout = Layout::new(&analysis.segments, 448.0, Style::SHORT, &fonts);
    let saved = HashSet::from(["着急".to_owned()]);
    for scale in [1.0f32, 1.5, 2.0] {
        for dark in [false, true] {
            let (width, height) = ((480.0 * scale) as u32, ((layout.height as f32 + 32.0) * scale).ceil() as u32);
            let draw = || -> Result<Vec<u8>> {
                let target = GpuDevice::new_or_warp()?.create_render_target(width, height)?;
                target.draw(|session| {
                    let palette = Palette { dark };
                    session.clear(typeset::color(palette.sheet()));
                    session.set_transform(&Matrix3x2 {
                        m11: scale,
                        m12: 0.0,
                        m21: 0.0,
                        m22: scale,
                        m31: 16.0 * scale,
                        m32: 16.0 * scale,
                    });
                    typeset::draw(session, &layout, &analysis.segments, &fonts, palette, Some(4), &saved)
                })?;
                target.read_pixels()
            };
            let name = format!("reading-{}-{}.bmp", (scale * 100.0) as u32, if dark { "dark" } else { "light" });
            write_bitmap(&Path::new(&folder).join(name), width, height, &draw().expect("drawing"));
        }
    }
}

fn write_bitmap(path: &Path, width: u32, height: u32, pixels: &[u8]) {
    let mut file = b"BM".to_vec();
    file.extend((54 + pixels.len() as u32).to_le_bytes());
    file.extend([0; 4]);
    file.extend(54u32.to_le_bytes());
    file.extend(40u32.to_le_bytes());
    file.extend(width.to_le_bytes());
    file.extend((-(height as i32)).to_le_bytes());
    file.extend([1, 0, 32, 0]);
    file.extend([0; 24]);
    file.extend(pixels);
    std::fs::write(path, file).expect("writing the picture");
}
