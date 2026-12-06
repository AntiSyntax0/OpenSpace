//! Army tab: factory (training), lab (research), units at home and garrison.

use super::frame::cost_label;
use super::game::*;
use super::textures::Textures;
use super::world::tint_color;
use crate::econ::fmt_duration;
use crate::sprites::{self, Tint};
use bevy_egui::egui::{self, Color32, RichText};
use openspace_proto::*;
use openspace_sim::econ::{base_stats, scaled_secs};
use std::rc::Rc;

impl Game {
    pub fn housing_used(&self, p: &PlayerView) -> u32 {
        let content = self.content;
        let h = |u: &str| content.unit(u).map(|d| d.housing).unwrap_or(1);
        let home: u32 = p.army.iter().map(|e| e.count * h(&e.unit)).sum();
        let queued: u32 = p
            .queues
            .iter()
            .map(|q| match &q.kind {
                QueueKind::Train { unit, count } => count * h(unit),
                _ => 0,
            })
            .sum();
        home + queued
    }

    pub fn ui_army_tab(&mut self, root: &mut egui::Ui, p: &PlayerView, tex: &Rc<Textures>) {
        let content = self.content;
        let stats = base_stats(content, &p.layout);
        let have = self.current_resources();
        let ts = self.time_scale();
        let used = self.housing_used(p);
        egui::Panel::right("army_queue")
            .default_size(290.0)
            .show(root, |ui| {
                egui::ScrollArea::vertical().show(ui, |ui| {
                    ui.heading("At home");
                    ui.label(format!("Housing {used} / {}", p.army_capacity));
                    ui.add(egui::ProgressBar::new(
                        used as f32 / p.army_capacity.max(1) as f32,
                    ));
                    if p.army.is_empty() {
                        ui.label(RichText::new("No units trained yet.").color(Color32::GRAY));
                    }
                    for e in &p.army {
                        unit_row(ui, tex, content, &e.unit, e.level, e.count, Tint::Player);
                    }
                    ui.separator();
                    ui.heading("Garrison");
                    ui.label(
                        RichText::new("Allied reinforcements in your Comms Array.")
                            .small()
                            .color(Color32::GRAY),
                    );
                    if p.garrison.is_empty() {
                        ui.label(RichText::new("None.").color(Color32::GRAY));
                    }
                    for e in &p.garrison {
                        unit_row(ui, tex, content, &e.unit, e.level, e.count, Tint::Npc);
                    }
                    ui.separator();
                    self.ui_queue(ui, p);
                });
            });
        egui::CentralPanel::default().show(root, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.heading("Factory - train units");
                if stats.army_capacity() == 0 {
                    ui.label(
                        RichText::new("Build an Assault Foundry or Skyport to train units.")
                            .color(Color32::from_rgb(250, 190, 90)),
                    );
                }
                for def in &content.units {
                    let lvl = self.unit_level(&def.id);
                    let st = def.stats(lvl);
                    let locked_by_factory = stats.factory_level(def.domain) < def.factory_required;
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            if let Some(t) = tex.get(&sprites::unit_key(&def.id, Tint::Player)) {
                                ui.image((t.handle.id(), t.size * 1.2));
                            }
                            ui.vertical(|ui| {
                                ui.label(
                                    RichText::new(format!("{}  (level {lvl})", def.name)).strong(),
                                );
                                ui.label(
                                    RichText::new(&def.description)
                                        .small()
                                        .color(Color32::from_rgb(150, 165, 190)),
                                );
                                ui.horizontal(|ui| {
                                    cost_label(ui, Some(tex), &st.train_cost, have.as_ref());
                                    ui.label(format!(
                                        "| {} each | housing {} | {:?} {:?}",
                                        fmt_duration(scaled_secs(st.train_secs, ts) as i64),
                                        def.housing,
                                        def.domain,
                                        def.class
                                    ));
                                });
                                ui.label(
                                    RichText::new(format!(
                                        "HP {}  dmg {}  range {:.1}",
                                        st.hp,
                                        st.weapon.damage,
                                        st.weapon.range as f32 / 1000.0
                                    ))
                                    .small(),
                                );
                            });
                        });
                        if locked_by_factory {
                            ui.label(
                                RichText::new(format!(
                                    "Requires {:?} factory level {}",
                                    def.domain, def.factory_required
                                ))
                                .color(Color32::from_rgb(255, 130, 100)),
                            );
                        } else {
                            let free = p.army_capacity.saturating_sub(used) / def.housing.max(1);
                            let n = self.army.counts.entry(def.id.clone()).or_insert(1);
                            *n = (*n).clamp(1, free.max(1));
                            let count = *n;
                            ui.horizontal(|ui| {
                                ui.add(
                                    egui::DragValue::new(
                                        self.army.counts.get_mut(&def.id).unwrap(),
                                    )
                                    .range(1..=free.max(1))
                                    .speed(0.2)
                                    .prefix("x "),
                                );
                                let total = st.train_cost.mul(count as u64);
                                let afford = have.is_none_or(|h| h.covers(&total));
                                if ui
                                    .add_enabled(
                                        free >= count && free > 0 && afford,
                                        egui::Button::new(format!("Train {count}")),
                                    )
                                    .clicked()
                                {
                                    self.act(
                                        "Train",
                                        Request::Train {
                                            unit: def.id.clone(),
                                            count,
                                        },
                                    );
                                }
                                if free == 0 {
                                    ui.label(
                                        RichText::new("Housing full")
                                            .color(Color32::from_rgb(250, 190, 90)),
                                    );
                                }
                            });
                        }
                    });
                }
                ui.add_space(12.0);
                ui.heading("Research lab");
                if stats.lab_level == 0 {
                    ui.label(
                        RichText::new("Build a Research Lab to upgrade your units.")
                            .color(Color32::from_rgb(250, 190, 90)),
                    );
                }
                for def in &content.units {
                    let lvl = self.unit_level(&def.id);
                    let researching = p.queues.iter().any(
                        |q| matches!(&q.kind, QueueKind::Research { unit, .. } if *unit == def.id),
                    );
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&def.name).strong());
                            ui.label(format!("level {lvl} / {}", def.max_level));
                        });
                        if lvl >= def.max_level {
                            ui.label(
                                RichText::new("Fully researched")
                                    .color(Color32::from_rgb(120, 220, 140)),
                            );
                            return;
                        }
                        let next = def.stats(lvl + 1);
                        let cur = def.stats(lvl);
                        ui.label(
                            RichText::new(format!(
                                "Next: HP {} -> {}   damage {} -> {}",
                                cur.hp, next.hp, cur.weapon.damage, next.weapon.damage
                            ))
                            .small(),
                        );
                        ui.horizontal(|ui| {
                            cost_label(ui, Some(tex), &next.research_cost, have.as_ref());
                            ui.label(format!(
                                "| {}",
                                fmt_duration(scaled_secs(next.research_secs, ts) as i64)
                            ));
                        });
                        let lab_ok = stats.lab_level >= next.lab_required;
                        if !lab_ok {
                            ui.label(
                                RichText::new(format!(
                                    "Requires Research Lab level {}",
                                    next.lab_required
                                ))
                                .color(Color32::from_rgb(255, 130, 100)),
                            );
                        }
                        let afford = have.is_none_or(|h| h.covers(&next.research_cost));
                        if ui
                            .add_enabled(
                                lab_ok && !researching && afford,
                                egui::Button::new(if researching {
                                    "Researching..."
                                } else {
                                    "Research"
                                }),
                            )
                            .clicked()
                        {
                            self.act(
                                "Research",
                                Request::Research {
                                    unit: def.id.clone(),
                                },
                            );
                        }
                    });
                }
            });
        });
    }
}

fn unit_row(
    ui: &mut egui::Ui,
    tex: &Textures,
    content: &openspace_data::Content,
    unit: &str,
    level: u8,
    count: u32,
    tint: Tint,
) {
    ui.horizontal(|ui| {
        if let Some(t) = tex.get(&sprites::unit_key(unit, tint)) {
            ui.image((t.handle.id(), t.size));
        }
        ui.label(
            RichText::new(format!("{}x", count))
                .strong()
                .color(tint_color(tint)),
        );
        ui.label(format!(
            "{} (L{level})",
            content.unit(unit).map(|u| u.name.as_str()).unwrap_or(unit)
        ));
    });
}
