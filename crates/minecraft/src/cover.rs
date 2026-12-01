//! The generated fallback cover of a Minecraft instance.

use std::fs;
use std::path::PathBuf;

use image::{Rgba, RgbaImage};

use crate::{Instance, Root};

const CELLS: u32 = 16;
const CELL: u32 = 32;
const SIZE: u32 = CELLS * CELL;

fn path(root: &Root) -> PathBuf {
    root.cache_dir().join("default-cover.png")
}

fn noise(x: u32, y: u32) -> u32 {
    let mut n = x.wrapping_mul(0x9e37_79b9).wrapping_add(y.wrapping_mul(0x85eb_ca6b));
    n ^= n >> 16;
    n = n.wrapping_mul(0x27d4_eb2d);
    n ^= n >> 15;
    n % 4
}

fn grass(x: u32, y: u32) -> Rgba<u8> {
    match noise(x, y) {
        0 => Rgba([83, 148, 61, 255]),
        1 => Rgba([96, 165, 69, 255]),
        2 => Rgba([74, 132, 55, 255]),
        _ => Rgba([105, 177, 75, 255]),
    }
}

fn dirt(x: u32, y: u32) -> Rgba<u8> {
    match noise(x + 19, y + 7) {
        0 => Rgba([114, 78, 51, 255]),
        1 => Rgba([133, 94, 63, 255]),
        2 => Rgba([96, 65, 43, 255]),
        _ => Rgba([146, 105, 70, 255]),
    }
}

/// Writes the small pixel-art grass block used when an instance has no
/// modpack image. It is generated locally rather than copied from Minecraft's
/// artwork.
pub fn ensure_default(root: &Root) -> Result<PathBuf, String> {
    let out = path(root);
    if out.is_file() {
        return Ok(out);
    }
    if let Some(parent) = out.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
    }
    let mut image = RgbaImage::new(SIZE, SIZE);
    for y in 0..CELLS {
        for x in 0..CELLS {
            let mut px = if y < 5 { grass(x, y) } else { dirt(x, y) };
            if y == 4 {
                px = Rgba([62, 112, 47, 255]);
            }
            if x == 0 || y == 0 {
                px.0 = px.0.map(|v| (v as u16 * 5 / 8) as u8);
            } else if x == CELLS - 1 || y == CELLS - 1 {
                px.0 = px.0.map(|v| (v as u16 * 7 / 8) as u8);
            }
            for py in y * CELL..(y + 1) * CELL {
                for px_x in x * CELL..(x + 1) * CELL {
                    image.put_pixel(px_x, py, px);
                }
            }
        }
    }
    image.save(&out).map_err(|e| format!("could not write {}: {e}", out.display()))?;
    Ok(out)
}

/// The instance's own modpack image, else the generated Minecraft cover.
pub fn source(root: &Root, instance: &Instance) -> Option<String> {
    if let Some(cover) = instance.cover.as_deref().map(str::trim).filter(|cover| !cover.is_empty()) {
        return Some(cover.to_string());
    }
    let path = ensure_default(root).ok()?;
    Some(path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_default_cover_is_written_once_as_a_png() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let path = ensure_default(&root).unwrap();
        let bytes = fs::read(&path).unwrap();
        assert!(bytes.starts_with(&[0x89, b'P', b'N', b'G']));
        let before = fs::metadata(&path).unwrap().modified().unwrap();
        assert_eq!(ensure_default(&root).unwrap(), path);
        assert_eq!(fs::metadata(dir.path().join("cache/default-cover.png")).unwrap().modified().unwrap(), before);
    }

    #[test]
    fn a_modpack_cover_wins_over_the_default() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let mut instance = Instance::new("Pack", "1.21.4");
        assert!(source(&root, &instance).unwrap().ends_with("default-cover.png"));
        instance.cover = Some("https://cdn.example/pack.png".into());
        assert_eq!(source(&root, &instance).as_deref(), Some("https://cdn.example/pack.png"));
    }
}
