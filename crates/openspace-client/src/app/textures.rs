//! Uploads the procedural (or overridden) sprites as egui textures.

use crate::sprites;
use bevy_egui::egui;
use openspace_data::Content;
use std::collections::HashMap;

pub struct Tex {
    pub handle: egui::TextureHandle,
    pub size: egui::Vec2,
}

pub struct Textures {
    map: HashMap<String, Tex>,
    pub fingerprint: u64,
    pub overrides: usize,
}

impl Textures {
    pub fn build(
        ctx: &egui::Context,
        content: &Content,
        override_dirs: &[std::path::PathBuf],
    ) -> Self {
        let mut images = sprites::generate_all(content);
        let overrides = sprites::apply_overrides(&mut images, override_dirs);
        let mut map = HashMap::new();
        for (key, img) in images {
            let size = [img.width() as usize, img.height() as usize];
            let ci = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
            let handle = ctx.load_texture(&key, ci, egui::TextureOptions::LINEAR);
            map.insert(
                key,
                Tex {
                    handle,
                    size: egui::vec2(size[0] as f32, size[1] as f32),
                },
            );
        }
        Textures {
            map,
            fingerprint: content.fingerprint(),
            overrides,
        }
    }

    pub fn get(&self, key: &str) -> Option<&Tex> {
        self.map.get(key)
    }
}
