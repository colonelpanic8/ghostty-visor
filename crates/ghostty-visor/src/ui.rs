use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;

use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use visor_core::{
    ConnectionState, ExitDisposition, HostEntry, ReconnectTracker, VisorConfig, build_host_argv,
    discover_hosts,
};

use crate::terminal::{ChildExit, TerminalSpec, TerminalWidget, base_background, create_terminal};

struct HostSlot {
    entry: HostEntry,
    row_button: gtk::Button,
    status_label: gtk::Label,
    status_dot: gtk::Box,
    shortcut_label: gtk::Label,
    page_overlay: gtk::Overlay,
    terminal_slot: gtk::Box,
    banner: gtk::Box,
    banner_label: gtk::Label,
    terminal: Option<TerminalWidget>,
    state: ConnectionState,
    tracker: ReconnectTracker,
    reconnect_timer: Option<glib::SourceId>,
}

struct AppController {
    config: VisorConfig,
    sidebar_list: gtk::Box,
    sidebar_box: gtk::Box,
    stack: gtk::Stack,
    css_provider: gtk::CssProvider,
    hosts: Vec<HostSlot>,
    host_indices: HashMap<String, usize>,
    active_index: Cell<usize>,
}

pub fn build_visor_window(app: &adw::Application, config: VisorConfig) -> gtk::ApplicationWindow {
    let window = gtk::ApplicationWindow::builder()
        .application(app)
        .title("dropdown")
        .decorated(false)
        .default_width(1280)
        .default_height(520)
        .build();
    window.add_css_class("visor-window");

    let css_provider = gtk::CssProvider::new();
    if let Some(display) = gtk::gdk::Display::default() {
        gtk::style_context_add_provider_for_display(
            &display,
            &css_provider,
            gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
        );
    }

    let root = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    root.set_hexpand(true);
    root.set_vexpand(true);

    let sidebar_box = gtk::Box::new(gtk::Orientation::Vertical, 0);
    sidebar_box.add_css_class("visor-sidebar");
    sidebar_box.set_width_request(config.sidebar_width);
    sidebar_box.set_hexpand(false);
    sidebar_box.set_vexpand(true);

    let sidebar_list = gtk::Box::new(gtk::Orientation::Vertical, 4);
    sidebar_list.add_css_class("visor-sidebar-list");
    sidebar_list.set_margin_top(8);
    sidebar_list.set_margin_bottom(8);
    sidebar_list.set_margin_start(6);
    sidebar_list.set_margin_end(6);

    let sidebar_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .child(&sidebar_list)
        .build();
    sidebar_box.append(&sidebar_scroll);

    // Subtle colored vertical accent strip separating sidebar and active terminal.
    let accent_bar = gtk::Box::new(gtk::Orientation::Vertical, 0);
    accent_bar.add_css_class("visor-accent-bar");
    accent_bar.set_width_request(config.accent_border_width);
    accent_bar.set_vexpand(true);

    let stack = gtk::Stack::new();
    stack.set_hexpand(true);
    stack.set_vexpand(true);
    stack.set_transition_type(gtk::StackTransitionType::None);

    let terminal_frame = gtk::Box::new(gtk::Orientation::Vertical, 0);
    terminal_frame.add_css_class("visor-terminal-frame");
    terminal_frame.set_hexpand(true);
    terminal_frame.set_vexpand(true);
    terminal_frame.append(&stack);

    root.append(&sidebar_box);
    root.append(&accent_bar);
    root.append(&terminal_frame);
    window.set_child(Some(&root));

    let controller = Rc::new(RefCell::new(AppController {
        config: config.clone(),
        sidebar_list,
        sidebar_box,
        stack,
        css_provider,
        hosts: Vec::new(),
        host_indices: HashMap::new(),
        active_index: Cell::new(0),
    }));

    // Initial discovery & host population.
    let initial_hosts = discover_hosts(&config);
    populate_or_update_hosts(&controller, initial_hosts);
    select_host(&controller, 0);

    // Periodic background Tailscale discovery so new hosts or online/offline changes
    // show up automatically without disturbing live terminal surfaces.
    {
        let ctrl_weak = Rc::downgrade(&controller);
        let cfg = config.clone();
        let interval = Duration::from_secs(config.refresh_interval_secs);
        glib::timeout_add_local(interval, move || {
            let Some(ctrl) = ctrl_weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let cfg_bg = cfg.clone();
            let (tx, rx) = std::sync::mpsc::channel();
            std::thread::spawn(move || {
                let hosts = discover_hosts(&cfg_bg);
                let _ = tx.send(hosts);
            });
            let ctrl_weak_inner = Rc::downgrade(&ctrl);
            glib::timeout_add_local(Duration::from_millis(50), move || match rx.try_recv() {
                Ok(hosts) => {
                    if let Some(ctrl) = ctrl_weak_inner.upgrade() {
                        populate_or_update_hosts(&ctrl, hosts);
                    }
                    glib::ControlFlow::Break
                }
                Err(std::sync::mpsc::TryRecvError::Empty) => glib::ControlFlow::Continue,
                Err(std::sync::mpsc::TryRecvError::Disconnected) => glib::ControlFlow::Break,
            });
            glib::ControlFlow::Continue
        });
    }

    // Window-level capture key shortcuts so switching hosts works even while typing.
    {
        let key_ctrl = gtk::EventControllerKey::new();
        key_ctrl.set_propagation_phase(gtk::PropagationPhase::Capture);
        let ctrl = controller.clone();
        key_ctrl.connect_key_pressed(move |_ec, keyval, _keycode, mods| {
            let clean = mods
                & (gtk::gdk::ModifierType::CONTROL_MASK
                    | gtk::gdk::ModifierType::ALT_MASK
                    | gtk::gdk::ModifierType::SHIFT_MASK
                    | gtk::gdk::ModifierType::SUPER_MASK);

            // Alt+1..9 -> jump to host 1..9
            if clean == gtk::gdk::ModifierType::ALT_MASK
                && let Some(digit) = keyval_to_digit(keyval)
            {
                let idx = digit - 1;
                let len = ctrl.borrow().hosts.len();
                if idx < len {
                    select_host(&ctrl, idx);
                    return glib::Propagation::Stop;
                }
            }

            // Ctrl+Alt+Up / K -> previous host; Ctrl+Alt+Down / J -> next host
            if clean == (gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK) {
                match keyval {
                    gtk::gdk::Key::Up | gtk::gdk::Key::k | gtk::gdk::Key::K => {
                        step_host(&ctrl, -1);
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::Down | gtk::gdk::Key::j | gtk::gdk::Key::J => {
                        step_host(&ctrl, 1);
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::r | gtk::gdk::Key::R => {
                        let idx = ctrl.borrow().active_index.get();
                        reconnect_host(&ctrl, idx);
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::m | gtk::gdk::Key::M => {
                        let c = ctrl.borrow();
                        let vis = !c.sidebar_box.is_visible();
                        c.sidebar_box.set_visible(vis);
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            // Ctrl+Shift+C / V / + / - / 0 -> terminal clipboard & font zoom
            if clean == (gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK)
            {
                let action = match keyval {
                    gtk::gdk::Key::C | gtk::gdk::Key::c => Some("copy_to_clipboard"),
                    gtk::gdk::Key::V | gtk::gdk::Key::v => Some("paste_from_clipboard"),
                    gtk::gdk::Key::plus | gtk::gdk::Key::equal => Some("increase_font_size:1"),
                    gtk::gdk::Key::underscore | gtk::gdk::Key::minus => {
                        Some("decrease_font_size:1")
                    }
                    gtk::gdk::Key::parenright | gtk::gdk::Key::_0 => Some("reset_font_size"),
                    _ => None,
                };
                if let Some(action) = action {
                    let c = ctrl.borrow();
                    let idx = c.active_index.get();
                    if let Some(slot) = c.hosts.get(idx)
                        && let Some(term) = &slot.terminal
                    {
                        term.perform_action(action);
                        return glib::Propagation::Stop;
                    }
                }
            }

            glib::Propagation::Proceed
        });
        window.add_controller(key_ctrl);
    }

    // Re-focus active Ghostty surface whenever the Hyprland visor window pops back up.
    {
        let ctrl = controller.clone();
        window.connect_is_active_notify(move |win| {
            if win.is_active() {
                let c = ctrl.borrow();
                let idx = c.active_index.get();
                if let Some(slot) = c.hosts.get(idx)
                    && let Some(term) = &slot.terminal
                {
                    term.focus();
                }
            }
        });
    }

    // Cleanly tear down all Ghostty surfaces on window close.
    {
        let ctrl = controller.clone();
        window.connect_close_request(move |_| {
            let mut c = ctrl.borrow_mut();
            for slot in &mut c.hosts {
                if let Some(timer) = slot.reconnect_timer.take() {
                    timer.remove();
                }
                if let Some(term) = slot.terminal.take() {
                    term.shutdown();
                }
            }
            glib::Propagation::Proceed
        });
    }

    window
}

fn keyval_to_digit(keyval: gtk::gdk::Key) -> Option<usize> {
    match keyval {
        gtk::gdk::Key::_1 => Some(1),
        gtk::gdk::Key::_2 => Some(2),
        gtk::gdk::Key::_3 => Some(3),
        gtk::gdk::Key::_4 => Some(4),
        gtk::gdk::Key::_5 => Some(5),
        gtk::gdk::Key::_6 => Some(6),
        gtk::gdk::Key::_7 => Some(7),
        gtk::gdk::Key::_8 => Some(8),
        gtk::gdk::Key::_9 => Some(9),
        _ => None,
    }
}

fn populate_or_update_hosts(ctrl: &Rc<RefCell<AppController>>, discovered: Vec<HostEntry>) {
    {
        let mut c = ctrl.borrow_mut();
        for entry in discovered {
            let key = entry.id.to_ascii_lowercase();
            if let Some(&idx) = c.host_indices.get(&key) {
                // Update live metadata (online/offline status) without touching live terminal.
                let slot = &mut c.hosts[idx];
                slot.entry.online = entry.online;
                slot.entry.os = entry.os;
                slot.entry.ssh_target = entry.ssh_target;
                update_slot_status_widgets(slot);
                continue;
            }

            let idx = c.hosts.len();
            let slot = create_host_slot(ctrl, entry, idx);
            c.sidebar_list.append(&slot.row_button);
            c.stack.add_named(&slot.page_overlay, Some(&slot.entry.id));
            c.host_indices.insert(key, idx);
            c.hosts.push(slot);
        }

        // Refresh shortcut badges (1..9).
        for (i, slot) in c.hosts.iter().enumerate() {
            if i < 9 {
                slot.shortcut_label.set_text(&format!("{}", i + 1));
                slot.shortcut_label.set_visible(true);
            } else {
                slot.shortcut_label.set_visible(false);
            }
        }
    }

    refresh_dynamic_css(ctrl);
}

fn create_host_slot(ctrl: &Rc<RefCell<AppController>>, entry: HostEntry, idx: usize) -> HostSlot {
    let row_button = gtk::Button::new();
    row_button.add_css_class("visor-host-row");
    row_button.add_css_class(&format!("visor-host-{idx}"));
    row_button.set_can_focus(false);
    row_button.set_hexpand(true);

    let row_inner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    row_inner.set_valign(gtk::Align::Center);

    let swatch = gtk::Box::new(gtk::Orientation::Vertical, 0);
    swatch.add_css_class("visor-host-swatch");
    swatch.add_css_class(&format!("visor-swatch-{idx}"));
    swatch.set_width_request(4);
    swatch.set_height_request(26);
    swatch.set_valign(gtk::Align::Center);

    let text_col = gtk::Box::new(gtk::Orientation::Vertical, 1);
    text_col.set_hexpand(true);
    text_col.set_valign(gtk::Align::Center);

    let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 6);
    let status_dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    status_dot.add_css_class("visor-status-dot");
    status_dot.set_width_request(7);
    status_dot.set_height_request(7);
    status_dot.set_valign(gtk::Align::Center);

    let name_label = gtk::Label::new(Some(&entry.label));
    name_label.add_css_class("visor-host-name");
    name_label.set_xalign(0.0);
    name_label.set_ellipsize(gtk::pango::EllipsizeMode::End);
    name_label.set_hexpand(true);

    title_row.append(&status_dot);
    title_row.append(&name_label);

    let status_label = gtk::Label::new(None);
    status_label.add_css_class("visor-host-sub");
    status_label.set_xalign(0.0);
    status_label.set_ellipsize(gtk::pango::EllipsizeMode::End);

    text_col.append(&title_row);
    text_col.append(&status_label);

    let shortcut_label = gtk::Label::new(None);
    shortcut_label.add_css_class("visor-host-key");
    shortcut_label.set_valign(gtk::Align::Center);

    row_inner.append(&swatch);
    row_inner.append(&text_col);
    row_inner.append(&shortcut_label);
    row_button.set_child(Some(&row_inner));

    {
        let ctrl_weak = Rc::downgrade(ctrl);
        row_button.connect_clicked(move |_| {
            if let Some(ctrl) = ctrl_weak.upgrade() {
                select_host(&ctrl, idx);
            }
        });
    }

    let terminal_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    terminal_slot.set_hexpand(true);
    terminal_slot.set_vexpand(true);

    let page_overlay = gtk::Overlay::new();
    page_overlay.set_hexpand(true);
    page_overlay.set_vexpand(true);
    page_overlay.set_child(Some(&terminal_slot));

    // Compact bottom-right status pill shown only when disconnected / reconnecting.
    let banner = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    banner.add_css_class("visor-status-banner");
    banner.set_halign(gtk::Align::End);
    banner.set_valign(gtk::Align::End);
    banner.set_margin_end(14);
    banner.set_margin_bottom(12);
    banner.set_visible(false);

    let banner_label = gtk::Label::new(None);
    banner_label.add_css_class("visor-status-banner-label");

    let reconnect_btn = gtk::Button::with_label("Reconnect");
    reconnect_btn.add_css_class("visor-reconnect-btn");
    reconnect_btn.set_can_focus(false);
    {
        let ctrl_weak = Rc::downgrade(ctrl);
        reconnect_btn.connect_clicked(move |_| {
            if let Some(ctrl) = ctrl_weak.upgrade() {
                reconnect_host(&ctrl, idx);
            }
        });
    }

    banner.append(&banner_label);
    banner.append(&reconnect_btn);
    page_overlay.add_overlay(&banner);

    let slot = HostSlot {
        entry,
        row_button,
        status_label,
        status_dot,
        shortcut_label,
        page_overlay,
        terminal_slot,
        banner,
        banner_label,
        terminal: None,
        state: ConnectionState::Idle,
        tracker: ReconnectTracker::default(),
        reconnect_timer: None,
    };
    update_slot_status_widgets(&slot);
    slot
}

fn step_host(ctrl: &Rc<RefCell<AppController>>, delta: isize) {
    let (len, cur) = {
        let c = ctrl.borrow();
        (c.hosts.len(), c.active_index.get())
    };
    if len == 0 {
        return;
    }
    let next = (cur as isize + delta).rem_euclid(len as isize) as usize;
    select_host(ctrl, next);
}

fn select_host(ctrl: &Rc<RefCell<AppController>>, idx: usize) {
    let needs_spawn = {
        let c = ctrl.borrow();
        if idx >= c.hosts.len() {
            return;
        }
        c.active_index.set(idx);
        for (i, slot) in c.hosts.iter().enumerate() {
            if i == idx {
                slot.row_button.add_css_class("visor-host-active");
            } else {
                slot.row_button.remove_css_class("visor-host-active");
            }
        }
        c.stack.set_visible_child_name(&c.hosts[idx].entry.id);
        c.hosts[idx].terminal.is_none()
    };

    refresh_dynamic_css(ctrl);

    if needs_spawn {
        spawn_host_terminal(ctrl, idx);
    }

    let ctrl_weak = Rc::downgrade(ctrl);
    glib::idle_add_local_once(move || {
        if let Some(ctrl) = ctrl_weak.upgrade() {
            let c = ctrl.borrow();
            if let Some(slot) = c.hosts.get(idx)
                && let Some(term) = &slot.terminal
            {
                term.focus();
            }
        }
    });
}

fn reconnect_host(ctrl: &Rc<RefCell<AppController>>, idx: usize) {
    {
        let mut c = ctrl.borrow_mut();
        let Some(slot) = c.hosts.get_mut(idx) else {
            return;
        };
        if let Some(timer) = slot.reconnect_timer.take() {
            timer.remove();
        }
        slot.tracker.reset();
        clear_slot_terminal(slot);
    }
    spawn_host_terminal(ctrl, idx);
    let c = ctrl.borrow();
    if c.active_index.get() == idx
        && let Some(slot) = c.hosts.get(idx)
        && let Some(term) = &slot.terminal
    {
        term.focus();
    }
}

fn clear_slot_terminal(slot: &mut HostSlot) {
    if let Some(term) = slot.terminal.take() {
        slot.terminal_slot.remove(term.widget());
        term.shutdown();
    }
}

fn spawn_host_terminal(ctrl: &Rc<RefCell<AppController>>, idx: usize) {
    let (entry, config) = {
        let mut c = ctrl.borrow_mut();
        let Some(slot) = c.hosts.get_mut(idx) else {
            return;
        };
        if let Some(timer) = slot.reconnect_timer.take() {
            timer.remove();
        }
        clear_slot_terminal(slot);
        slot.state = ConnectionState::Connected;
        slot.banner.set_visible(false);
        update_slot_status_widgets(slot);
        (slot.entry.clone(), c.config.clone())
    };

    let argv = match build_host_argv(&entry, &config) {
        Ok(argv) => argv,
        Err(err) => {
            eprintln!("ghostty-visor: invalid SSH target for {}: {err}", entry.id);
            let mut c = ctrl.borrow_mut();
            if let Some(slot) = c.hosts.get_mut(idx) {
                slot.state = ConnectionState::Disconnected { exit_code: None };
                slot.banner_label
                    .set_text(&format!("SSH config error: {err}"));
                slot.banner.set_visible(true);
                update_slot_status_widgets(slot);
            }
            return;
        }
    };

    let ctrl_weak = Rc::downgrade(ctrl);
    let term = create_terminal(TerminalSpec {
        argv,
        accent_color: entry.color,
        tint_strength: config.terminal_tint_strength,
        on_exit: Box::new(move |exit| {
            if let Some(ctrl) = ctrl_weak.upgrade() {
                handle_host_exit(&ctrl, idx, exit);
            }
        }),
    });

    let mut c = ctrl.borrow_mut();
    if let Some(slot) = c.hosts.get_mut(idx) {
        slot.terminal_slot.append(term.widget());
        slot.terminal = Some(term);
    }
}

fn handle_host_exit(ctrl: &Rc<RefCell<AppController>>, idx: usize, exit: Option<ChildExit>) {
    let exit_code = exit.map(|e| e.code);
    let runtime = exit.map(|e| e.runtime).unwrap_or(Duration::ZERO);

    let schedule_delay = {
        let mut c = ctrl.borrow_mut();
        let Some(slot) = c.hosts.get_mut(idx) else {
            return;
        };
        if slot.entry.is_local {
            // Respawn local shell immediately if exited so the visor stays usable.
            slot.state = ConnectionState::Disconnected { exit_code };
            slot.banner_label.set_text("Local shell exited");
            slot.banner.set_visible(true);
            update_slot_status_widgets(slot);
            return;
        }

        match slot.tracker.on_exit(exit_code, runtime) {
            ExitDisposition::ReconnectAfter(delay) => {
                let delay_secs = delay.as_secs();
                let attempt = slot.tracker.attempts();
                slot.state = ConnectionState::Reconnecting {
                    attempt,
                    delay_secs,
                };
                slot.banner_label
                    .set_text(&format!("Connection lost — retrying in {delay_secs}s"));
                slot.banner.set_visible(true);
                update_slot_status_widgets(slot);
                Some(delay)
            }
            ExitDisposition::StayDisconnected => {
                slot.state = ConnectionState::Disconnected { exit_code };
                let msg = match exit_code {
                    Some(0) | None => "Session ended".to_string(),
                    Some(code) => format!("Disconnected (exit {code})"),
                };
                slot.banner_label.set_text(&msg);
                slot.banner.set_visible(true);
                update_slot_status_widgets(slot);
                None
            }
        }
    };

    if let Some(delay) = schedule_delay {
        let ctrl_weak = Rc::downgrade(ctrl);
        let source_id = glib::timeout_add_local_once(delay, move || {
            if let Some(ctrl) = ctrl_weak.upgrade() {
                spawn_host_terminal(&ctrl, idx);
            }
        });
        let mut c = ctrl.borrow_mut();
        if let Some(slot) = c.hosts.get_mut(idx) {
            slot.reconnect_timer = Some(source_id);
        }
    }
}

fn update_slot_status_widgets(slot: &HostSlot) {
    slot.status_dot.remove_css_class("dot-connected");
    slot.status_dot.remove_css_class("dot-idle");
    slot.status_dot.remove_css_class("dot-reconnecting");
    slot.status_dot.remove_css_class("dot-offline");

    let text = if slot.entry.is_local {
        slot.status_dot.add_css_class("dot-connected");
        "local".to_string()
    } else {
        match slot.state {
            ConnectionState::Connected => {
                slot.status_dot.add_css_class("dot-connected");
                "connected".to_string()
            }
            ConnectionState::Reconnecting { delay_secs, .. } => {
                slot.status_dot.add_css_class("dot-reconnecting");
                format!("retrying ({delay_secs}s)")
            }
            ConnectionState::Disconnected { .. } => {
                slot.status_dot.add_css_class("dot-offline");
                "disconnected".to_string()
            }
            ConnectionState::Idle => {
                if slot.entry.online {
                    slot.status_dot.add_css_class("dot-idle");
                    slot.entry.os.clone().unwrap_or_else(|| "ready".to_string())
                } else {
                    slot.status_dot.add_css_class("dot-offline");
                    "offline".to_string()
                }
            }
        }
    };
    slot.status_label.set_text(&text);
}

fn refresh_dynamic_css(ctrl: &Rc<RefCell<AppController>>) {
    let c = ctrl.borrow();
    let active_idx = c.active_index.get();
    let active_color = c
        .hosts
        .get(active_idx)
        .map(|s| s.entry.color)
        .unwrap_or(visor_core::HOST_PALETTE[0]);

    let base_bg = base_background();
    let sidebar_bg = base_bg.to_css_rgba((c.config.background_opacity + 0.06).min(0.96));
    let frame_bg = base_bg
        .blend(active_color, c.config.terminal_tint_strength)
        .to_css_rgba(c.config.background_opacity);

    let mut css = format!(
        r#"
window.visor-window {{
    background-color: transparent;
}}
.visor-sidebar {{
    background-color: {sidebar_bg};
    border-right: 1px solid rgba(255, 255, 255, 0.06);
}}
.visor-accent-bar {{
    background-color: {active_hex};
    box-shadow: 0 0 12px {active_glow};
}}
.visor-terminal-frame {{
    background-color: {frame_bg};
    border-top: {border_w}px solid {active_hex};
}}
button.visor-host-row {{
    background: transparent;
    border: 1px solid transparent;
    border-radius: 7px;
    padding: 6px 8px 6px 6px;
    margin: 0;
    box-shadow: none;
    color: rgba(235, 240, 250, 0.78);
    transition: background-color 120ms ease, border-color 120ms ease;
}}
button.visor-host-row:hover {{
    background-color: rgba(255, 255, 255, 0.06);
    color: rgba(255, 255, 255, 0.95);
}}
.visor-host-swatch {{
    border-radius: 3px;
    opacity: 0.72;
}}
button.visor-host-active .visor-host-swatch {{
    opacity: 1.0;
}}
.visor-host-name {{
    font-weight: 600;
    font-size: 13px;
}}
.visor-host-sub {{
    font-size: 10.5px;
    opacity: 0.58;
}}
.visor-host-key {{
    font-size: 10.5px;
    font-weight: 600;
    opacity: 0.38;
    padding: 1px 5px;
    border-radius: 4px;
    background-color: rgba(255, 255, 255, 0.05);
}}
.visor-status-dot {{
    border-radius: 999px;
}}
.dot-connected {{
    background-color: #34d399;
}}
.dot-idle {{
    background-color: rgba(148, 163, 184, 0.55);
}}
.dot-reconnecting {{
    background-color: #fbbf24;
}}
.dot-offline {{
    background-color: rgba(148, 163, 184, 0.25);
}}
.visor-status-banner {{
    background-color: rgba(20, 22, 28, 0.92);
    border: 1px solid {active_border};
    border-radius: 8px;
    padding: 6px 10px;
}}
.visor-status-banner-label {{
    color: #f8fafc;
    font-size: 12px;
}}
button.visor-reconnect-btn {{
    background-color: {active_hex};
    color: #0b0e14;
    font-weight: 700;
    font-size: 11.5px;
    border-radius: 5px;
    padding: 3px 9px;
    border: none;
}}
"#,
        sidebar_bg = sidebar_bg,
        frame_bg = frame_bg,
        active_hex = active_color.to_hex(),
        active_glow = active_color.to_css_rgba(0.55),
        active_border = active_color.to_css_rgba(0.65),
        border_w = c.config.accent_border_width,
    );

    // Per-host dedicated swatch + active highlight styling!
    for (idx, slot) in c.hosts.iter().enumerate() {
        let color = slot.entry.color;
        css.push_str(&format!(
            r#"
.visor-swatch-{idx} {{
    background-color: {hex};
}}
button.visor-host-{idx}.visor-host-active {{
    background-color: {active_bg};
    border-color: {active_border};
    color: #ffffff;
}}
button.visor-host-{idx}.visor-host-active .visor-host-key {{
    background-color: {key_bg};
    color: #ffffff;
    opacity: 0.95;
}}
button.visor-host-{idx}.visor-host-active .dot-connected {{
    background-color: {hex};
}}
"#,
            hex = color.to_hex(),
            active_bg = color.to_css_rgba(0.24),
            active_border = color.to_css_rgba(0.70),
            key_bg = color.to_css_rgba(0.38),
        ));
    }

    c.css_provider.load_from_string(&css);
}
