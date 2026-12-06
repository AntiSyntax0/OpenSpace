//! Developer tasks: `cargo run -p xtask -- artgen [out_dir]`.

use std::path::PathBuf;

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("artgen") => artgen(
            args.next()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("assets/sprites")),
        ),
        Some("sheet") => sheet(
            args.next()
                .map(PathBuf::from)
                .unwrap_or_else(|| PathBuf::from("sprite-sheet.png")),
        ),
        _ => {
            eprintln!(
                "usage: xtask artgen [out_dir]   (default out_dir: assets/sprites)\n       xtask sheet [out.png]        (contact sheet for eyeballing the art)"
            );
            std::process::exit(2);
        }
    }
}

fn artgen(out: PathBuf) -> anyhow::Result<()> {
    std::fs::create_dir_all(&out)?;
    let content = openspace_data::Content::builtin();
    let sprites = openspace_client::sprites::generate_all(&content);
    for (key, img) in &sprites {
        img.save(out.join(format!("{key}.png")))?;
    }
    println!("wrote {} sprites to {}", sprites.len(), out.display());
    Ok(())
}

/// Lay every non-variant sprite out on a dark background.
fn sheet(out: PathBuf) -> anyhow::Result<()> {
    let content = openspace_data::Content::builtin();
    let sprites = openspace_client::sprites::generate_all(&content);
    let (w, h) = (1600u32, 1000u32);
    let mut img = image::RgbaImage::from_pixel(w, h, image::Rgba([12, 14, 24, 255]));
    let (mut x, mut y, mut row_h) = (8u32, 8u32, 0u32);
    for (key, s) in sprites
        .iter()
        .filter(|(k, _)| !k.contains("_m") || k.ends_with("_m15"))
    {
        if key.contains("_enemy") && !key.starts_with("rail") && !key.starts_with("trooper") {
            continue;
        }
        if x + s.width() + 8 > w {
            x = 8;
            y += row_h + 8;
            row_h = 0;
        }
        if y + s.height() > h {
            break;
        }
        image::imageops::overlay(&mut img, s, x as i64, y as i64);
        x += s.width() + 8;
        row_h = row_h.max(s.height());
    }
    img.save(&out)?;
    println!("wrote {}", out.display());
    Ok(())
}
