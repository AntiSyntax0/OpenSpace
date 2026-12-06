//! In-game shell (nav bar, HUD) and the base view with build/placement/info/queue.

use super::frame::{cost_label, res_color};
use super::game::*;
use super::textures::Textures;
use super::world::*;
use crate::econ::{fmt_duration, fmt_num};
use crate::iso::Camera;
use crate::sprites::Tint;
use bevy_egui::egui::{self, Color32, PointerButton, RichText, Sense, Stroke};
use openspace_data::{BASE_SIZE, BuildingDef, BuildingKind, ResourceKind};
use openspace_proto::*;
use openspace_sim::econ::{scaled_secs, shards_to_skip};
use std::rc::Rc;

pub const CATEGORIES: [&str; 4] = ["Economy", "Military", "Defense", "Utility"];

pub fn category_of(k: BuildingKind) -> Option<usize> {
    match k {
        BuildingKind::Extractor(_) | BuildingKind::Storage(_) => Some(0),
        BuildingKind::Factory(_) | BuildingKind::Lab => Some(1),
        BuildingKind::Defense | BuildingKind::Wall | BuildingKind::ShieldPylon => Some(2),
        BuildingKind::DroneBay | BuildingKind::Comms => Some(3),
        BuildingKind::Core => None,
    }
}

/// Shared pan/zoom handling for world views.
pub fn camera_controls(
    cam: &mut Camera,
    ui: &egui::Ui,
    resp: &egui::Response,
    rect: egui::Rect,
    edge_pan: bool,
    left_drag_pans: bool,
    dt: f32,
) {
    let dragging = resp.dragged_by(PointerButton::Middle)
        || resp.dragged_by(PointerButton::Secondary)
        || (left_drag_pans && resp.dragged_by(PointerButton::Primary));
    if dragging {
        let d = resp.drag_delta();
        cam.x -= d.x / cam.zoom;
        cam.y += d.y / cam.zoom;
    }
    if resp.hovered() {
        let scroll = ui.input(|i| i.smooth_scroll_delta.y);
        if scroll != 0.0 {
            // zoom towards the cursor
            if let Some(p) = resp.hover_pos() {
                let c = (rect.center().x, rect.center().y);
                let before = cam.screen_to_world(c, (p.x, p.y));
                cam.zoom_by((scroll * 0.0015).exp());
                let after = cam.screen_to_world(c, (p.x, p.y));
                cam.x += before.0 - after.0;
                cam.y += before.1 - after.1;
            }
        }
    }
    let speed = 600.0 / cam.zoom.max(0.4) * dt;
    let (mut dx, mut dy) = (0.0, 0.0);
    if !ui.ctx().egui_wants_keyboard_input() {
        ui.input(|i| {
            if i.key_down(egui::Key::W) || i.key_down(egui::Key::ArrowUp) {
                dy += 1.0;
            }
            if i.key_down(egui::Key::S) || i.key_down(egui::Key::ArrowDown) {
                dy -= 1.0;
            }
            if i.key_down(egui::Key::A) || i.key_down(egui::Key::ArrowLeft) {
                dx -= 1.0;
            }
            if i.key_down(egui::Key::D) || i.key_down(egui::Key::ArrowRight) {
                dx += 1.0;
            }
        });
    }
    if edge_pan {
        if let Some(p) = ui.input(|i| i.pointer.hover_pos()) {
            if rect.contains(p) && resp.hovered() {
                let m = 6.0;
                if p.x < rect.left() + m {
                    dx -= 1.0;
                } else if p.x > rect.right() - m {
                    dx += 1.0;
                }
                if p.y < rect.top() + m {
                    dy += 1.0;
                } else if p.y > rect.bottom() - m {
                    dy -= 1.0;
                }
            }
        }
    }
    cam.x += dx * speed;
    cam.y += dy * speed;
    cam.clamp_to_base(BASE_SIZE as f32);
}

/// Pick the building under screen point `p`. A building occupies its iso
/// footprint extruded upwards by its sprite height, so clicking the tall part
/// of a sprite selects it, not whatever stands behind it. The nearest
/// building wins (same order as drawing).
pub fn pick_building(
    view: &View,
    content: &openspace_data::Content,
    layout: &BaseLayout,
    p: egui::Pos2,
) -> Option<u32> {
    let mut best: Option<(f32, u32)> = None;
    for b in &layout.buildings {
        let Some(d) = content.building(&b.def) else {
            continue;
        };
        let s = d.size as f32;
        // sprite height above the footprint diamond, in screen px
        let head = view
            .tex
            .get(&crate::sprites::building_key(&d.id, Tint::Player))
            .map(|t| (t.size.y - 32.0 * s).max(0.0))
            .unwrap_or(0.0)
            * 0.8;
        let mut hit = false;
        let steps = (head * view.cam.zoom / 6.0).ceil() as i32;
        for k in 0..=steps {
            let lift = if steps == 0 {
                0.0
            } else {
                head * view.cam.zoom * k as f32 / steps as f32
            };
            let t = view.tile_at(egui::pos2(p.x, p.y + lift));
            if t.0 >= b.x as f32
                && t.0 < b.x as f32 + s
                && t.1 >= b.y as f32
                && t.1 < b.y as f32 + s
            {
                hit = true;
                break;
            }
        }
        if hit {
            // nearest = smallest far-corner depth
            let depth = depth_of(b, content);
            if best.is_none_or(|(bd, _)| depth < bd) {
                best = Some((depth, b.id));
            }
        }
    }
    best.map(|(_, id)| id)
}

impl Game {
    pub fn build_busy(&self) -> usize {
        self.player
            .as_ref()
            .map(|p| {
                p.queues
                    .iter()
                    .filter(|q| matches!(q.kind, QueueKind::Build { .. }))
                    .count()
            })
            .unwrap_or(0)
    }

    pub fn ui_game(&mut self, root: &mut egui::Ui) {
        let Some(player) = self.player.clone() else {
            self.screen = Screen::Menu;
            return;
        };
        let Some(tex) = self.textures.clone() else {
            return;
        };
        // Navigation bar
        egui::Panel::top("nav").show(root, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new("OPENSPACE")
                        .strong()
                        .color(Color32::from_rgb(110, 205, 255)),
                );
                ui.separator();
                for (t, name) in Tab::ALL {
                    let mut label = name.to_string();
                    if t == Tab::Log && player.battles_unseen > 0 {
                        label = format!("{name} ({})", player.battles_unseen);
                    }
                    if ui.selectable_label(self.tab == t, label).clicked() {
                        self.tab = t;
                        self.base.placing = None;
                        self.base.moving = None;
                    }
                }
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui.button("Menu").clicked() {
                        self.disconnect_to_menu(None);
                    }
                    if ui.button("Settings").clicked() {
                        self.screen = Screen::Settings;
                    }
                    if ui.selectable_label(self.chat.open, "Chat").clicked() {
                        self.chat.open = !self.chat.open;
                    }
                    ui.label(RichText::new(&player.name).color(Color32::from_rgb(150, 220, 255)));
                });
            });
        });
        self.ui_hud(root, &player, &tex);
        if self.chat.open {
            self.ui_chat_panel(root);
        }
        match self.tab {
            Tab::Base => self.ui_base_tab(root, &player, &tex),
            Tab::Army => self.ui_army_tab(root, &player, &tex),
            Tab::Map => self.ui_map_tab(root, &player, &tex),
            Tab::Log => self.ui_log_tab(root),
            Tab::Alliance => self.ui_alliance_tab(root, &player),
            Tab::Leaders => self.ui_leaders_tab(root),
        }
    }

    fn ui_hud(&mut self, root: &mut egui::Ui, p: &PlayerView, tex: &Textures) {
        let cur = self.current_resources().unwrap_or(p.resources);
        let now = self.server_now();
        let bal = &self.content.balance;
        egui::Panel::top("hud").show(root, |ui| {
            ui.horizontal_wrapped(|ui| {
                for (i, k) in ResourceKind::ALL.iter().enumerate() {
                    let key = ["icon_ferrite", "icon_helium3", "icon_plasma"][i];
                    if let Some(t) = tex.get(key) {
                        ui.image((t.handle.id(), egui::vec2(18.0, 18.0)));
                    }
                    let (c, cap, rate) = (
                        cur.get(*k),
                        p.capacity.get(*k),
                        p.production_per_hour.get(*k),
                    );
                    let full = c >= cap;
                    ui.label(RichText::new(fmt_num(c)).strong().color(if full {
                        Color32::from_rgb(255, 200, 80)
                    } else {
                        res_color(i)
                    }))
                    .on_hover_text(format!(
                        "{}: {c} / {cap}\n+{rate} per hour{}",
                        k.name(),
                        if full { "\nStorage full!" } else { "" }
                    ));
                    ui.label(
                        RichText::new(format!("/ {}  +{}/h", fmt_num(cap), fmt_num(rate)))
                            .small()
                            .color(Color32::GRAY),
                    );
                    ui.add_space(8.0);
                }
                ui.separator();
                if let Some(t) = tex.get("icon_shard") {
                    ui.image((t.handle.id(), egui::vec2(18.0, 18.0)));
                }
                ui.label(
                    RichText::new(format!("{}", p.shards))
                        .strong()
                        .color(Color32::from_rgb(255, 225, 120)),
                )
                .on_hover_text("Aether Shards");
                ui.separator();
                let prev = if p.level >= 2 {
                    bal.xp_curve.get(p.level as usize - 2).copied().unwrap_or(0)
                } else {
                    0
                };
                let (frac, text) = match bal.xp_for_next(p.level) {
                    Some(next) => (
                        ((p.xp.saturating_sub(prev)) as f32 / (next - prev).max(1) as f32)
                            .clamp(0.0, 1.0),
                        format!("Lv {}  {}/{} xp", p.level, p.xp, next),
                    ),
                    None => (1.0, format!("Lv {} (max)", p.level)),
                };
                ui.add(egui::ProgressBar::new(frac).desired_width(150.0).text(text));
                ui.separator();
                let busy = self.build_busy();
                ui.label(format!("Builders {}/{}", busy, p.builders));
                if p.shield_until > now {
                    ui.label(
                        RichText::new(format!("Shield {}", fmt_duration(p.shield_until - now)))
                            .color(Color32::from_rgb(110, 210, 255)),
                    );
                }
                if p.daily_available
                    && ui
                        .button(
                            RichText::new(format!(
                                "Claim daily (+{} shards)",
                                bal.daily_login_shards
                            ))
                            .color(Color32::from_rgb(255, 225, 120)),
                        )
                        .clicked()
                {
                    self.act("Daily reward", Request::ClaimDaily);
                }
            });
        });
    }

    pub fn ui_base_tab(&mut self, root: &mut egui::Ui, p: &PlayerView, tex: &Rc<Textures>) {
        let content = self.content;
        if self.base.menu_open {
            egui::Panel::left("build_menu")
                .default_size(300.0)
                .show(root, |ui| {
                    self.ui_build_menu(ui, p, tex);
                });
        }
        egui::Panel::right("info_queue")
            .resizable(false)
            .exact_size(290.0)
            .show(root, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    if let Some(sel) = self.base.selected {
                        if p.layout.get(sel).is_some() {
                            self.ui_building_info(ui, p, tex, sel);
                            ui.separator();
                        } else {
                            self.base.selected = None;
                        }
                    }
                    self.ui_queue(ui, p);
                });
            });
        egui::CentralPanel::default()
            .frame(egui::Frame::new())
            .show(root, |ui| {
                let rect = ui.available_rect_before_wrap();
                let resp = ui.allocate_rect(rect, Sense::click_and_drag());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 0.0, Color32::from_rgb(5, 7, 15));
                if !self.base.cam_init {
                    self.base.cam = Camera::centered_on_base(BASE_SIZE as f32);
                    self.base.cam.zoom =
                        (rect.height() * 1.6 / (BASE_SIZE as f32 * 32.0 + 200.0)).clamp(0.6, 1.1);
                    self.base.cam_init = true;
                }
                let dt = ui.input(|i| i.stable_dt);
                camera_controls(
                    &mut self.base.cam,
                    ui,
                    &resp,
                    rect,
                    self.settings.edge_pan,
                    true,
                    dt,
                );
                let view = View {
                    painter: &painter,
                    centre: rect.center(),
                    cam: self.base.cam,
                    tex,
                };
                view.ground(BASE_SIZE);
                let masks = wall_masks(content, &p.layout.buildings);
                let ptr = self
                    .sptr
                    .tile
                    .map(|t| view.pos(t.0, t.1))
                    .or(resp.hover_pos());
                let clicked =
                    resp.clicked_by(PointerButton::Primary) || std::mem::take(&mut self.sptr.click);
                let hover = ptr.map(|h| view.tile_at(h));
                // placement ghost spec
                let place_def = self.base.placing.as_ref().and_then(|d| content.building(d));
                let move_id = self.base.moving;
                let move_def = move_id
                    .and_then(|id| p.layout.get(id))
                    .and_then(|b| content.building(&b.def));
                let ghost_def = place_def.or(move_def);
                let ghost_origin = hover.zip(ghost_def).map(|(t, d)| {
                    (
                        (t.0 - d.size as f32 / 2.0).round() as i16,
                        (t.1 - d.size as f32 / 2.0).round() as i16,
                    )
                });
                let valid = ghost_def
                    .zip(ghost_origin)
                    .map(|(d, (x, y))| match move_id {
                        Some(id) => p.layout.check_spot(content, &d.id, x, y, Some(id)).is_ok(),
                        None => p.layout.check_new(content, &d.id, x, y).is_ok(),
                    });

                let mut order: Vec<&openspace_sim::PlacedBuilding> =
                    p.layout.buildings.iter().collect();
                order.sort_by(|a, b| depth_of(b, content).total_cmp(&depth_of(a, content)));
                let now = self.server_now_f();
                for b in order {
                    let ghosted = move_id == Some(b.id);
                    let g = ghosted.then(|| Color32::from_white_alpha(70));
                    draw_building(
                        &view,
                        content,
                        b,
                        Tint::Player,
                        &masks,
                        g,
                        self.base.selected == Some(b.id),
                        true,
                    );
                }
                // overlays on top of every building: selection + build timers
                if let Some(sel) = self.base.selected.and_then(|id| p.layout.get(id)) {
                    let sz = content
                        .building(&sel.def)
                        .map(|d| d.size as f32)
                        .unwrap_or(1.0);
                    view.diamond(
                        sel.x as f32,
                        sel.y as f32,
                        sz,
                        sz,
                        Color32::from_rgba_unmultiplied(120, 220, 255, 28),
                        Stroke::new(2.5, Color32::from_rgb(130, 225, 255)),
                    );
                }
                for b in &p.layout.buildings {
                    if let Some(q) = p.queues.iter().find(
                        |q| matches!(q.kind, QueueKind::Build { building, .. } if building == b.id),
                    ) {
                        let s = content
                            .building(&b.def)
                            .map(|d| d.size as f32)
                            .unwrap_or(1.0);
                        let c = view.pos(b.x as f32 + s / 2.0, b.y as f32 + s / 2.0);
                        let top = egui::pos2(c.x, c.y - (26.0 + 14.0 * s) * view.cam.zoom);
                        let frac = ((now - q.started_at as f64)
                            / ((q.finish_at - q.started_at).max(1)) as f64)
                            as f32;
                        view.bar(top, 56.0, frac, Color32::from_rgb(255, 200, 70));
                        let label = fmt_duration((q.finish_at as f64 - now).ceil().max(0.0) as i64);
                        let galley = painter.layout_no_wrap(
                            label,
                            egui::FontId::proportional(13.0),
                            Color32::from_rgb(255, 230, 150),
                        );
                        let r = egui::Rect::from_center_size(
                            egui::pos2(top.x, top.y - 10.0),
                            galley.size() + egui::vec2(8.0, 2.0),
                        );
                        painter.rect_filled(r, 3.0, Color32::from_black_alpha(190));
                        painter.galley(r.center() - galley.size() / 2.0, galley, Color32::WHITE);
                    }
                }
                if let (Some(d), Some((x, y)), Some(ok)) = (ghost_def, ghost_origin, valid) {
                    let s = d.size as f32;
                    let col = if ok {
                        Color32::from_rgba_unmultiplied(60, 255, 120, 70)
                    } else {
                        Color32::from_rgba_unmultiplied(255, 60, 60, 80)
                    };
                    view.diamond(
                        x as f32,
                        y as f32,
                        s,
                        s,
                        col,
                        Stroke::new(2.0, dim(col, 220)),
                    );
                    let ghost = openspace_sim::PlacedBuilding {
                        id: 0,
                        def: d.id.clone(),
                        level: 1,
                        x,
                        y,
                    };
                    let tint = if ok {
                        Color32::from_rgba_unmultiplied(200, 255, 210, 170)
                    } else {
                        Color32::from_rgba_unmultiplied(255, 150, 150, 170)
                    };
                    draw_building(
                        &view,
                        content,
                        &ghost,
                        Tint::Player,
                        &masks,
                        Some(tint),
                        false,
                        false,
                    );
                }
                // interactions
                if ghost_def.is_some() {
                    if ui.input(|i| i.key_pressed(egui::Key::Escape)) || resp.secondary_clicked() {
                        self.base.placing = None;
                        self.base.moving = None;
                    }
                    if clicked {
                        if let (Some(d), Some((x, y)), Some(true)) =
                            (ghost_def, ghost_origin, valid)
                        {
                            if let Some(id) = move_id {
                                self.act("Move", Request::Move { building: id, x, y });
                                self.base.moving = None;
                            } else {
                                self.act(
                                    "Place",
                                    Request::Place {
                                        def: d.id.clone(),
                                        x,
                                        y,
                                    },
                                );
                                if !ui.input(|i| i.modifiers.shift) {
                                    self.base.placing = None;
                                }
                            }
                        }
                    }
                    painter.text(
                        rect.center_top() + egui::vec2(0.0, 10.0),
                        egui::Align2::CENTER_TOP,
                        "Click to place - Right click / Esc to cancel (hold Shift to keep placing)",
                        egui::FontId::proportional(14.0),
                        Color32::from_rgb(200, 230, 255),
                    );
                } else if clicked {
                    self.base.selected =
                        ptr.and_then(|h| pick_building(&view, content, &p.layout, h));
                }
                if !self.base.menu_open {
                    let r = egui::Rect::from_min_size(
                        rect.min + egui::vec2(10.0, 10.0),
                        egui::vec2(110.0, 28.0),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(r), |ui| {
                        if ui.button("Build menu (B)").clicked() {
                            self.base.menu_open = true;
                        }
                    });
                }
            });
    }

    fn ui_build_menu(&mut self, ui: &mut egui::Ui, p: &PlayerView, tex: &Textures) {
        let content = self.content;
        ui.horizontal(|ui| {
            ui.heading("Build");
            if ui.small_button("Hide (B)").clicked() {
                self.base.menu_open = false;
            }
        });
        ui.horizontal(|ui| {
            for (i, c) in CATEGORIES.iter().enumerate() {
                if ui.selectable_label(self.base.category == i, *c).clicked() {
                    self.base.category = i;
                }
            }
        });
        ui.separator();
        let have = self.current_resources();
        let core = p.layout.core_level(content);
        let ts = self.time_scale();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for def in content
                .buildings
                .iter()
                .filter(|d| category_of(d.kind) == Some(self.base.category))
            {
                let need = def.core_required_for(1);
                let max = def.max_count_at_core(core.max(1));
                let count = p.layout.count_of(&def.id);
                let locked = core < need;
                let at_limit = count >= max;
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.label(RichText::new(&def.name).strong());
                        ui.label(
                            RichText::new(format!("{count}/{max}"))
                                .small()
                                .color(Color32::GRAY),
                        );
                    });
                    ui.label(
                        RichText::new(&def.description)
                            .small()
                            .color(Color32::from_rgb(150, 165, 190)),
                    );
                    let st = def.stats(1);
                    ui.horizontal(|ui| {
                        cost_label(ui, Some(tex), &st.cost, have.as_ref());
                        ui.label(format!(
                            "| {}",
                            fmt_duration(scaled_secs(st.build_secs, ts) as i64)
                        ));
                    });
                    if locked {
                        ui.label(
                            RichText::new(format!("Requires Command Core {need}"))
                                .color(Color32::from_rgb(255, 130, 100)),
                        );
                    } else if at_limit {
                        ui.label(
                            RichText::new(if max == 0 {
                                "Not available at this Core level".to_string()
                            } else {
                                format!("Limit reached ({max}) - upgrade the Core for more")
                            })
                            .color(Color32::from_rgb(250, 190, 90)),
                        );
                    }
                    let active = self.base.placing.as_deref() == Some(def.id.as_str());
                    if ui
                        .add_enabled(
                            !locked && !at_limit,
                            egui::Button::new(if active { "Placing..." } else { "Build" })
                                .selected(active),
                        )
                        .clicked()
                    {
                        self.base.placing = Some(def.id.clone());
                        self.base.moving = None;
                    }
                });
            }
        });
    }

    fn ui_building_info(&mut self, ui: &mut egui::Ui, p: &PlayerView, tex: &Textures, id: u32) {
        let content = self.content;
        let Some(b) = p.layout.get(id) else { return };
        let Some(def) = content.building(&b.def) else {
            return;
        };
        ui.label(RichText::new(&def.name).size(18.0).strong());
        ui.label(format!(
            "Level {} / {}   at ({}, {})",
            b.level, def.max_level, b.x, b.y
        ));
        ui.label(
            RichText::new(&def.description)
                .small()
                .color(Color32::from_rgb(150, 165, 190)),
        );
        if b.level == 0 {
            ui.label(RichText::new("Under construction").color(Color32::from_rgb(255, 200, 70)));
            return;
        }
        stats_grid(ui, def, b.level, None);
        let ts = self.time_scale();
        let queued = p
            .queues
            .iter()
            .any(|q| matches!(q.kind, QueueKind::Build { building, .. } if building == id));
        if b.level < def.max_level {
            let next = def.stats(b.level + 1);
            ui.separator();
            ui.label(RichText::new(format!("Next: level {}", b.level + 1)).strong());
            stats_grid(ui, def, b.level + 1, Some(def.stats(b.level)));
            let have = self.current_resources();
            ui.horizontal(|ui| {
                cost_label(ui, Some(tex), &next.cost, have.as_ref());
                ui.label(format!(
                    "| {}",
                    fmt_duration(scaled_secs(next.build_secs, ts) as i64)
                ));
            });
            let check = p.layout.check_upgrade(content, id);
            let busy_all = self.build_busy() as u32 >= p.builders;
            let afford = have.is_none_or(|h| h.covers(&next.cost));
            if let Err(e) = &check {
                ui.label(RichText::new(e.to_string()).color(Color32::from_rgb(255, 130, 100)));
            }
            if busy_all && !queued {
                ui.label(
                    RichText::new("All builders are busy").color(Color32::from_rgb(250, 190, 90)),
                );
            }
            if ui
                .add_enabled(
                    check.is_ok() && !queued && afford,
                    egui::Button::new("Upgrade"),
                )
                .clicked()
            {
                self.act("Upgrade", Request::Upgrade { building: id });
            }
        } else {
            ui.label(RichText::new("Max level").color(Color32::from_rgb(120, 220, 140)));
        }
        ui.horizontal(|ui| {
            if ui.add_enabled(!queued, egui::Button::new("Move")).clicked() {
                self.base.moving = Some(id);
                self.base.placing = None;
            }
            if def.kind != BuildingKind::Core {
                if self.base.confirm_demolish == Some(id) {
                    if ui
                        .button(
                            RichText::new("Confirm demolish")
                                .color(Color32::from_rgb(255, 110, 100)),
                        )
                        .clicked()
                    {
                        self.act("Demolish", Request::Demolish { building: id });
                        self.base.confirm_demolish = None;
                        self.base.selected = None;
                    }
                    if ui.button("No").clicked() {
                        self.base.confirm_demolish = None;
                    }
                } else if ui.button("Demolish").clicked() {
                    self.base.confirm_demolish = Some(id);
                }
            }
        });
    }

    pub fn queue_title(&self, p: &PlayerView, q: &QueueItem) -> String {
        let content = self.content;
        match &q.kind {
            QueueKind::Build { building, level } => {
                let name = p
                    .layout
                    .get(*building)
                    .and_then(|b| content.building(&b.def))
                    .map(|d| d.name.clone())
                    .unwrap_or_else(|| "Building".into());
                if *level <= 1 {
                    format!("Construct {name}")
                } else {
                    format!("Upgrade {name} to L{level}")
                }
            }
            QueueKind::Train { unit, count } => format!(
                "Train {count}x {}",
                content.unit(unit).map(|u| u.name.as_str()).unwrap_or(unit)
            ),
            QueueKind::Research { unit, level } => format!(
                "Research {} L{level}",
                content.unit(unit).map(|u| u.name.as_str()).unwrap_or(unit)
            ),
        }
    }

    pub fn ui_queue(&mut self, ui: &mut egui::Ui, p: &PlayerView) {
        ui.heading("Queue");
        if p.queues.is_empty() {
            ui.label(RichText::new("Nothing in progress.").color(Color32::GRAY));
        }
        let now = self.server_now_f();
        let spp = self.content.balance.secs_per_shard;
        for q in &p.queues {
            egui::Frame::group(ui.style()).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(self.queue_title(p, q)).strong());
                let total = (q.finish_at - q.started_at).max(1) as f64;
                let remaining = (q.finish_at as f64 - now).max(0.0);
                ui.add(
                    egui::ProgressBar::new((1.0 - remaining / total) as f32)
                        .corner_radius(3.0)
                        .text(fmt_duration(remaining.ceil() as i64)),
                );
                ui.horizontal(|ui| {
                    let cost = shards_to_skip(remaining.ceil() as u64, spp);
                    if ui
                        .add_enabled(
                            p.shards >= cost,
                            egui::Button::new(format!("Speed up ({cost} shards)")),
                        )
                        .clicked()
                    {
                        self.act("Speed up", Request::SpeedUp { item: q.id });
                    }
                    if ui.button("Cancel").clicked() {
                        self.act("Cancel", Request::Cancel { item: q.id });
                    }
                });
            });
        }
    }
}

fn stats_grid(
    ui: &mut egui::Ui,
    def: &BuildingDef,
    level: u8,
    prev: Option<&openspace_data::BuildingStats>,
) {
    let st = def.stats(level);
    let delta = |cur: u64, old: Option<u64>| -> String {
        match old {
            Some(o) if cur > o => format!("{cur}  (+{})", cur - o),
            _ => cur.to_string(),
        }
    };
    egui::Grid::new(format!("stats{level}{}", def.id))
        .num_columns(2)
        .show(ui, |ui| {
            ui.label("Hit points");
            ui.label(delta(st.hp as u64, prev.map(|p| p.hp as u64)));
            ui.end_row();
            if st.production_per_hour > 0 {
                ui.label("Production / h");
                ui.label(delta(
                    st.production_per_hour,
                    prev.map(|p| p.production_per_hour),
                ));
                ui.end_row();
            }
            if st.capacity > 0 {
                ui.label(match def.kind {
                    BuildingKind::Factory(_) => "Army housing",
                    BuildingKind::Comms => "Reinforcements",
                    _ => "Capacity",
                });
                ui.label(delta(st.capacity, prev.map(|p| p.capacity)));
                ui.end_row();
            }
            if let Some(w) = st.weapon {
                ui.label("Damage / shot");
                ui.label(delta(
                    w.damage as u64,
                    prev.and_then(|p| p.weapon).map(|w| w.damage as u64),
                ));
                ui.end_row();
                ui.label("Range");
                ui.label(format!("{:.1} tiles", w.range as f32 / 1000.0));
                ui.end_row();
                ui.label("Targets");
                ui.label(format!(
                    "{:?}{}",
                    w.hits,
                    if w.splash > 0 {
                        format!(", splash {:.1}", w.splash as f32 / 1000.0)
                    } else {
                        String::new()
                    }
                ));
                ui.end_row();
            }
            if st.shield_pct > 0 {
                ui.label("Damage reduction");
                ui.label(format!(
                    "{}% within {:.1} tiles",
                    st.shield_pct,
                    st.shield_radius as f32 / 1000.0
                ));
                ui.end_row();
            }
        });
}
