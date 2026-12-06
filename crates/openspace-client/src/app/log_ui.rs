//! Battle log and replay launcher.

use super::frame::cost_label;
use super::game::*;
use crate::econ::fmt_duration;
use bevy_egui::egui::{self, Color32, RichText};
use openspace_proto::*;

impl Game {
    pub fn ui_log_tab(&mut self, root: &mut egui::Ui) {
        if !self.log.requested {
            self.log.requested = true;
            self.request(Request::ListBattles, Tag::Battles);
        }
        let Some(tex) = self.textures.clone() else {
            return;
        };
        let now = self.server_now();
        egui::CentralPanel::default().show(root, |ui| {
            ui.horizontal(|ui| {
                ui.heading("Battle log");
                ui.checkbox(&mut self.log.show_incoming, "Incoming");
                ui.checkbox(&mut self.log.show_outgoing, "Outgoing");
                if ui.button("Refresh").clicked() {
                    self.log.requested = false;
                }
            });
            ui.separator();
            if self.log.battles.is_empty() {
                ui.label(
                    RichText::new("No battles yet. Scout the sector map and attack someone!")
                        .color(Color32::GRAY),
                );
            }
            let rows: Vec<BattleSummary> = self
                .log
                .battles
                .iter()
                .filter(|b| {
                    if b.outgoing {
                        self.log.show_outgoing
                    } else {
                        self.log.show_incoming
                    }
                })
                .cloned()
                .collect();
            egui::ScrollArea::vertical().show(ui, |ui| {
                for b in rows {
                    egui::Frame::group(ui.style()).show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            let (label, col) = if b.outgoing {
                                ("OUTGOING", Color32::from_rgb(110, 205, 255))
                            } else {
                                ("INCOMING", Color32::from_rgb(255, 150, 90))
                            };
                            ui.label(RichText::new(label).small().strong().color(col));
                            ui.label(
                                RichText::new(format!("{} vs {}", b.attacker, b.defender)).strong(),
                            );
                            ui.label(
                                RichText::new(star_text(b.stars))
                                    .color(Color32::from_rgb(255, 215, 80)),
                            );
                            ui.label(format!("{}% destroyed", b.destruction_pct));
                            ui.label(
                                RichText::new(format!("{} ago", fmt_duration(now - b.at)))
                                    .small()
                                    .color(Color32::GRAY),
                            );
                        });
                        ui.horizontal(|ui| {
                            ui.label("Loot:");
                            cost_label(ui, Some(&tex), &b.loot, None);
                            if ui.button("Watch replay").clicked() {
                                self.request(Request::GetReplay { battle: b.battle }, Tag::Replay);
                            }
                        });
                    });
                }
            });
        });
    }
}
