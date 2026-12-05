//! Friends activity from already-retained presence and visible voice rosters.
use crate::{
	MessagingUi, design,
	icons::{self, Icon},
	profiles,
};
use client_core::{State, voice::RosterEntry};
use egui::{RichText, pos2, vec2};
use model::{Channel, Guild, RichActivity, User};

const MAX_CARDS: usize = 12;
const MAX_VOICE_CARDS: usize = 6;
const FACES: usize = 3;

struct VoiceGroup<'a> {
	channel: &'a Channel,
	guild: &'a Guild,
	friend: &'a User,
	faces: [Option<&'a RosterEntry>; FACES],
	count: usize,
	streaming: bool,
}

fn voice_groups(state: &State) -> [Option<VoiceGroup<'_>>; MAX_VOICE_CARDS] {
	let mut groups: [Option<VoiceGroup<'_>>; MAX_VOICE_CARDS] =
		std::array::from_fn(|_| None);
	if !state.gateway_connected {
		return groups;
	}
	let mut len = 0;
	for entry in &state.voice.roster {
		let Some(friend) = state.friend(entry.participant.user) else {
			continue;
		};
		if groups[..len]
			.iter()
			.flatten()
			.any(|group| group.channel.id == entry.channel)
			|| !state.can_view(entry.channel)
		{
			continue;
		}
		let Some((channel, guild)) = state.channel(entry.channel).zip(state.guild(entry.guild))
		else {
			continue;
		};
		if channel.guild != Some(guild.id) || !matches!(channel.kind, 2 | 13) {
			continue;
		}
		let mut faces = [None; FACES];
		faces[0] = Some(entry);
		groups[len] = Some(VoiceGroup {
			channel,
			guild,
			friend,
			faces,
			count: 1,
			streaming: entry.participant.streaming,
		});
		len += 1;
		if len == MAX_VOICE_CARDS {
			break;
		}
	}
	for entry in &state.voice.roster {
		if let Some(group) = groups[..len]
			.iter_mut()
			.flatten()
			.find(|group| group.channel.id == entry.channel && group.guild.id == entry.guild)
			&& group.friend.id != entry.participant.user
		{
			if let Some(slot) = group.faces.get_mut(group.count) {
				*slot = Some(entry);
			}
			group.count += 1;
			group.streaming |= entry.participant.streaming;
		}
	}
	groups
}

fn card(ui: &mut egui::Ui, draw: impl FnOnce(&mut egui::Ui)) {
	let colors = design::palette(ui);
	egui::Frame::new()
		.fill(colors.raised)
		.stroke(egui::Stroke::new(1.0, colors.border))
		.corner_radius(10)
		.inner_margin(10)
		.show(ui, |ui| {
			ui.set_width(ui.available_width());
			draw(ui);
		});
}

fn label(ui: &mut egui::Ui, text: &str, size: f32, prominent: bool) {
	let colors = design::palette(ui);
	let text = if prominent {
		design::semibold(ui, text, size).color(colors.text_strong)
	} else {
		RichText::new(text).size(size).color(colors.muted)
	};
	ui.add(egui::Label::new(text).truncate().selectable(false));
}

impl MessagingUi {
	pub(super) fn active_now(&mut self, ui: &mut egui::Ui, state: &State) {
		let language = self.language;
		label(ui, &language.text("friends-active-now"), 17.0, true);
		ui.add_space(6.0);
		let groups = voice_groups(state);
		let mut count = 0;
		self.scroll
			.attach(
				ui,
				"friends-active-now-cards",
				egui::ScrollArea::vertical().auto_shrink([false, false]),
			)
			.show(ui, |ui| {
				for group in groups.into_iter().flatten() {
					ui.push_id(("voice", group.channel.id), |ui| {
						self.active_voice_card(ui, state, &group);
					});
					count += 1;
				}
				if state.gateway_connected {
					for presence in &state.direct_presences {
						if !matches!(presence.status.as_deref(), Some("online" | "idle" | "dnd")) {
							continue;
						}
						let Some(friend) = state.friend(presence.user) else {
							continue;
						};
						let activity = presence
							.activities
							.iter()
							.find(|activity| activity.kind == 1)
							.or_else(|| {
								presence.activities.iter().find(|activity| matches!(activity.kind, 0 | 2 | 5))
							});
						if let Some(activity) = activity {
							ui.push_id(("activity", friend.id), |ui| {
								self.active_friend_card(ui, state, friend, activity);
							});
							count += 1;
							if count == MAX_CARDS {
								break;
							}
						}
					}
				}
				if count == 0 {
					ui.add(egui::Label::new(
						RichText::new(language.text("friends-active-now-empty"))
							.size(13.0)
							.color(design::palette(ui).muted),
					).wrap());
				}
			});
	}

	fn active_friend_card(
		&mut self,
		ui: &mut egui::Ui,
		state: &State,
		friend: &User,
		activity: &RichActivity,
	) {
		card(ui, |ui| {
			ui.horizontal(|ui| {
				self.avatars.show_plain(ui, friend, 32.0, state.demo);
				ui.vertical(|ui| {
					ui.horizontal(|ui| {
						if activity.kind == 1 {
							ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
								crate::voice::live_badge(ui);
								label(ui, state.user_display_name(friend), 14.0, true);
							});
						} else {
							label(ui, state.user_display_name(friend), 14.0, true);
						}
					});
					ui.horizontal(|ui| profiles::activity_line(ui, activity, 12.0));
				});
			});
		});
	}

	fn active_voice_card(&mut self, ui: &mut egui::Ui, state: &State, group: &VoiceGroup<'_>) {
		card(ui, |ui| {
			ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
				if group.streaming {
					crate::voice::live_badge(ui);
				}
				ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
					icons::inline(ui, Icon::Speaker, 18.0, design::palette(ui).muted);
					ui.vertical(|ui| {
						label(ui, &group.channel.name, 14.0, true);
						label(ui, &group.guild.name, 12.0, false);
					});
				});
			});
			ui.add_space(3.0);
			ui.horizontal(|ui| {
				let face_count = group.count.min(FACES);
				let (stack, _) = ui.allocate_exact_size(
					vec2(24.0 + 18.0 * (face_count - 1) as f32, 26.0),
					egui::Sense::hover(),
				);
				let colors = design::palette(ui);
				for (index, entry) in group.faces.iter().flatten().enumerate() {
					let center = pos2(stack.left() + 12.0 + index as f32 * 18.0, stack.center().y);
					ui.painter().circle_filled(center, 13.0, colors.raised);
					let rect = egui::Rect::from_center_size(center, vec2(24.0, 24.0));
					let user = (index == 0).then_some(group.friend)
						.or_else(|| entry.member.as_ref().map(|member| &member.user))
						.or_else(|| state.friend(entry.participant.user));
					if let Some(user) = user {
						let mut face = ui.new_child(
							egui::UiBuilder::new().id_salt(index).max_rect(rect),
						);
						self.avatars.show_plain(&mut face, user, 24.0, state.demo);
					} else {
						ui.painter().circle_filled(center, 12.0, colors.hover);
						icons::paint(ui.painter(), Icon::People, rect.shrink(5.0), colors.muted);
					}
					if entry.participant.streaming {
						let screen = egui::Rect::from_center_size(rect.right_bottom() - vec2(4.0, 4.0), vec2(12.0, 12.0));
						ui.painter().circle_filled(screen.center(), 7.0, colors.raised);
						icons::paint(ui.painter(), Icon::ScreenShare, screen, colors.positive);
					}
				}
				if group.count > FACES {
					label(ui, &format!("+{}", group.count - FACES), 12.0, false);
				}
			});
			// Only use a preview already returned for this channel. Opening Friends never
			// makes a Gateway preview request or starts watching a stream.
			if let Some(preview) = state.voice.preview.as_ref().filter(|preview| {
				preview.channel == group.channel.id && preview.guild == group.guild.id
			})
				&& let Some(url) = &preview.url
				&& state.voice.roster.iter().any(|entry| {
					entry.guild == preview.guild
						&& entry.channel == preview.channel
						&& entry.participant.user == preview.user
						&& entry.participant.streaming
				})
			{
				let width = ui.available_width();
				self.avatars.show_media(
					ui,
					&model::EmbedMedia {
						url: Some(url.clone()),
						width: 512,
						height: 288,
						..Default::default()
					},
					vec2(width, width * 9.0 / 16.0),
					state.demo,
					crate::avatars::Surface::Banner,
				);
			}
		});
	}
}


#[cfg(test)]
mod tests {
	use super::*;
	use model::Id;

	#[test]
	fn visible_friends_share_one_voice_card_and_count_other_participants() {
		let mut state = test_support::voice_demo_state();
		state.gateway_connected = true;
		state.voice.roster[0].participant.user = Id(1001);
		state.voice.roster[1].participant.user = Id(1002);
		state.voice.roster[3].participant.user = Id(1003);
		state.voice.roster[3].channel = Id(9999);
		let mut fourth = state.voice.roster[2].clone();
		fourth.participant.user = Id(9998);
		fourth.member = None;
		state.voice.roster.push(fourth);

		let groups = voice_groups(&state);
		let mut groups = groups.iter().flatten();
		let group = groups.next().unwrap();
		assert_eq!(group.channel.id, Id(25));
		assert_eq!(group.count, 4);
		assert!(group.streaming);
		assert!(groups.next().is_none());
		state.gateway_connected = false;
		assert!(voice_groups(&state).iter().all(Option::is_none));
	}
}
