//! Sector map: slot grid, sector list, scouting and attack launch.

use super::game::*;
use super::textures::Textures;
use super::world::*;
use crate::econ::fmt_duration;
use crate::iso::Camera;
use crate::sprites::Tint;
use bevy_egui::egui::{self, Color32, RichText};
use openspace_data::BASE_SIZE;
use openspace_proto::*;
use std::rc::Rc;

pub fn kind_label(k: BaseKind) -> (String, Color32) {
    match k {
        BaseKind::Player => ("Player".into(), Color32::from_rgb(110, 205, 255)),
        BaseKind::NpcCommander => ("NPC Commander".into(), Color32::from_rgb(190, 130, 255)),
        BaseKind::Outpost { tier } => (
            format!("Outpost tier {tier}"),
            Color32::from_rgb(255, 170, 90),
        ),
    }
}

impl Game {
    pub fn ui_map_tab(&mut self, root: &mut egui::Ui, p: &PlayerView, tex: &Rc<Textures>) {
        if !self.map.requested {
            self.map.requested = true;
            self.request(Request::ListSectors, Tag::Sectors);
            self.request(Request::GetSector { sector: p.sector }, Tag::Sector);
        }
        let now = self.server_now();
        egui::Panel::left("sectors")
            .default_size(230.0)
            .show(root, |ui| {
                ui.horizontal(|ui| {
                    ui.heading("Sectors");
                    if ui.small_button("Refresh").clicked() {
                        self.map.requested = false;
                    }
                });
                let reloc = self.content.balance.relocate_cost;
                egui::ScrollArea::vertical().show(ui, |ui| {
                    for s in self.map.sectors.clone() {
                        let here = s.id == p.sector;
                        let viewing = self.map.sector.as_ref().is_some_and(|v| v.id == s.id);
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            if ui
                                .selectable_label(viewing, RichText::new(&s.name).strong())
                                .clicked()
                            {
                                self.request(Request::GetSector { sector: s.id }, Tag::Sector);
                            }
                            ui.label(
                                RichText::new(format!(
                                    "{} players, {} NPC, {} outposts, {} free",
                                    s.players, s.npcs, s.outposts, s.free_slots
                                ))
                                .small(),
                            );
                            if here {
                                ui.label(
                                    RichText::new("Your sector")
                                        .small()
                                        .color(Color32::from_rgb(110, 205, 255)),
                                );
                            } else if ui
                                .add_enabled(
                                    s.free_slots > 0,
                                    egui::Button::new("Relocate here").small(),
                                )
                                .on_hover_text(format!(
                                    "Costs {} ferrite, {} helium-3, {} plasma",
                                    reloc.ferrite, reloc.helium3, reloc.plasma
                                ))
                                .clicked()
                            {
                                self.act("Relocate", Request::Relocate { sector: s.id });
                                self.map.requested = false;
                            }
                        });
                    }
                });
            });
        egui::CentralPanel::default().show(root, |ui| {
            let Some(sec) = self.map.sector.clone() else {
                ui.label("Loading sector...");
                return;
            };
            ui.heading(&sec.name);
            egui::ScrollArea::vertical().show(ui, |ui| {
                let cols = ((ui.available_width() / 235.0) as usize).max(1);
                egui::Grid::new("slots")
                    .num_columns(cols)
                    .spacing([8.0, 8.0])
                    .show(ui, |ui| {
                        for (i, slot) in sec.slots.iter().enumerate() {
                            egui::Frame::group(ui.style()).show(ui, |ui| {
                                ui.vertical(|ui| {
                                    ui.set_width(215.0);
                                    ui.set_min_height(120.0);
                                    ui.label(
                                        RichText::new(format!("Slot {}", slot.slot))
                                            .small()
                                            .color(Color32::GRAY),
                                    );
                                    match &slot.base {
                                        None => {
                                            ui.label(RichText::new("Empty").color(Color32::GRAY));
                                        }
                                        Some(b) => {
                                            let mine = b.base == p.base_id;
                                            let (kl, kc) = kind_label(b.kind);
                                            ui.horizontal_wrapped(|ui| {
                                                if matches!(b.kind, BaseKind::NpcCommander) {
                                                    ui.label(
                                                        RichText::new(" NPC ")
                                                            .background_color(Color32::from_rgb(
                                                                110, 60, 170,
                                                            ))
                                                            .color(Color32::WHITE)
                                                            .small(),
                                                    );
                                                }
                                                ui.label(RichText::new(&b.name).strong());
                                                if let Some(t) = &b.alliance_tag {
                                                    ui.label(
                                                        RichText::new(format!("[{t}]")).color(
                                                            Color32::from_rgb(255, 215, 110),
                                                        ),
                                                    );
                                                }
                                            });
                                            ui.label(RichText::new(kl).color(kc));
                                            ui.label(format!("Level {}", b.level));
                                            if b.shield_until > now {
                                                ui.label(
                                                    RichText::new(format!(
                                                        "Shielded {}",
                                                        fmt_duration(b.shield_until - now)
                                                    ))
                                                    .color(Color32::from_rgb(110, 210, 255)),
                                                );
                                            } else if mine {
                                                ui.label(
                                                    RichText::new("Your base")
                                                        .color(Color32::from_rgb(110, 205, 255)),
                                                );
                                            } else if b.attackable {
                                                ui.label(
                                                    RichText::new("Attackable")
                                                        .color(Color32::from_rgb(120, 230, 140)),
                                                );
                                            } else {
                                                ui.label(
                                                    RichText::new("Out of range")
                                                        .color(Color32::GRAY),
                                                );
                                            }
                                            if !mine {
                                                ui.horizontal(|ui| {
                                                    if ui.button("Scout").clicked() {
                                                        self.map.scout = None;
                                                        self.request(
                                                            Request::Scout { base: b.base },
                                                            Tag::Scout,
                                                        );
                                                    }
                                                    if ui
                                                        .add_enabled(
                                                            b.attackable,
                                                            egui::Button::new("Attack"),
                                                        )
                                                        .clicked()
                                                    {
                                                        self.attack(b.base);
                                                    }
                                                });
                                            }
                                        }
                                    }
                                })
                            });
                            if (i + 1) % cols == 0 {
                                ui.end_row();
                            }
                        }
                    });
            });
        });
        self.ui_scout_window(root.ctx(), p, tex);
    }

    pub fn attack(&mut self, base: BaseId) {
        let has_army = self
            .player
            .as_ref()
            .is_some_and(|p| p.army.iter().any(|e| e.count > 0));
        if !has_army {
            self.toast(
                ToastKind::Warn,
                "Train some units first - your army is empty.",
            );
            return;
        }
        self.map.scout = None;
        self.request(Request::StartAttack { base }, Tag::Attack);
    }

    fn ui_scout_window(&mut self, ctx: &egui::Context, _p: &PlayerView, tex: &Rc<Textures>) {
        let Some(sc) = self.map.scout.clone() else {
            return;
        };
        let mut open = true;
        let content = self.content;
        egui::Window::new(format!("Scout report: {}", sc.summary.name))
            .open(&mut open)
            .default_size([520.0, 520.0])
            .collapsible(false)
            .show(ctx, |ui| {
                let (kl, kc) = kind_label(sc.summary.kind);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(kl).color(kc));
                    ui.label(format!("Level {}", sc.summary.level));
                    if let Some(t) = &sc.summary.alliance_tag {
                        ui.label(format!("[{t}]"));
                    }
                });
                ui.horizontal(|ui| {
                    ui.label("Lootable:");
                    super::frame::cost_label(ui, Some(tex), &sc.lootable, None);
                    ui.label(format!("| garrison: {} units", sc.garrison_size));
                });
                let size = egui::vec2(ui.available_width(), 360.0);
                let (rect, _) = ui.allocate_exact_size(size, egui::Sense::hover());
                let painter = ui.painter_at(rect);
                painter.rect_filled(rect, 4.0, Color32::from_rgb(5, 7, 15));
                let mut cam = Camera::centered_on_base(BASE_SIZE as f32);
                cam.zoom = (rect.height() / (BASE_SIZE as f32 * 32.0 + 40.0))
                    .min(rect.width() / (BASE_SIZE as f32 * 64.0 + 40.0))
                    .max(0.2);
                let view = View {
                    painter: &painter,
                    centre: rect.center(),
                    cam,
                    tex,
                };
                view.ground(BASE_SIZE);
                let tint = if matches!(sc.summary.kind, BaseKind::Player) {
                    Tint::Enemy
                } else {
                    Tint::Npc
                };
                let masks = wall_masks(content, &sc.layout.buildings);
                let mut order: Vec<_> = sc.layout.buildings.iter().collect();
                order.sort_by(|a, b| depth_of(b, content).total_cmp(&depth_of(a, content)));
                for b in order {
                    draw_building(&view, content, b, tint, &masks, None, false, false);
                }
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(sc.summary.attackable, egui::Button::new("Attack"))
                        .clicked()
                    {
                        self.attack(sc.summary.base);
                    }
                    if ui.button("Close").clicked() {
                        self.map.scout = None;
                    }
                });
            });
        if !open {
            self.map.scout = None;
        }
    }
}
