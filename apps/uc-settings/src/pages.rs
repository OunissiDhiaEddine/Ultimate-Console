//! The settings pages (plan §2.10). Each edits `App::draft`; nothing reaches
//! the agent until Save. Test buttons act on the *saved* settings.

use std::collections::HashSet;
use std::mem::Discriminant;

use eframe::egui::{self, Align, Color32, Layout, RichText, Ui};
use uc_core::config::{DisplayId, DisplayMode, Hotkeys, PowerOn};
use uc_core::hotkey;
use uc_core::ipc::{IpcRequest, TvCommand, TvPowerState, UpdateStatus};
use uc_core::{Config, Mode};

use crate::app::{App, HOTKEY_ACTIONS, Page, hotkey_mut, hotkey_of};
use crate::system;
use crate::theme::{self, card, divider, hint, row, toggle_row};

fn is_busy(pending: &HashSet<Discriminant<IpcRequest>>, request: &IpcRequest) -> bool {
    pending.contains(&std::mem::discriminant(request))
}

fn secs(ui: &mut Ui, v: &mut u32, max: u32) -> egui::Response {
    ui.add(egui::DragValue::new(v).range(1..=max).suffix(" s"))
}

fn millis(ui: &mut Ui, v: &mut u32, max: u32) -> egui::Response {
    ui.add(
        egui::DragValue::new(v)
            .range(1..=max)
            .speed(10.0)
            .suffix(" ms"),
    )
}

/// A selectable line with a muted detail, for picking a display or a TV.
fn choice(ui: &mut Ui, selected: bool, title: &str, detail: &str) -> egui::Response {
    let fill = if selected {
        theme::ACCENT.gamma_multiply(0.12)
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected { theme::ACCENT } else { theme::LINE };
    let r = egui::Frame::new()
        .fill(fill)
        .stroke(egui::Stroke::new(1.0_f32, stroke))
        .corner_radius(8)
        .inner_margin(egui::Margin::symmetric(12, 8))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(14.0, 14.0), egui::Sense::hover());
                let p = ui.painter();
                p.circle_stroke(rect.center(), 6.0, egui::Stroke::new(1.5_f32, stroke));
                if selected {
                    p.circle_filled(rect.center(), 3.0, theme::ACCENT);
                }
                ui.label(RichText::new(title).color(theme::TEXT));
                if !detail.is_empty() {
                    ui.label(RichText::new(detail).color(theme::MUTED));
                }
            });
        })
        .response;
    ui.add_space(-2.0);
    r.interact(egui::Sense::click())
        .on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Numbered step of the pairing wizard.
fn step(ui: &mut Ui, n: u8, text: &str) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(format!("{n}")).strong().color(theme::ACCENT));
        ui.label(RichText::new(text).strong().color(theme::TEXT));
    });
}

pub fn same_display(a: &DisplayId, b: &DisplayId) -> bool {
    if !a.device_path.is_empty() && !b.device_path.is_empty() {
        a.device_path.eq_ignore_ascii_case(&b.device_path)
    } else {
        a.friendly_name == b.friendly_name && a.connector == b.connector
    }
}

/// Label for `display.mode = None`.
const AUTO_MODE: &str = "Windows default (no change)";

pub fn mode_label(m: &DisplayMode) -> String {
    match m.refresh_hz {
        Some(hz) if (hz - hz.round()).abs() < 0.005 => {
            format!("{}×{} @ {} Hz", m.width, m.height, hz.round())
        }
        Some(hz) => format!("{}×{} @ {hz:.2} Hz", m.width, m.height),
        None => format!("{}×{}", m.width, m.height),
    }
}

fn display_name(id: &DisplayId) -> String {
    match (id.friendly_name.as_str(), id.connector.as_str()) {
        ("", "") => "Unnamed display".into(),
        (name, "") => name.into(),
        ("", conn) => format!("Unnamed display ({conn})"),
        (name, conn) => format!("{name} ({conn})"),
    }
}

impl App {
    pub fn page_ui(&mut self, ui: &mut Ui) {
        if self.page == Page::About {
            return self.about(ui);
        }
        if self.draft.is_none() {
            card(ui, "", |ui| {
                ui.horizontal(|ui| {
                    if self.connected() {
                        ui.spinner();
                        ui.label("Loading settings from the agent…");
                    } else {
                        hint(
                            ui,
                            "Settings are kept by the agent. Start it (bottom left) to change them.",
                        );
                    }
                });
            });
            return;
        }
        match self.page {
            Page::General => self.general(ui),
            Page::Hotkeys => self.hotkeys(ui),
            Page::Menu => self.menu(ui),
            Page::Display => self.display(ui),
            Page::Audio => self.audio(ui),
            Page::Tv => self.tv(ui),
            Page::Steam => self.steam(ui),
            Page::Power => self.power(ui),
            Page::About => unreachable!(),
        }
    }

    fn draft(&mut self) -> &mut Config {
        self.draft.as_mut().expect("page_ui checked")
    }

    fn general(&mut self, ui: &mut Ui) {
        let d = self.draft();
        card(ui, "Startup", |ui| {
            toggle_row(
                ui,
                &mut d.general.start_with_windows,
                "Start the agent with Windows",
                Some("Without this the hotkeys only work after starting the agent from here."),
            );
        });
        card(ui, "In gaming mode", |ui| {
            toggle_row(
                ui,
                &mut d.overlay.volume_keys,
                "Volume popup",
                Some(
                    "Keyboard and headset volume buttons show the level for two seconds. \
                     Windows can't do this in gaming mode because Explorer is closed.",
                ),
            );
            divider(ui);
            toggle_row(
                ui,
                &mut d.cursor.hide_in_gaming,
                "Hide the mouse pointer",
                Some("Moving the mouse or pressing a button brings it back at once."),
            );
            if d.cursor.hide_in_gaming {
                row(ui, "Hide after the mouse is still for", None, |ui| {
                    secs(ui, &mut d.cursor.hide_after_secs, 60)
                });
            }
        });
    }

    fn hotkeys(&mut self, ui: &mut Ui) {
        let recording = self.recording;
        let d = self.draft.as_mut().expect("page_ui checked");
        let named: Vec<_> = HOTKEY_ACTIONS
            .iter()
            .map(|(action, name, _)| (*name, hotkey_of(&d.hotkeys, *action)))
            .collect();
        let local = hotkey::check_set(&named);
        card(ui, "Keyboard shortcuts", |ui| {
            hint(
                ui,
                "Press Record, then the new shortcut; Esc cancels. The current shortcuts stay \
                 active while recording. Win+ shortcuts aren't allowed: Windows reserves them \
                 and they act differently without Explorer.",
            );
            for (i, (action, name, label)) in HOTKEY_ACTIONS.into_iter().enumerate() {
                divider(ui);
                if i == 0 {
                    ui.add_space(2.0);
                }
                let current = hotkey_of(&d.hotkeys, action);
                ui.horizontal(|ui| {
                    ui.label(RichText::new(label).color(theme::TEXT));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if ui
                            .button("Reset")
                            .on_hover_text("Back to the default")
                            .clicked()
                        {
                            let default = hotkey_of(&Hotkeys::default(), action);
                            *hotkey_mut(&mut d.hotkeys, action) = default;
                            self.outbox.push(IpcRequest::CheckHotkey {
                                action,
                                hotkey: default.to_string(),
                            });
                        }
                        if recording == Some(action) {
                            if ui.button("Cancel").clicked() {
                                self.recording = None;
                            }
                        } else if ui.button("Record").clicked() {
                            self.recording = Some(action);
                        }
                        ui.add_space(6.0);
                        if recording == Some(action) {
                            ui.label(
                                RichText::new("press a shortcut…")
                                    .italics()
                                    .color(theme::ACCENT),
                            );
                        } else {
                            // Keycaps read left to right.
                            ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
                                theme::keycaps(ui, &current.to_string());
                            });
                        }
                    });
                });

                // Local rules (incl. "must differ") plus the agent's OS checks.
                let mut errors = Vec::new();
                let mut warnings = Vec::new();
                if let Some((_, c)) = local.iter().find(|(n, _)| n == name) {
                    errors.extend(c.errors.iter().cloned());
                    warnings.extend(c.warnings.iter().cloned());
                }
                let mut altgr_unchecked = current.may_clash_with_altgr();
                if let Some((checked, c)) = self.hotkey_checks.get(&action)
                    && *checked == current.to_string()
                {
                    for e in &c.errors {
                        if !errors.contains(e) {
                            errors.push(e.clone());
                        }
                    }
                    for w in &c.warnings {
                        if !warnings.contains(w) {
                            warnings.push(w.clone());
                        }
                    }
                    altgr_unchecked = c.needs_altgr_check;
                }
                if altgr_unchecked {
                    warnings.push(
                        "Ctrl+Alt is AltGr on AZERTY/Arabic layouts; the agent checks \
                         your layouts when it is running"
                            .into(),
                    );
                }
                for e in &errors {
                    theme::status(ui, theme::ERROR, RichText::new(e).color(theme::ERROR));
                }
                for w in &warnings {
                    theme::status(ui, theme::WARN, RichText::new(w).color(theme::WARN));
                }
                if errors.is_empty() && warnings.is_empty() {
                    theme::status(
                        ui,
                        theme::ACCENT,
                        RichText::new("Ready").color(theme::MUTED),
                    );
                }
            }
        });
        card(ui, "From a controller", |ui| {
            hint(
                ui,
                "In Big Picture, press Steam + A (or the ... button) and pick the Ultimate \
                 Console tab: volume, sound output, windows, performance and batteries. For \
                 the full-screen overlay over other apps, map a Steam Input chord (for example \
                 Guide + Y) to the overlay shortcut: Steam > Settings > Controller > \
                 Guide Button Chord Layout > add a keyboard shortcut.",
            );
        });
    }

    fn menu(&mut self, ui: &mut Ui) {
        let d = self.draft.as_mut().expect("page_ui checked");
        card(ui, "Steam Quick Access tab", |ui| {
            toggle_row(
                ui,
                &mut d.steam_menu.enabled,
                "Ultimate Console tab in Steam + A",
                Some(
                    "Volume, sound output, windows, performance, batteries and \"Leave gaming \
                     mode\" inside Big Picture and the in-game overlay.",
                ),
            );
            ui.add_enabled_ui(d.steam_menu.enabled, |ui| {
                divider(ui);
                toggle_row(
                    ui,
                    &mut d.steam_menu.manage_debug_file,
                    "Turn on Steam's DevTools port for it",
                    Some(
                        "Creates .cef-enable-remote-debugging in Steam's folder (removed again \
                         when this is off, or on uninstall). Steam reads it at startup, so \
                         restart Steam once. It lets programs on this PC control Steam's \
                         interface, the same as Decky Loader or Millennium need; turn this off \
                         if one of those manages it.",
                    ),
                );
                divider(ui);
                row(ui, "DevTools port", None, |ui| {
                    ui.add(egui::DragValue::new(&mut d.steam_menu.port).range(1..=65535))
                });
            });
            if let Some(line) = self.status.as_ref().and_then(|s| s.steam_menu.as_deref()) {
                divider(ui);
                ui.horizontal_wrapped(|ui| {
                    ui.label(RichText::new("Status").color(theme::MUTED));
                    ui.label(line);
                });
            }
        });
        card(ui, "Full-screen overlay", |ui| {
            toggle_row(
                ui,
                &mut d.overlay.native_menu,
                "Overlay hotkey always opens the full-screen overlay",
                Some(
                    "Off: in Big Picture the hotkey opens the Steam tab above instead. The \
                     full-screen overlay is still used over games and apps, and whenever the \
                     Steam tab isn't available.",
                ),
            );
            divider(ui);
            toggle_row(
                ui,
                &mut d.overlay.in_desktop_mode,
                "Allow it on the normal desktop too",
                Some("By default the overlay hotkey only works in gaming mode."),
            );
            divider(ui);
            row(
                ui,
                "Performance refresh",
                Some("How often CPU, GPU and RAM figures update while it is open."),
                |ui| millis(ui, &mut d.overlay.sample_interval_ms, 10_000),
            );
        });
    }

    fn display(&mut self, ui: &mut Ui) {
        if self.displays.is_none() && !is_busy(&self.pending, &IpcRequest::ListDisplays) {
            self.outbox.push(IpcRequest::ListDisplays);
        }
        let listing = is_busy(&self.pending, &IpcRequest::ListDisplays);
        let displays = self.displays.clone().unwrap_or_default();
        let d = self.draft.as_mut().expect("page_ui checked");
        card(ui, "TV display", |ui| {
            hint(
                ui,
                "In gaming mode it becomes the only active display; the normal layout \
                 comes back when you leave. A TV that is off may not be listed: turn it on, \
                 then press Refresh.",
            );
            ui.horizontal(|ui| {
                if ui.button("Refresh").clicked() {
                    self.outbox.push(IpcRequest::ListDisplays);
                }
                if ui
                    .button("Identify")
                    .on_hover_text("Show each display's number on it")
                    .clicked()
                {
                    self.outbox.push(IpcRequest::IdentifyDisplays);
                }
                if listing {
                    ui.spinner();
                }
            });
            ui.add_space(2.0);
            for info in &displays {
                let selected = d
                    .display
                    .target
                    .as_ref()
                    .is_some_and(|t| same_display(t, &info.id));
                let mut detail = Vec::new();
                if let Some(m) = &info.current_mode {
                    detail.push(mode_label(m));
                }
                if info.primary {
                    detail.push("primary".into());
                } else if !info.active {
                    detail.push("off".into());
                }
                if choice(
                    ui,
                    selected,
                    &format!("#{}  {}", info.index, display_name(&info.id)),
                    &detail.join("  ·  "),
                )
                .clicked()
                    && !selected
                {
                    d.display.target = Some(info.id.clone());
                    d.display.mode = None;
                }
            }
            if let Some(t) = &d.display.target
                && !displays.iter().any(|i| same_display(t, &i.id))
            {
                theme::status(
                    ui,
                    theme::WARN,
                    RichText::new(format!(
                        "Saved TV \"{}\" isn't connected right now.",
                        display_name(t)
                    ))
                    .color(theme::WARN),
                );
            }
            if d.display.target.is_none() {
                theme::status(
                    ui,
                    theme::WARN,
                    RichText::new("No TV picked yet: gaming mode won't start without one.")
                        .color(theme::WARN),
                );
            }
        });

        let target = d
            .display
            .target
            .as_ref()
            .and_then(|t| displays.iter().find(|i| same_display(t, &i.id)));
        card(ui, "Picture", |ui| {
            row(ui, "Resolution", None, |ui| {
                let current = d
                    .display
                    .mode
                    .as_ref()
                    .map(mode_label)
                    .unwrap_or_else(|| AUTO_MODE.into());
                egui::ComboBox::from_id_salt("display_mode")
                    .selected_text(current)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut d.display.mode, None, AUTO_MODE);
                        for m in target.map(|t| t.modes.as_slice()).unwrap_or_default() {
                            ui.selectable_value(
                                &mut d.display.mode,
                                Some(m.clone()),
                                mode_label(m),
                            );
                        }
                    });
            });
            divider(ui);
            let hdr_ok = target.is_none_or(|t| t.hdr_supported);
            ui.add_enabled_ui(hdr_ok || d.display.hdr, |ui| {
                toggle_row(
                    ui,
                    &mut d.display.hdr,
                    "Turn HDR on while gaming",
                    (!hdr_ok).then_some("Windows doesn't report HDR support for this display."),
                );
            });
            divider(ui);
            row(
                ui,
                "Wait for the TV to appear",
                Some("After waking the TV, how long to wait for its HDMI input."),
                |ui| secs(ui, &mut d.display.wait_timeout_secs, 120),
            );
        });
    }

    fn audio(&mut self, ui: &mut Ui) {
        if self.audio_devices.is_none() && !is_busy(&self.pending, &IpcRequest::ListAudioDevices) {
            self.outbox.push(IpcRequest::ListAudioDevices);
        }
        let devices = self.audio_devices.clone().unwrap_or_default();
        let d = self.draft.as_mut().expect("page_ui checked");
        card(ui, "Sound output", |ui| {
            toggle_row(
                ui,
                &mut d.audio.switch_default,
                "Switch the default output while gaming",
                Some("The previous output comes back when you leave gaming mode."),
            );
            divider(ui);
            ui.add_enabled_ui(d.audio.switch_default, |ui| {
                row(ui, "Output", None, |ui| {
                    if ui.button("Refresh").clicked() {
                        self.outbox.push(IpcRequest::ListAudioDevices);
                    }
                    let current = match &d.audio.device_id {
                        None => "Pick a device".to_string(),
                        Some(id) => devices
                            .iter()
                            .find(|x| &x.id == id)
                            .map(|x| x.name.clone())
                            .unwrap_or_else(|| "Saved device (not connected)".into()),
                    };
                    egui::ComboBox::from_id_salt("audio_device")
                        .selected_text(current)
                        .width(300.0)
                        .show_ui(ui, |ui| {
                            for dev in &devices {
                                let mut label = dev.name.clone();
                                if dev.is_default {
                                    label.push_str("  (current default)");
                                }
                                ui.selectable_value(
                                    &mut d.audio.device_id,
                                    Some(dev.id.clone()),
                                    label,
                                );
                            }
                        });
                });
            });
            if d.audio.switch_default && d.audio.device_id.is_none() {
                theme::status(
                    ui,
                    theme::WARN,
                    RichText::new("Pick the TV's audio output.").color(theme::WARN),
                );
            }
        });
    }

    fn tv(&mut self, ui: &mut Ui) {
        let dirty = self.dirty();
        let pairing = is_busy(&self.pending, &IpcRequest::TvPair { ip: [0; 4].into() });
        let discovering = is_busy(&self.pending, &IpcRequest::TvDiscover);
        let testing = is_busy(
            &self.pending,
            &IpcRequest::TvCommand {
                command: TvCommand::State,
            },
        );
        let connected = self.connected();
        let d = self.draft.as_mut().expect("page_ui checked");
        card(ui, "", |ui| {
            toggle_row(
                ui,
                &mut d.tv.enabled,
                "Control the TV",
                Some(
                    "Wake it when gaming starts and sleep it after. Works with Android TVs over \
                     the network (ADB), plus Wake-on-LAN or an IR blaster for TVs that switch \
                     their network off in standby.",
                ),
            );
        });

        card(ui, "", |ui| {
            egui::CollapsingHeader::new(RichText::new("Pairing wizard").size(15.5).strong())
                .default_open(d.tv.mac.is_none())
                .show_unindented(ui, |ui| {
                    step(ui, 1, "On the TV");
                    hint(
                        ui,
                        "Settings > Device Preferences > About > click Build 7 times to unlock \
                         Developer options. Then Developer options > turn on Network debugging \
                         (or USB debugging + ADB over network). If there's a Network standby / \
                         Wake on LAN / Wake on Wi-Fi setting, turn it on too.",
                    );
                    ui.add_space(4.0);
                    step(ui, 2, "Find the TV, or type its IP address");
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(connected && !discovering, egui::Button::new("Find TV"))
                            .clicked()
                        {
                            self.outbox.push(IpcRequest::TvDiscover);
                        }
                        ui.add(
                            egui::TextEdit::singleline(&mut self.fields.tv_ip)
                                .hint_text("192.168.1.50")
                                .desired_width(140.0),
                        );
                        if discovering {
                            ui.spinner();
                            hint(ui, "Searching the network…");
                        }
                    });
                    for dev in self.tv_devices.iter().flatten() {
                        let selected = self.fields.tv_ip == dev.ip.to_string();
                        if choice(ui, selected, &dev.name, &format!("{}:{}", dev.ip, dev.port))
                            .clicked()
                        {
                            self.fields.tv_ip = dev.ip.to_string();
                            d.tv.adb_port = dev.port;
                        }
                    }
                    ui.add_space(4.0);
                    step(ui, 3, "Pair");
                    hint(
                        ui,
                        "Press Pair, then on the TV accept \"Allow debugging?\" with \"Always \
                         allow from this computer\" ticked. The TV's MAC address is filled in \
                         for you.",
                    );
                    let ip = self.fields.tv_ip.trim().parse().ok();
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(
                                connected && ip.is_some() && !pairing,
                                theme::primary("Pair"),
                            )
                            .clicked()
                            && let Some(ip) = ip
                        {
                            self.pair_result = None;
                            self.outbox.push(IpcRequest::TvPair { ip });
                        }
                        if pairing {
                            ui.spinner();
                            hint(ui, "Waiting for the TV… accept the prompt on screen.");
                        }
                    });
                    match &self.pair_result {
                        Some(Ok(text)) => {
                            theme::status(ui, theme::ACCENT, text.as_str());
                        }
                        Some(Err(text)) => {
                            theme::status(
                                ui,
                                theme::ERROR,
                                RichText::new(format!("Pairing failed: {text}"))
                                    .color(theme::ERROR),
                            );
                        }
                        None => {}
                    }
                });
        });

        card(ui, "Connection", |ui| {
            row(ui, "IP address", None, |ui| {
                ui.add(egui::TextEdit::singleline(&mut self.fields.tv_ip).desired_width(150.0))
            });
            divider(ui);
            row(ui, "ADB port", None, |ui| {
                ui.add(egui::DragValue::new(&mut d.tv.adb_port).range(1..=65535))
            });
            divider(ui);
            row(ui, "Connect timeout", None, |ui| {
                millis(ui, &mut d.tv.connect_timeout_ms, 30_000)
            });
            divider(ui);
            row(ui, "Keep retrying a wake for", None, |ui| {
                secs(ui, &mut d.tv.wake_retry_secs, 120)
            });
        });

        card(ui, "Turning the TV on", |ui| {
            ui.horizontal(|ui| {
                ui.selectable_value(&mut d.tv.power_on, PowerOn::Wol, "Wake-on-LAN");
                ui.selectable_value(
                    &mut d.tv.power_on,
                    PowerOn::Broadlink,
                    "Broadlink IR blaster",
                );
            });
            ui.add_space(2.0);
            if d.tv.power_on == PowerOn::Broadlink {
                hint(
                    ui,
                    "A Broadlink RM4 (Pro or mini) sends the TV remote's power button. It \
                     toggles, so it is only sent when the TV doesn't answer on the network; a \
                     TV that answers is woken over ADB instead. Sleep always goes over ADB.",
                );
                divider(ui);
                row(ui, "Broadlink IP", None, |ui| {
                    ui.add(
                        egui::TextEdit::singleline(&mut self.fields.broadlink_ip)
                            .desired_width(150.0),
                    )
                });
                divider(ui);
                ui.label(RichText::new("IR power packet").color(theme::TEXT));
                hint(ui, "Hex, as learned with python-broadlink.");
                ui.add(
                    egui::TextEdit::multiline(&mut self.fields.broadlink_packet)
                        .desired_rows(2)
                        .desired_width(f32::INFINITY)
                        .font(egui::TextStyle::Monospace),
                );
                ui.horizontal(|ui| {
                    if ui
                        .add_enabled(
                            connected && !testing && !dirty,
                            egui::Button::new("Send power toggle"),
                        )
                        .on_hover_text(
                            "Sends the packet once (save first). The TV turns on or off.",
                        )
                        .clicked()
                    {
                        self.tv_test = None;
                        self.outbox.push(IpcRequest::TvCommand {
                            command: TvCommand::IrPower,
                        });
                    }
                });
            } else {
                divider(ui);
                toggle_row(
                    ui,
                    &mut d.tv.wol_enabled,
                    "Send a Wake-on-LAN packet before waking",
                    Some("255.255.255.255 port 9 works on most home networks."),
                );
                ui.add_enabled_ui(d.tv.wol_enabled, |ui| {
                    divider(ui);
                    row(ui, "TV MAC", None, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut self.fields.tv_mac)
                                .hint_text("AA:BB:CC:DD:EE:FF")
                                .desired_width(170.0),
                        )
                    });
                    divider(ui);
                    row(ui, "Send to", None, |ui| {
                        ui.add(egui::DragValue::new(&mut d.tv.wol_port).range(1..=65535));
                        ui.label(RichText::new("port").color(theme::MUTED));
                        ui.add(
                            egui::TextEdit::singleline(&mut self.fields.wol_address)
                                .desired_width(140.0),
                        );
                    });
                });
            }
        });

        card(ui, "After waking", |ui| {
            hint(
                ui,
                "Optional adb shell commands, one per line, run after every wake (for example \
                 to switch the TV to the PC's HDMI input; they depend on the TV model).",
            );
            ui.add(
                egui::TextEdit::multiline(&mut self.fields.after_wake)
                    .desired_rows(3)
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
        });

        card(ui, "Test", |ui| {
            if dirty {
                hint(
                    ui,
                    "Tests use the saved settings: save first to test your changes.",
                );
            }
            ui.horizontal(|ui| {
                for (command, label) in [
                    (TvCommand::Wake, "Wake"),
                    (TvCommand::Sleep, "Sleep"),
                    (TvCommand::State, "Is it on?"),
                ] {
                    if ui
                        .add_enabled(connected && !testing, egui::Button::new(label))
                        .clicked()
                    {
                        self.tv_test = None;
                        self.outbox.push(IpcRequest::TvCommand { command });
                    }
                }
                if testing {
                    ui.spinner();
                }
            });
            if let Some(t) = &self.tv_test {
                ui.label(t);
            }
            if self.status.as_ref().map(|s| s.tv) == Some(TvPowerState::Unreachable) {
                theme::status(
                    ui,
                    theme::WARN,
                    RichText::new(
                        "The agent can't reach the TV. Is it on the same network, with \
                         network debugging on?",
                    )
                    .color(theme::WARN),
                );
            }
        });
    }

    fn steam(&mut self, ui: &mut Ui) {
        let d = self.draft.as_mut().expect("page_ui checked");
        card(ui, "Starting Steam", |ui| {
            ui.label(RichText::new("steam.exe").color(theme::TEXT));
            hint(
                ui,
                "Leave empty to use the path Steam registered (HKCU\\Software\\Valve\\Steam).",
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.fields.steam_exe)
                    .hint_text("found automatically")
                    .desired_width(f32::INFINITY),
            );
            divider(ui);
            ui.label(RichText::new("Launch arguments").color(theme::TEXT));
            hint(
                ui,
                "Used when Steam isn't running yet, one per line. -gamepadui opens Big Picture.",
            );
            ui.add(
                egui::TextEdit::multiline(&mut self.fields.launch_args)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY)
                    .font(egui::TextStyle::Monospace),
            );
            divider(ui);
            row(ui, "Wait for Big Picture to open", None, |ui| {
                secs(ui, &mut d.steam.bp_launch_timeout_secs, 300)
            });
        });

        card(ui, "Big Picture", |ui| {
            toggle_row(
                ui,
                &mut d.steam.exit_with_big_picture,
                "Exiting Big Picture also leaves gaming mode",
                Some(
                    "Off: if Steam drops out of Big Picture (it sometimes does by itself), the \
                     agent opens it again. Leave gaming mode with the hotkey or the menu. \
                     Quitting Steam always leaves gaming mode.",
                ),
            );
            divider(ui);
            egui::CollapsingHeader::new("Advanced: recognising the window").show_unindented(
                ui,
                |ui| {
                    hint(
                        ui,
                        "Only change these if a Steam update renames the Big Picture window.",
                    );
                    row(ui, "Window class", None, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut d.steam.bp_window_class)
                                .desired_width(220.0),
                        )
                    });
                    row(ui, "Window title", None, |ui| {
                        ui.add(
                            egui::TextEdit::singleline(&mut d.steam.bp_window_title)
                                .desired_width(220.0),
                        )
                    });
                    row(ui, "Count Big Picture as gone after", None, |ui| {
                        millis(ui, &mut d.steam.bp_close_debounce_ms, 60_000)
                    });
                },
            );
        });
        card(ui, "", |ui| {
            ui.horizontal_wrapped(|ui| {
                hint(ui, "The Steam + A tab is set up on");
                if ui.link("Menu & overlay").clicked() {
                    self.page = Page::Menu;
                }
            });
        });
    }

    fn power(&mut self, ui: &mut Ui) {
        let d = self.draft.as_mut().expect("page_ui checked");
        card(ui, "TV", |ui| {
            hint(
                ui,
                "Only in gaming mode started by the hotkey (or from this app). On the normal \
                 desktop, or Big Picture opened by hand, sleep never touches the TV.",
            );
            divider(ui);
            toggle_row(
                ui,
                &mut d.power.tv_sleep_on_suspend,
                "Put the TV to sleep when the PC sleeps",
                None,
            );
            divider(ui);
            toggle_row(
                ui,
                &mut d.power.tv_wake_on_resume,
                "Wake the TV when the PC wakes up",
                None,
            );
        });
        card(ui, "Timing", |ui| {
            row(
                ui,
                "Time allowed for the TV sleep command",
                Some("Windows won't wait long before sleeping; the network goes down right after."),
                |ui| millis(ui, &mut d.power.suspend_budget_ms, 5_000),
            );
            divider(ui);
            row(ui, "Wait for the network after waking", None, |ui| {
                secs(ui, &mut d.power.network_wait_secs, 60)
            });
        });
    }

    fn about(&mut self, ui: &mut Ui) {
        let agent = match &self.link {
            crate::app::AgentLink::Connected { version } => Some(version.clone()),
            _ => None,
        };
        card(ui, "Version", |ui| {
            row(ui, "Settings app", None, |ui| {
                ui.label(RichText::new(uc_core::VERSION).monospace())
            });
            if let Some(version) = agent {
                divider(ui);
                row(ui, "Agent", None, |ui| {
                    ui.label(RichText::new(version).monospace())
                });
            }
        });

        let connected = self.connected();
        let checking = is_busy(&self.pending, &IpcRequest::CheckForUpdates);
        card(ui, "Updates", |ui| {
            if let Some(d) = self.draft.as_mut() {
                toggle_row(
                    ui,
                    &mut d.updates.auto_check,
                    "Check for updates every day",
                    Some(
                        "Updates install the next time you leave gaming mode, never during a game.",
                    ),
                );
                divider(ui);
            }
            ui.horizontal(|ui| {
                if ui
                    .add_enabled(connected && !checking, egui::Button::new("Check now"))
                    .clicked()
                {
                    self.outbox.push(IpcRequest::CheckForUpdates);
                }
                if checking {
                    ui.spinner();
                }
                match &self.update {
                    Some(UpdateStatus::UpToDate { version }) => {
                        theme::status(ui, theme::ACCENT, format!("Up to date ({version})"));
                    }
                    Some(UpdateStatus::Available { version }) => {
                        theme::status(ui, theme::WARN, format!("Version {version} is available"));
                    }
                    Some(UpdateStatus::Failed { message }) => {
                        theme::status(
                            ui,
                            theme::ERROR,
                            RichText::new(format!("Check failed: {message}")).color(theme::ERROR),
                        );
                    }
                    // From an agent older than 0.1.1, which still wanted a token.
                    Some(UpdateStatus::TokenNeeded) | None => {}
                }
            });
        });

        let gaming = self.mode().is_some_and(|m| m != Mode::Desktop);
        let logs = self.paths.as_ref().map(|p| p.logs_dir());
        let mut open_logs = false;
        card(ui, "Troubleshooting", |ui| {
            if let Some(d) = self.draft.as_mut() {
                row(
                    ui,
                    "Log level",
                    Some(
                        "Use debug when something misbehaves and attach the log when reporting it.",
                    ),
                    |ui| {
                        egui::ComboBox::from_id_salt("log_level")
                            .selected_text(d.general.log_level.clone())
                            .width(120.0)
                            .show_ui(ui, |ui| {
                                for level in ["error", "warn", "info", "debug", "trace"] {
                                    ui.selectable_value(
                                        &mut d.general.log_level,
                                        level.to_string(),
                                        level,
                                    );
                                }
                            });
                    },
                );
                divider(ui);
            }
            row(ui, "Logs", None, |ui| {
                open_logs = ui
                    .add_enabled(
                        !gaming && logs.is_some(),
                        egui::Button::new("Open logs folder"),
                    )
                    .on_disabled_hover_text(
                        "Not in gaming mode: opening a folder would start Explorer.",
                    )
                    .clicked();
            });
        });
        if open_logs
            && let Some(dir) = logs
            && let Err(e) = system::open_folder(&dir)
        {
            self.error(format!("Could not open {}: {e}", dir.display()));
        }

        let mock = self.mock;
        card(ui, "Uninstall", |ui| {
            row(
                ui,
                "Remove Ultimate Console",
                Some(
                    "Puts the desktop back if needed, stops the agent and removes everything: \
                     settings, logs, the TV key and the update token.",
                ),
                |ui| {
                    if ui
                        .add_enabled(!mock, theme::danger("Uninstall…"))
                        .on_disabled_hover_text("Not available with the mock agent.")
                        .clicked()
                    {
                        self.confirm_uninstall = true;
                    }
                },
            );
        });
    }

    pub fn uninstall_dialog(&mut self, ctx: &egui::Context) {
        if !self.confirm_uninstall {
            return;
        }
        egui::Window::new("Uninstall Ultimate Console?")
            .collapsible(false)
            .resizable(false)
            .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
            .frame(egui::Frame::window(&ctx.style()).inner_margin(egui::Margin::same(18)))
            .show(ctx, |ui| {
                ui.set_max_width(380.0);
                ui.label(
                    "This restores the desktop if gaming mode is on, stops the agent, and \
                     deletes all settings, logs, the TV pairing key and the update token.",
                );
                ui.add_space(10.0);
                ui.horizontal(|ui| {
                    if ui.add(theme::danger("Uninstall")).clicked() {
                        self.confirm_uninstall = false;
                        match system::run_uninstaller() {
                            Ok(()) => ctx.send_viewport_cmd(egui::ViewportCommand::Close),
                            Err(e) => self.error(format!("Uninstall: {e}")),
                        }
                    }
                    if ui.button("Cancel").clicked() {
                        self.confirm_uninstall = false;
                    }
                });
            });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn id(path: &str, name: &str, conn: &str) -> DisplayId {
        DisplayId {
            device_path: path.into(),
            friendly_name: name.into(),
            connector: conn.into(),
        }
    }

    #[test]
    fn displays_match_by_path_then_name() {
        assert!(same_display(
            &id(r"\\?\DISPLAY#IRS0055#a", "IRIS TV", "HDMI"),
            &id(r"\\?\display#irs0055#A", "Renamed", "HDMI")
        ));
        assert!(!same_display(
            &id(r"\\?\DISPLAY#IRS0055#a", "IRIS TV", "HDMI"),
            &id(r"\\?\DISPLAY#IRS0055#b", "IRIS TV", "HDMI")
        ));
        assert!(same_display(
            &id("", "IRIS TV", "HDMI"),
            &id(r"\\?\DISPLAY#IRS0055#a", "IRIS TV", "HDMI")
        ));
    }

    #[test]
    fn mode_labels() {
        let m = |hz| DisplayMode {
            width: 3840,
            height: 2160,
            refresh_hz: hz,
        };
        assert_eq!(mode_label(&m(Some(60.0))), "3840×2160 @ 60 Hz");
        assert_eq!(mode_label(&m(Some(59.94))), "3840×2160 @ 59.94 Hz");
        assert_eq!(mode_label(&m(None)), "3840×2160");
    }
}
