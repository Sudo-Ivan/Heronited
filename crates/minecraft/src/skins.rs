//! Small cached account faces. Microsoft skins are cropped from the skin
//! texture; offline names get a generated Steve/Alex-like face by UUID parity.

use std::path::PathBuf;

use image::{ImageBuffer, Rgba, RgbaImage};

use crate::{Account, AccountKind, Root};

pub fn face_file(root: &Root, account: &Account) -> PathBuf {
    root.cache_dir().join("faces").join(format!("{}.png", account.id.replace([':', '/'], "_")))
}

fn generated(uuid: &str) -> RgbaImage {
    let alex = uuid.bytes().next().is_some_and(|b| b % 2 == 0);
    let skin = if alex { Rgba([245, 196, 154, 255]) } else { Rgba([196, 137, 91, 255]) };
    let hair = if alex { Rgba([176, 90, 45, 255]) } else { Rgba([55, 39, 25, 255]) };
    let eye = Rgba([45, 45, 75, 255]);
    let mut img = ImageBuffer::from_pixel(8, 8, skin);
    for x in 0..8 {
        for y in 0..2 {
            img.put_pixel(x, y, hair);
        }
    }
    img.put_pixel(1, 4, eye);
    img.put_pixel(6, 4, eye);
    img.put_pixel(3, 6, Rgba([112, 62, 50, 255]));
    img.put_pixel(4, 6, Rgba([112, 62, 50, 255]));
    img
}

fn crop_face(bytes: &[u8]) -> Result<RgbaImage, String> {
    let skin = image::load_from_memory(bytes).map_err(|e| format!("the skin is not an image: {e}"))?.to_rgba8();
    if skin.width() < 64 || skin.height() < 16 {
        return Err("the skin image is too small".into());
    }
    let mut face = image::imageops::crop_imm(&skin, 8, 8, 8, 8).to_image();
    let hat = image::imageops::crop_imm(&skin, 40, 8, 8, 8).to_image();
    image::imageops::overlay(&mut face, &hat, 0, 0);
    Ok(face)
}

/// Returns the cached face path, downloading or generating it when needed.
pub fn face(root: &Root, account: &Account) -> Result<PathBuf, String> {
    let dest = face_file(root, account);
    if dest.is_file() {
        return Ok(dest);
    }
    if let Some(parent) = dest.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("could not write {}: {e}", parent.display()))?;
    }
    let image = if account.kind == AccountKind::Microsoft {
        account
            .skin_url
            .as_deref()
            .and_then(|url| crate::http::get_stream(url).ok())
            .and_then(|mut r| {
                let mut bytes = Vec::new();
                std::io::Read::read_to_end(&mut r.body_mut().with_config().limit(4 * 1024 * 1024).reader(), &mut bytes).ok()?;
                crop_face(&bytes).ok()
            })
            .unwrap_or_else(|| generated(&account.uuid))
    } else {
        generated(&account.uuid)
    };
    image.save(&dest).map_err(|e| format!("could not write {}: {e}", dest.display()))?;
    Ok(dest)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn offline_faces_are_cached() {
        let dir = tempfile::tempdir().unwrap();
        let root = Root::at(dir.path());
        let account = Account::offline("Steve").unwrap();
        let first = face(&root, &account).unwrap();
        assert!(first.is_file());
        assert_eq!(face(&root, &account).unwrap(), first);
    }

    #[test]
    fn face_files_do_not_use_unsafe_paths() {
        let root = Root::at("/mc");
        let mut account = Account::offline("Steve").unwrap();
        account.id = "msa:a/b".into();
        assert_eq!(face_file(&root, &account), PathBuf::from("/mc/cache/faces/msa_a_b.png"));
    }
}
