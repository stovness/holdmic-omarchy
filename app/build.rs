//! Render the tray icons from `data/icons/*.svg` at build time.
//!
//! The StatusNotifierItem protocol wants raw ARGB32 pixmaps, so the SVGs are
//! rasterised at the sizes tray hosts ask for and embedded in the binary.

use std::fs;
use std::path::PathBuf;

const SIZES: [u32; 3] = [22, 32, 48];

const ICONS: [(&str, &str); 3] = [
    ("live", "data/icons/holdmic-live.svg"),
    ("muted", "data/icons/holdmic-muted.svg"),
    ("off", "data/icons/holdmic-off.svg"),
];

fn main() {
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR is set by cargo"));
    println!("cargo:rerun-if-changed=data/icons");
    for (state, file) in ICONS {
        println!("cargo:rerun-if-changed={file}");
        let svg = fs::read(file).unwrap_or_else(|err| panic!("cannot read {file}: {err}"));
        let tree = resvg::usvg::Tree::from_data(&svg, &resvg::usvg::Options::default())
            .unwrap_or_else(|err| panic!("cannot parse {file}: {err}"));
        let source = tree.size();
        let longest = source.width().max(source.height());
        for size in SIZES {
            let mut pixmap = resvg::tiny_skia::Pixmap::new(size, size)
                .unwrap_or_else(|| panic!("cannot allocate a {size}px pixmap"));
            let scale = size as f32 / longest;
            resvg::render(
                &tree,
                resvg::tiny_skia::Transform::from_scale(scale, scale),
                &mut pixmap.as_mut(),
            );
            let argb = to_argb(pixmap.data());
            let path = out.join(format!("tray-{state}-{size}.argb"));
            fs::write(&path, argb).unwrap_or_else(|err| panic!("cannot write {}: {err}", path.display()));
        }
    }
}

/// tiny-skia gives premultiplied RGBA; the tray protocol wants straight ARGB32
/// in network byte order.
fn to_argb(rgba: &[u8]) -> Vec<u8> {
    let mut argb = Vec::with_capacity(rgba.len());
    for pixel in rgba.as_chunks::<4>().0 {
        let alpha = pixel[3];
        argb.push(alpha);
        for channel in &pixel[..3] {
            let value = if alpha == 0 {
                0
            } else {
                ((u32::from(*channel) * 255 + u32::from(alpha) / 2) / u32::from(alpha)).min(255) as u8
            };
            argb.push(value);
        }
    }
    argb
}
