//! App state, agent message handling, and the frame around the pages
//! (status header, page list, save bar). The pages are in `pages.rs`.

use std::collections::{HashMap, HashSet};
use std::mem::Discriminant;
use std::net::IpAddr;
use std::path::PathBuf;
use std::sync::Arc;

use eframe::egui::{self, RichText};
use uc_core::config::{Hotkeys, parse_hex, parse_mac};
use uc_core::hotkey::HotkeyCheck;
use uc_core::ipc::{
    AgentStatus, AudioDeviceInfo, DisplayInfo, HotkeyAction, IpcEvent, IpcRequest, IpcResponse,
    TvCommand, TvDevice, TvPowerState, UpdateStatus,
};
use uc_core::{Config, Hotkey, Mode, Paths};

use crate::client::{Client, Connector, FromAgent};
use crate::keys::{self, Recorded};
use crate::system;
use crate::theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Page {
    General,
    Hotkeys,
    Menu,
    Display,
    Audio,
    Tv,
    Steam,
    Power,
    About,
}

impl Page {
    pub const ALL: [Page; 9] = [
        Page::General,
        Page::Hotkeys,
        Page::Menu,
        Page::Display,
        Page::Audio,
        Page::Tv,
        Page::Steam,
        Page::Power,
        Page::About,
    ];

    pub fn title(self) -> &'static str {
        match self {
            Page::General => "General",
            Page::Hotkeys => "Hotkeys",
            Page::Menu => "Menu & overlay",
            Page::Display => "Display",
            Page::Audio => "Audio",
            Page::Tv => "TV",
            Page::Steam => "Steam",
            Page::Power => "Sleep & wake",
            Page::About => "About",
        }
    }

    /// One line under the page title.
    pub fn blurb(self) -> &'static str {
        match self {
            Page::General => "How the agent starts and behaves in gaming mode.",
            Page::Hotkeys => "Keyboard shortcuts, and how to reach them from a controller.",
            Page::Menu => "The in-game menu: Steam's Quick Access tab, or the full-screen overlay.",
            Page::Display => "Which screen gaming mode uses, and how.",
            Page::Audio => "Where the sound goes while gaming.",
            Page::Tv => "Wake the TV when gaming starts and put it to sleep after.",
            Page::Steam => "How Big Picture is started and recognised.",
            Page::Power => "What happens to the TV when the PC sleeps and wakes.",
            Page::About => "Version, updates and troubleshooting.",
        }
    }

    /// Glyph from egui's built-in fonts (no extra font or image).
    pub fn icon(self) -> &'static str {
        match self {
            Page::General => "⚙",
            Page::Hotkeys => "⌨",
            Page::Menu => "☰",
            Page::Display => "🖵",
            Page::Audio => "🔊",
            Page::Tv => "📺",
            Page::Steam => "🎮",
            Page::Power => "🌙",
            Page::About => "ℹ",
        }
    }
}

pub enum AgentLink {
    Connecting,
    Connected { version: String },
    Down { reason: String },
}

/// Config fields edited as text. They are parsed into the draft every frame;
/// parse errors block saving.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fields {
    pub tv_ip: String,
    pub tv_mac: String,
    pub wol_address: String,
    pub broadlink_ip: String,
    pub broadlink_packet: String,
    pub after_wake: String,
    pub steam_exe: String,
    pub launch_args: String,
}

impl Fields {
    pub fn from_config(c: &Config) -> Self {
        Self {
            tv_ip: c.tv.ip.map(|ip| ip.to_string()).unwrap_or_default(),
            tv_mac: c.tv.mac.clone().unwrap_or_default(),
            wol_address: c.tv.wol_address.to_string(),
            broadlink_ip: c.tv.broadlink_ip.to_string(),
            broadlink_packet: c.tv.broadlink_packet.clone(),
            after_wake: c.tv.after_wake_commands.join("\n"),
            steam_exe: c
                .steam
                .exe_path
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default(),
            launch_args: c.steam.launch_args.join("\n"),
        }
    }

    /// Writes the parsed values into `c`. Returns one message per bad field;
    /// those fields keep their previous value.
    pub fn apply(&self, c: &mut Config) -> Vec<String> {
        let mut errors = Vec::new();
        let ip = self.tv_ip.trim();
        if ip.is_empty() {
            c.tv.ip = None;
        } else {
            match ip.parse::<IpAddr>() {
                Ok(ip) => c.tv.ip = Some(ip),
                Err(_) => errors.push(format!("TV IP address: {ip:?} is not an IP address")),
            }
        }
        let mac = self.tv_mac.trim();
        if mac.is_empty() {
            c.tv.mac = None;
        } else if parse_mac(mac).is_some() {
            c.tv.mac = Some(mac.to_string());
        } else {
            errors.push(format!(
                "TV MAC: {mac:?} should look like AA:BB:CC:DD:EE:FF"
            ));
        }
        match self.wol_address.trim().parse::<IpAddr>() {
            Ok(a) => c.tv.wol_address = a,
            Err(_) => errors.push("Wake-on-LAN address must be an IP, e.g. 255.255.255.255".into()),
        }
        match self.broadlink_ip.trim().parse::<IpAddr>() {
            Ok(a) => c.tv.broadlink_ip = a,
            Err(_) => errors.push("Broadlink IP address: not an IP address".into()),
        }
        let packet = self.broadlink_packet.trim();
        if parse_hex(packet).is_some() {
            c.tv.broadlink_packet = packet.to_string();
        } else {
            errors.push("IR power packet: paste the learned packet as hex".into());
        }
        c.tv.after_wake_commands = lines(&self.after_wake);
        let exe = self.steam_exe.trim().trim_matches('"');
        c.steam.exe_path = (!exe.is_empty()).then(|| PathBuf::from(exe));
        c.steam.launch_args = lines(&self.launch_args);
        errors
    }
}

fn lines(text: &str) -> Vec<String> {
    text.lines()
        .map(str::trim)
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

pub fn hotkey_of(h: &Hotkeys, action: HotkeyAction) -> Hotkey {
    *hotkey_mut(&mut h.clone(), action)
}

pub fn hotkey_mut(h: &mut Hotkeys, action: HotkeyAction) -> &mut Hotkey {
    match action {
        HotkeyAction::GamingToggle => &mut h.gaming_toggle,
        HotkeyAction::Overlay => &mut h.overlay,
        HotkeyAction::PanicRestore => &mut h.panic_restore,
    }
}

pub const HOTKEY_ACTIONS: [(HotkeyAction, &str, &str); 3] = [
    (
        HotkeyAction::GamingToggle,
        "the gaming mode shortcut",
        "Gaming mode on / off",
    ),
    (
        HotkeyAction::Overlay,
        "the overlay shortcut",
        "Show / hide overlay",
    ),
    (
        HotkeyAction::PanicRestore,
        "the panic shortcut",
        "Panic restore (always back to desktop)",
    ),
];

pub struct App {
    client: Client,
    pub mock: bool,
    pub paths: Option<Paths>,
    pub link: AgentLink,
    pub status: Option<AgentStatus>,
    /// Config as the agent has it.
    pub saved: Option<Config>,
    /// Config being edited.
    pub draft: Option<Config>,
    pub fields: Fields,
    pub field_errors: Vec<String>,
    pub save_error: Option<String>,
    pub page: Page,
    /// Requests to send after this frame (pages can't borrow the client).
    pub outbox: Vec<IpcRequest>,
    /// Kinds of request waiting for an answer, to show spinners.
    pub pending: HashSet<Discriminant<IpcRequest>>,
    pub notice: Option<(bool, String)>,
    pub recording: Option<HotkeyAction>,
    /// Agent's verdict on a hotkey, keyed by action, for the shortcut it checked.
    pub hotkey_checks: HashMap<HotkeyAction, (String, HotkeyCheck)>,
    pub displays: Option<Vec<DisplayInfo>>,
    pub audio_devices: Option<Vec<AudioDeviceInfo>>,
    pub tv_devices: Option<Vec<TvDevice>>,
    pub pair_result: Option<Result<String, String>>,
    pub tv_test: Option<String>,
    pub update: Option<UpdateStatus>,
    pub confirm_uninstall: bool,
}

impl App {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        connector: Arc<dyn Connector>,
        mock: bool,
    ) -> Self {
        theme::apply(&cc.egui_ctx);
        let ctx = cc.egui_ctx.clone();
        Self {
            client: Client::start(connector, move || ctx.request_repaint()),
            mock,
            paths: Paths::from_env().ok(),
            link: AgentLink::Connecting,
            status: None,
            saved: None,
            draft: None,
            fields: Fields::default(),
            field_errors: Vec::new(),
            save_error: None,
            page: Page::General,
            outbox: Vec::new(),
            pending: HashSet::new(),
            notice: None,
            recording: None,
            hotkey_checks: HashMap::new(),
            displays: None,
            audio_devices: None,
            tv_devices: None,
            pair_result: None,
            tv_test: None,
            update: None,
            confirm_uninstall: false,
        }
    }

    pub fn connected(&self) -> bool {
        matches!(self.link, AgentLink::Connected { .. })
    }

    pub fn mode(&self) -> Option<Mode> {
        self.status.as_ref().map(|s| s.mode)
    }

    pub fn busy(&self, request: &IpcRequest) -> bool {
        self.pending.contains(&std::mem::discriminant(request))
    }

    pub fn dirty(&self) -> bool {
        self.draft.is_some() && self.draft != self.saved
    }

    pub fn error(&mut self, text: impl Into<String>) {
        self.notice = Some((true, text.into()));
    }

    pub fn info(&mut self, text: impl Into<String>) {
        self.notice = Some((false, text.into()));
    }

    fn flush(&mut self) {
        for request in self.outbox.drain(..) {
            self.pending.insert(std::mem::discriminant(&request));
            self.client.send(request);
        }
    }

    fn load_config(&mut self, config: Config) {
        self.fields = Fields::from_config(&config);
        for (action, _, _) in HOTKEY_ACTIONS {
            let hotkey = hotkey_of(&config.hotkeys, action).to_string();
            self.outbox.push(IpcRequest::CheckHotkey { action, hotkey });
        }
        self.draft = Some(config.clone());
        self.saved = Some(config);
        self.save_error = None;
    }

    pub fn revert(&mut self) {
        if let Some(saved) = self.saved.clone() {
            self.load_config(saved);
        }
    }

    pub fn save(&mut self) {
        if let Some(draft) = &self.draft {
            self.save_error = None;
            self.outbox.push(IpcRequest::SetConfig {
                config: Box::new(draft.clone()),
            });
        }
    }

    pub fn start_agent(&mut self) {
        match system::start_agent() {
            Ok(()) => self.info("Starting the agent…"),
            Err(e) => self.error(format!("Could not start the agent: {e}")),
        }
    }

    fn handle(&mut self, msg: FromAgent) {
        match msg {
            FromAgent::Connected { agent_version } => {
                tracing::info!(%agent_version, "connected to the agent");
                self.link = AgentLink::Connected {
                    version: agent_version,
                };
                self.outbox.push(IpcRequest::GetStatus);
                self.outbox.push(IpcRequest::GetConfig);
            }
            FromAgent::Disconnected { reason } => {
                self.link = AgentLink::Down { reason };
                self.status = None;
            }
            FromAgent::Reply { request, result } => {
                self.pending.remove(&std::mem::discriminant(&request));
                match result {
                    Ok(response) => self.handle_reply(request, response),
                    Err(e) => self.error(format!("{}: {e}", what(&request))),
                }
            }
            FromAgent::Event(event) => self.handle_event(event),
        }
    }

    fn handle_reply(&mut self, request: IpcRequest, response: IpcResponse) {
        use IpcRequest as Q;
        use IpcResponse as R;
        match (request, response) {
            (_, R::Status(s)) => self.status = Some(s),
            (_, R::Config { config }) => {
                if self.dirty() {
                    // Keep the user's edits; the next save overwrites.
                    self.saved = Some(*config);
                } else {
                    self.load_config(*config);
                }
            }
            (Q::SetConfig { config }, R::Ok) => {
                self.saved = Some(*config);
                self.info("Saved. The agent uses the new settings now.");
            }
            (Q::SetConfig { .. }, R::Error { message, .. }) => {
                self.save_error = Some(message);
            }
            (Q::CheckHotkey { action, hotkey }, R::HotkeyCheck(check)) => {
                self.hotkey_checks.insert(action, (hotkey, check));
            }
            (_, R::Displays { displays }) => self.displays = Some(displays),
            (_, R::AudioDevices { devices }) => self.audio_devices = Some(devices),
            (_, R::TvDevices { devices }) => {
                if devices.is_empty() {
                    self.info("No TV found. Check that network debugging is on, or type the IP.");
                }
                self.tv_devices = Some(devices);
            }
            (Q::TvPair { ip }, R::TvPaired { mac }) => {
                self.fields.tv_ip = ip.to_string();
                if let Some(mac) = &mac {
                    self.fields.tv_mac = mac.clone();
                }
                if let Some(d) = &mut self.draft {
                    d.tv.enabled = true;
                }
                self.pair_result = Some(Ok(match mac {
                    Some(mac) => format!("Paired with {ip} (MAC {mac}). Press Save to keep it."),
                    None => format!(
                        "Paired with {ip}, but its MAC wasn't found: type it in for Wake-on-LAN. \
                         Press Save to keep it."
                    ),
                }));
            }
            (Q::TvPair { .. }, R::Error { message, .. }) => {
                self.pair_result = Some(Err(message));
            }
            (
                Q::TvCommand {
                    command: TvCommand::IrPower,
                },
                R::TvPower { .. },
            ) => {
                self.tv_test = Some("IR power toggle sent through the Broadlink.".into());
            }
            (Q::TvCommand { command }, R::TvPower { state }) => {
                self.tv_test = Some(format!("{command:?}: TV is {}", tv_name(state)));
                if let Some(s) = &mut self.status {
                    s.tv = state;
                }
            }
            (Q::TvCommand { command }, R::Error { message, .. }) => {
                self.tv_test = Some(format!("{command:?} failed: {message}"));
            }
            (_, R::Update(u)) => self.update = Some(u),
            (Q::IdentifyDisplays, R::Ok) => {
                self.info("Each screen shows its number for a few seconds.");
            }
            (request, R::Error { code, message }) => {
                self.error(format!("{}: {message} ({code:?})", what(&request)));
            }
            (_, R::Ok) => {}
            (request, response) => {
                tracing::warn!(?request, ?response, "unexpected response");
            }
        }
    }

    fn handle_event(&mut self, event: IpcEvent) {
        match event {
            IpcEvent::ModeChanged { mode } => {
                if let Some(s) = &mut self.status {
                    s.mode = mode;
                }
            }
            IpcEvent::ConfigReloaded => self.outbox.push(IpcRequest::GetConfig),
            IpcEvent::TvPowerChanged { state } => {
                if let Some(s) = &mut self.status {
                    s.tv = state;
                }
            }
            IpcEvent::UpdateAvailable { version } => {
                self.update = Some(UpdateStatus::Available { version });
            }
            IpcEvent::Error { message } => {
                if let Some(s) = &mut self.status {
                    s.last_error = Some(message.clone());
                }
                self.error(message);
            }
        }
    }

    /// Feeds key presses to the shortcut recorder and hides them from the
    /// widgets (so Tab doesn't move focus while recording).
    fn record_hotkey(&mut self, ctx: &egui::Context) {
        let Some(action) = self.recording else {
            return;
        };
        let got = ctx.input_mut(|i| {
            let mut got = None;
            i.events.retain(|e| match e {
                egui::Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    got = got.or_else(|| keys::record(*key, *modifiers));
                    false
                }
                egui::Event::Key { .. } | egui::Event::Text(_) => false,
                _ => true,
            });
            got
        });
        match got {
            None => {}
            Some(Recorded::Cancel) => self.recording = None,
            Some(Recorded::Hotkey(h)) => {
                self.recording = None;
                if let Some(d) = &mut self.draft {
                    *hotkey_mut(&mut d.hotkeys, action) = h;
                }
                self.outbox.push(IpcRequest::CheckHotkey {
                    action,
                    hotkey: h.to_string(),
                });
            }
        }
    }

    /// Left column: brand, page list, and the live status with the gaming
    /// mode buttons at the bottom.
    fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(18.0);
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(
                RichText::new("Ultimate")
                    .size(19.0)
                    .strong()
                    .color(theme::TEXT),
            );
            ui.add_space(-4.0);
            ui.label(
                RichText::new("Console")
                    .size(19.0)
                    .strong()
                    .color(theme::ACCENT),
            );
        });
        ui.horizontal(|ui| {
            ui.add_space(6.0);
            ui.label(RichText::new("Settings").color(theme::MUTED).size(12.5));
        });
        ui.add_space(14.0);
        for page in Page::ALL {
            if nav_item(ui, page, self.page == page).clicked() && self.page != page {
                self.page = page;
                // "Saved." belongs to the page it was said on.
                if matches!(self.notice, Some((false, _))) {
                    self.notice = None;
                }
            }
        }

        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(14.0);
            ui.vertical(|ui| self.status_box(ui));
        });
    }

    fn status_box(&mut self, ui: &mut egui::Ui) {
        let mut start_agent = false;
        egui::Frame::new()
            .fill(theme::CARD)
            .stroke(egui::Stroke::new(1.0_f32, theme::LINE))
            .corner_radius(10)
            .inner_margin(egui::Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                match &self.link {
                    AgentLink::Connecting => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Connecting…");
                        });
                    }
                    AgentLink::Down { .. } => {
                        theme::status(ui, theme::ERROR, "Agent not running");
                        let full = egui::vec2(ui.available_width(), 0.0);
                        start_agent = ui
                            .add(theme::primary("Start agent").min_size(full))
                            .clicked();
                    }
                    AgentLink::Connected { .. } => {
                        let (mode, tv) = match &self.status {
                            Some(s) => (Some(s.mode), Some(s.tv)),
                            None => (None, None),
                        };
                        let mode_color = match mode {
                            Some(Mode::Gaming) => theme::ACCENT,
                            Some(Mode::Entering | Mode::Exiting) => theme::WARN,
                            _ => theme::MUTED,
                        };
                        theme::status(ui, mode_color, mode.map_or("…", mode_name));
                        if let Some(tv) = tv {
                            let color = match tv {
                                TvPowerState::Awake => theme::ACCENT,
                                TvPowerState::Unreachable => theme::WARN,
                                _ => theme::MUTED,
                            };
                            theme::status(
                                ui,
                                color,
                                RichText::new(format!("TV {}", tv_name(tv))).color(theme::MUTED),
                            );
                        }
                        ui.add_space(2.0);
                        let full = egui::vec2(ui.available_width(), 0.0);
                        match mode {
                            Some(Mode::Desktop) => {
                                if ui
                                    .add(theme::primary("Enter gaming mode").min_size(full))
                                    .on_hover_text("Same as the gaming hotkey")
                                    .clicked()
                                {
                                    self.outbox.push(IpcRequest::EnterGaming);
                                }
                            }
                            Some(Mode::Gaming) => {
                                if ui
                                    .add(egui::Button::new("Exit gaming mode").min_size(full))
                                    .clicked()
                                {
                                    self.outbox.push(IpcRequest::ExitGaming);
                                }
                            }
                            _ => {
                                ui.spinner();
                            }
                        }
                        if ui
                            .add(egui::Button::new("Panic restore").min_size(full))
                            .on_hover_text(
                                "Put display, Explorer and audio back, whatever the state",
                            )
                            .clicked()
                        {
                            self.outbox.push(IpcRequest::PanicRestore);
                        }
                    }
                }
            });
        if start_agent {
            self.start_agent();
        }
    }

    /// Messages above every page: mock agent, agent down, last problem.
    fn banners(&mut self, ui: &mut egui::Ui) {
        if self.mock {
            theme::banner(ui, theme::WARN, |ui| {
                ui.label(RichText::new("Mock agent:").strong().color(theme::WARN));
                ui.label("nothing here touches the PC.");
            });
        }
        if let AgentLink::Down { reason } = &self.link {
            let reason = reason.clone();
            let mut start = false;
            theme::banner(ui, theme::ERROR, |ui| {
                ui.label(
                    RichText::new("The agent isn't reachable.")
                        .strong()
                        .color(theme::ERROR),
                );
                ui.label(format!("It normally starts with Windows ({reason})."));
                start = ui.button("Start agent").clicked();
            });
            if start {
                self.start_agent();
            }
        }
        if let Some(err) = self.status.as_ref().and_then(|s| s.last_error.clone()) {
            theme::banner(ui, theme::ERROR, |ui| {
                ui.label(RichText::new("Last problem:").strong().color(theme::ERROR));
                ui.label(err);
            });
        }
    }

    fn problems(&self) -> Vec<String> {
        let Some(d) = &self.draft else {
            return Vec::new();
        };
        let mut p = self.field_errors.clone();
        match d.validate() {
            Ok(()) => {}
            Err(uc_core::Error::ConfigInvalid(list)) => {
                p.extend(list.lines().map(str::to_string));
            }
            Err(e) => p.push(e.to_string()),
        }
        p
    }

    /// Bottom bar: only there when there is something to save or say.
    fn wants_save_bar(&self) -> bool {
        self.dirty()
            || self.notice.is_some()
            || self.save_error.is_some()
            || self.busy(&save_probe())
    }

    fn save_bar(&mut self, ui: &mut egui::Ui) {
        let problems = self.problems();
        ui.add_space(10.0);
        for p in &problems {
            ui.colored_label(theme::ERROR, p);
        }
        if let Some(e) = &self.save_error {
            ui.colored_label(theme::ERROR, format!("The agent refused to save: {e}"));
        }
        ui.horizontal(|ui| {
            if let Some((is_error, text)) = &self.notice {
                let color = if *is_error {
                    theme::ERROR
                } else {
                    theme::MUTED
                };
                ui.colored_label(color, text);
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.dirty() {
                    let can_save =
                        problems.is_empty() && self.connected() && !self.busy(&save_probe());
                    if ui
                        .add_enabled(can_save, theme::primary("Save changes"))
                        .clicked()
                    {
                        self.save();
                    }
                    if ui.button("Revert").clicked() {
                        self.revert();
                    }
                    ui.label(RichText::new("Unsaved changes").color(theme::WARN));
                }
                if self.busy(&save_probe()) {
                    ui.spinner();
                }
            });
        });
        ui.add_space(10.0);
    }
}

/// One entry of the page list.
fn nav_item(ui: &mut egui::Ui, page: Page, selected: bool) -> egui::Response {
    let size = egui::vec2(ui.available_width(), 34.0);
    let (rect, response) = ui.allocate_exact_size(size, egui::Sense::click());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        let hovered = response.hovered();
        if selected || hovered {
            let fill = if selected {
                theme::CARD
            } else {
                theme::CARD.gamma_multiply(0.6)
            };
            painter.rect_filled(rect, 8.0, fill);
        }
        if selected {
            let bar = egui::Rect::from_min_size(
                rect.left_top() + egui::vec2(0.0, 8.0),
                egui::vec2(3.0, rect.height() - 16.0),
            );
            painter.rect_filled(bar, 2.0, theme::ACCENT);
        }
        let color = if selected || hovered {
            theme::TEXT
        } else {
            theme::MUTED
        };
        let icon_color = if selected { theme::ACCENT } else { color };
        let y = rect.center().y;
        painter.text(
            egui::pos2(rect.left() + 24.0, y),
            egui::Align2::CENTER_CENTER,
            page.icon(),
            egui::FontId::proportional(15.0),
            icon_color,
        );
        painter.text(
            egui::pos2(rect.left() + 44.0, y),
            egui::Align2::LEFT_CENTER,
            page.title(),
            egui::FontId::proportional(14.5),
            color,
        );
    }
    response.on_hover_cursor(egui::CursorIcon::PointingHand)
}

fn save_probe() -> IpcRequest {
    IpcRequest::SetConfig {
        config: Box::default(),
    }
}

pub fn tv_name(state: TvPowerState) -> &'static str {
    match state {
        TvPowerState::Awake => "on",
        TvPowerState::Asleep => "asleep",
        TvPowerState::Unreachable => "not reachable",
        TvPowerState::NotConfigured => "not set up",
        TvPowerState::Unknown => "unknown",
    }
}

pub fn mode_name(mode: Mode) -> &'static str {
    match mode {
        Mode::Desktop => "Desktop",
        Mode::Entering => "Entering gaming mode…",
        Mode::Gaming => "Gaming",
        Mode::Exiting => "Leaving gaming mode…",
    }
}

/// Short name of a request for error messages.
fn what(request: &IpcRequest) -> &'static str {
    match request {
        IpcRequest::Hello { .. } => "Connect",
        IpcRequest::GetStatus => "Status",
        IpcRequest::GetConfig => "Load settings",
        IpcRequest::SetConfig { .. } => "Save",
        IpcRequest::CheckHotkey { .. } => "Shortcut check",
        IpcRequest::EnterGaming => "Enter gaming mode",
        IpcRequest::ExitGaming => "Exit gaming mode",
        IpcRequest::PanicRestore => "Panic restore",
        IpcRequest::ListDisplays => "List displays",
        IpcRequest::IdentifyDisplays => "Identify",
        IpcRequest::ListAudioDevices => "List audio devices",
        IpcRequest::TvDiscover => "Find TV",
        IpcRequest::TvPair { .. } => "Pair TV",
        IpcRequest::TvCommand { .. } => "TV test",
        IpcRequest::CheckForUpdates => "Check for updates",
        IpcRequest::SetUpdateToken { .. } => "Save token",
        IpcRequest::ClearUpdateToken => "Remove token",
        IpcRequest::Subscribe => "Subscribe",
        IpcRequest::Shutdown => "Stop agent",
    }
}

impl eframe::App for App {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        for msg in self.client.poll() {
            self.handle(msg);
        }
        // Leaving the page stops recording, so keys typed elsewhere aren't eaten.
        if self.page != Page::Hotkeys {
            self.recording = None;
        }
        self.record_hotkey(ctx);
        // "Saved." etc. is stale once the user edits again.
        if self.dirty() && matches!(self.notice, Some((false, _))) {
            self.notice = None;
        }

        egui::SidePanel::left("pages")
            .resizable(false)
            .exact_width(216.0)
            .show_separator_line(false)
            .frame(
                egui::Frame::new()
                    .fill(theme::SIDEBAR)
                    .inner_margin(egui::Margin::symmetric(12, 0)),
            )
            .show(ctx, |ui| self.sidebar(ui));
        if self.wants_save_bar() {
            egui::TopBottomPanel::bottom("save")
                .show_separator_line(false)
                .frame(
                    egui::Frame::new()
                        .fill(theme::CARD)
                        .stroke(egui::Stroke::new(1.0_f32, theme::LINE))
                        .inner_margin(egui::Margin::symmetric(28, 0)),
                )
                .show(ctx, |ui| self.save_bar(ui));
        }
        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(theme::BG))
            .show(ctx, |ui| {
                egui::ScrollArea::vertical()
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        egui::Frame::new()
                            .inner_margin(egui::Margin {
                                left: 32,
                                right: 32,
                                top: 26,
                                bottom: 20,
                            })
                            .show(ui, |ui| {
                                // Long lines are hard to read on a wide window.
                                ui.set_max_width(ui.available_width().min(760.0));
                                theme::page_header(ui, self.page.title(), self.page.blurb());
                                self.banners(ui);
                                self.page_ui(ui);
                            });
                    });
            });
        self.uninstall_dialog(ctx);

        if let Some(d) = &mut self.draft {
            self.field_errors = self.fields.apply(d);
        }
        self.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fields_roundtrip_through_config() {
        let mut c = Config::default();
        c.tv.ip = Some([192, 168, 1, 50].into());
        c.tv.mac = Some("A0:B1:C2:D3:E4:F5".into());
        c.tv.after_wake_commands = vec!["am start -a android.intent.action.MAIN".into()];
        c.steam.exe_path = Some(PathBuf::from(r"C:\Program Files (x86)\Steam\steam.exe"));
        let fields = Fields::from_config(&c);
        let mut back = Config::default();
        assert!(fields.apply(&mut back).is_empty());
        assert_eq!(back, c);
    }

    #[test]
    fn bad_fields_are_reported_and_keep_old_values() {
        let mut c = Config::default();
        c.tv.ip = Some([10, 0, 0, 2].into());
        let fields = Fields {
            tv_ip: "10.0.0.300".into(),
            tv_mac: "nope".into(),
            wol_address: "broadcast".into(),
            broadlink_ip: "rm4".into(),
            broadlink_packet: "zz".into(),
            after_wake: "  one \n\n two ".into(),
            steam_exe: "\"C:\\Steam\\steam.exe\"".into(),
            launch_args: String::new(),
        };
        let errors = fields.apply(&mut c);
        assert_eq!(errors.len(), 5, "{errors:?}");
        assert_eq!(c.tv.broadlink_packet, Config::default().tv.broadlink_packet);
        assert_eq!(c.tv.ip, Some([10, 0, 0, 2].into()));
        assert_eq!(c.tv.after_wake_commands, ["one", "two"]);
        assert_eq!(c.steam.exe_path, Some(PathBuf::from(r"C:\Steam\steam.exe")));
        assert!(c.steam.launch_args.is_empty());
    }
}
