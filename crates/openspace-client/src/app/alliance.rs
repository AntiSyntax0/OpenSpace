//! Alliance panel: browse, create, join, manage members, reinforce.

use super::game::*;
use bevy_egui::egui::{self, Color32, RichText};
use openspace_proto::*;

fn rank_name(r: AllianceRank) -> &'static str {
    match r {
        AllianceRank::Member => "Member",
        AllianceRank::Officer => "Officer",
        AllianceRank::Leader => "Leader",
    }
}

impl Game {
    pub fn ui_alliance_tab(&mut self, root: &mut egui::Ui, p: &PlayerView) {
        let my_alliance = p.alliance.clone();
        if !self.ally.requested {
            self.ally.requested = true;
            match &my_alliance {
                Some(a) => {
                    self.ally.view = None;
                    self.request(Request::GetAlliance { alliance: a.id }, Tag::Alliance);
                }
                None => {
                    self.ally.view = None;
                    self.request(Request::ListAlliances, Tag::Alliances);
                }
            }
        }
        // Membership changed through a push: reload.
        let viewing = self.ally.view.as_ref().map(|v| v.summary.id);
        if viewing != my_alliance.as_ref().map(|a| a.id) && viewing.is_some() {
            self.ally.requested = false;
        }
        egui::CentralPanel::default().show(root, |ui| match my_alliance {
            Some(a) => self.ui_my_alliance(ui, p, a),
            None => self.ui_alliance_browser(ui),
        });
    }

    fn ui_alliance_browser(&mut self, ui: &mut egui::Ui) {
        let cost = self.content.balance.alliance_cost;
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.horizontal(|ui| {
                ui.heading("Alliances");
                if ui.small_button("Refresh").clicked() {
                    self.ally.requested = false;
                }
            });
            ui.add(
                egui::TextEdit::singleline(&mut self.ally.search)
                    .hint_text("Search by name or tag"),
            );
            let q = self.ally.search.to_lowercase();
            egui::ScrollArea::vertical()
                .id_salt("alist")
                .show(ui, |ui| {
                    for a in self.ally.list.clone() {
                        if !q.is_empty()
                            && !a.name.to_lowercase().contains(&q)
                            && !a.tag.to_lowercase().contains(&q)
                        {
                            continue;
                        }
                        egui::Frame::group(ui.style()).show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(format!("[{}]", a.tag))
                                        .color(Color32::from_rgb(255, 215, 110)),
                                );
                                ui.label(RichText::new(&a.name).strong());
                                if a.is_npc {
                                    ui.label(
                                        RichText::new(" NPC ")
                                            .small()
                                            .background_color(Color32::from_rgb(110, 60, 170))
                                            .color(Color32::WHITE),
                                    );
                                }
                            });
                            ui.label(format!("{} members | score {}", a.members, a.score));
                            if ui.button("Join").clicked() {
                                self.act("Join alliance", Request::JoinAlliance { alliance: a.id });
                                self.ally.requested = false;
                            }
                        });
                    }
                });
            let ui = &mut cols[1];
            ui.heading("Found an alliance");
            ui.label(format!(
                "Cost: {} ferrite, {} helium-3, {} plasma",
                cost.ferrite, cost.helium3, cost.plasma
            ));
            ui.add(egui::TextEdit::singleline(&mut self.ally.new_name).hint_text("Name"));
            ui.add(
                egui::TextEdit::singleline(&mut self.ally.new_tag)
                    .hint_text("Tag (2-4 letters)")
                    .char_limit(5),
            );
            ui.add(
                egui::TextEdit::multiline(&mut self.ally.new_desc)
                    .hint_text("Description")
                    .desired_rows(3),
            );
            let ok = openspace_proto::valid_name(&self.ally.new_name, 3, 24)
                && openspace_proto::valid_name(&self.ally.new_tag, 2, 5);
            if ui
                .add_enabled(ok, egui::Button::new("Create alliance"))
                .clicked()
            {
                let req = Request::CreateAlliance {
                    name: self.ally.new_name.clone(),
                    tag: self.ally.new_tag.clone(),
                    description: self.ally.new_desc.clone(),
                };
                self.act("Create alliance", req);
                self.ally.requested = false;
            }
        });
    }

    fn ui_my_alliance(&mut self, ui: &mut egui::Ui, p: &PlayerView, badge: AllianceBadge) {
        let Some(v) = self.ally.view.clone() else {
            ui.label("Loading alliance...");
            return;
        };
        ui.horizontal(|ui| {
            ui.heading(format!("[{}] {}", v.summary.tag, v.summary.name));
            ui.label(format!(
                "{} members | score {}",
                v.summary.members, v.summary.score
            ));
            if ui.button("Leave alliance").clicked() {
                self.act("Leave alliance", Request::LeaveAlliance);
                self.ally.requested = false;
                self.ally.view = None;
            }
            if ui.small_button("Refresh").clicked() {
                self.ally.requested = false;
            }
        });
        if !v.description.is_empty() {
            ui.label(RichText::new(&v.description).italics());
        }
        ui.separator();
        let my_rank = badge.rank;
        ui.columns(2, |cols| {
            let ui = &mut cols[0];
            ui.label(RichText::new("Members").strong());
            egui::ScrollArea::vertical()
                .id_salt("members")
                .show(ui, |ui| {
                    for m in &v.members {
                        let me = m.player == p.id;
                        ui.horizontal(|ui| {
                            ui.label(RichText::new(&m.name).strong().color(if me {
                                Color32::from_rgb(120, 230, 140)
                            } else {
                                Color32::from_rgb(205, 218, 235)
                            }));
                            if m.is_npc {
                                ui.label(
                                    RichText::new(" NPC ")
                                        .small()
                                        .background_color(Color32::from_rgb(110, 60, 170))
                                        .color(Color32::WHITE),
                                );
                            }
                            ui.label(
                                RichText::new(format!("L{}  {}", m.level, rank_name(m.rank)))
                                    .small()
                                    .color(Color32::GRAY),
                            );
                            if !me && my_rank > m.rank {
                                if my_rank == AllianceRank::Leader {
                                    let (label, new) = if m.rank == AllianceRank::Member {
                                        ("Promote", AllianceRank::Officer)
                                    } else {
                                        ("Demote", AllianceRank::Member)
                                    };
                                    if ui.small_button(label).clicked() {
                                        self.act(
                                            "Set rank",
                                            Request::SetRank {
                                                player: m.player,
                                                rank: new,
                                            },
                                        );
                                        self.ally.requested = false;
                                    }
                                }
                                if my_rank >= AllianceRank::Officer
                                    && ui.small_button("Kick").clicked()
                                {
                                    self.act("Kick", Request::KickMember { player: m.player });
                                    self.ally.requested = false;
                                }
                            }
                            if !me && !m.is_npc && ui.small_button("Reinforce...").clicked() {
                                self.ally.reinforce_target = Some(m.player);
                            }
                        });
                    }
                });
            let ui = &mut cols[1];
            ui.label(RichText::new("Reinforce an ally").strong());
            ui.label(
                RichText::new("Station units in an ally's Comms Array to help defend them.")
                    .small()
                    .color(Color32::GRAY),
            );
            let target_name = self
                .ally
                .reinforce_target
                .and_then(|t| v.members.iter().find(|m| m.player == t))
                .map(|m| m.name.clone());
            ui.label(format!(
                "Ally: {}",
                target_name
                    .clone()
                    .unwrap_or_else(|| "(pick one with Reinforce...)".into())
            ));
            let units: Vec<&openspace_sim::ArmyEntry> =
                p.army.iter().filter(|e| e.count > 0).collect();
            if self.ally.reinforce_unit.is_empty()
                || !units.iter().any(|e| e.unit == self.ally.reinforce_unit)
            {
                self.ally.reinforce_unit =
                    units.first().map(|e| e.unit.clone()).unwrap_or_default();
            }
            egui::ComboBox::from_id_salt("rf_unit")
                .selected_text(
                    self.content
                        .unit(&self.ally.reinforce_unit)
                        .map(|u| u.name.clone())
                        .unwrap_or_else(|| "no units".into()),
                )
                .show_ui(ui, |ui| {
                    for e in &units {
                        let name = self
                            .content
                            .unit(&e.unit)
                            .map(|u| u.name.as_str())
                            .unwrap_or(&e.unit);
                        ui.selectable_value(
                            &mut self.ally.reinforce_unit,
                            e.unit.clone(),
                            format!("{name} (x{})", e.count),
                        );
                    }
                });
            let max = units
                .iter()
                .find(|e| e.unit == self.ally.reinforce_unit)
                .map(|e| e.count)
                .unwrap_or(1);
            self.ally.reinforce_count = self.ally.reinforce_count.clamp(1, max.max(1));
            ui.add(
                egui::DragValue::new(&mut self.ally.reinforce_count)
                    .range(1..=max.max(1))
                    .prefix("x "),
            );
            if ui
                .add_enabled(
                    target_name.is_some() && !units.is_empty(),
                    egui::Button::new("Send reinforcements"),
                )
                .clicked()
            {
                if let Some(t) = self.ally.reinforce_target {
                    let req = Request::Reinforce {
                        player: t,
                        unit: self.ally.reinforce_unit.clone(),
                        count: self.ally.reinforce_count,
                    };
                    self.act("Reinforce", req);
                }
            }
        });
    }
}
