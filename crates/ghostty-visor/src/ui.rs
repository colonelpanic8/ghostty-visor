mod picker;
mod sessions;
mod titles;

use picker::TabPicker;
use sessions::{SessionPanel, refresh_sessions};
use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Duration;
use titles::begin_rename;

use gtk4 as gtk;
use gtk4::glib;
use gtk4::prelude::*;
use libadwaita as adw;
use visor_core::titles::{Titles, title_key};
use visor_core::{
    ConnectionState, ExitDisposition, HostEntry, ReconnectTracker, Session, VisorConfig,
    build_host_argv_with_session, discover_hosts,
};

use crate::terminal::{
    ChildExit, TerminalSpec, TerminalWidget, TitleCallback, base_background, create_terminal,
};

struct TabSlot {
    slot_id: u64,
    stack_name: String,
    is_pinned: bool,
    entry: HostEntry,
    session: Option<Session>,
    attach_only: bool,
    row_container: gtk::Box,
    name_label: gtk::Label,
    editor: gtk::Entry,
    custom_title: Option<String>,
    live_title: Option<String>,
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
    titles: Titles,
    sidebar_box: gtk::Box,
    pinned_list: gtk::Box,
    tabs_list: gtk::Box,
    panel: SessionPanel,
    picker: TabPicker,
    new_tab_btn: gtk::Button,
    stack: gtk::Stack,
    css_provider: gtk::CssProvider,
    slots: Vec<TabSlot>,
    pinned_by_host: HashMap<String, u64>,
    active_slot_id: Cell<Option<u64>>,
    previous_slot_id: Cell<Option<u64>>,
    next_slot_id: Cell<u64>,
    next_tab_seq: Cell<u64>,
}

impl AppController {
    fn index_of(&self, slot_id: u64) -> Option<usize> {
        self.slots.iter().position(|s| s.slot_id == slot_id)
    }

    fn active_index(&self) -> Option<usize> {
        self.active_slot_id
            .get()
            .and_then(|id| self.index_of(id))
            .or_else(|| (!self.slots.is_empty()).then_some(0))
    }

    fn alloc_slot_id(&self) -> u64 {
        let id = self.next_slot_id.get();
        self.next_slot_id.set(id + 1);
        id
    }

    fn alloc_tab_seq(&self) -> u64 {
        let seq = self.next_tab_seq.get();
        self.next_tab_seq.set(seq + 1);
        seq
    }
}

pub fn build_visor_window(
    app: &adw::Application,
    config: VisorConfig,
    titles: Titles,
) -> gtk::ApplicationWindow {
    let mut win_builder = gtk::ApplicationWindow::builder()
        .application(app)
        .title("dropdown")
        .decorated(false);

    // Derive initial visor dimensions from the active monitor instead of
    // hardcoding a fixed resolution; Hyprland's scratchpad rules can still
    // override the final geometry.
    if let Some(display) = gtk::gdk::Display::default()
        && let Some(monitor) = display
            .monitors()
            .item(0)
            .and_downcast::<gtk::gdk::Monitor>()
    {
        let geom = monitor.geometry();
        if geom.width() > 0 && geom.height() > 0 {
            win_builder = win_builder
                .default_width(geom.width())
                .default_height((geom.height() / 2).max(320));
        }
    }

    let window = win_builder.build();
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

    let sidebar_content = gtk::Box::new(gtk::Orientation::Vertical, 4);
    sidebar_content.set_margin_top(8);
    sidebar_content.set_margin_bottom(8);
    sidebar_content.set_margin_start(6);
    sidebar_content.set_margin_end(6);

    // Pinned machines section header
    let pinned_header = gtk::Label::new(Some("MACHINES"));
    pinned_header.add_css_class("visor-section-label");
    pinned_header.set_xalign(0.0);
    pinned_header.set_margin_start(6);
    pinned_header.set_margin_bottom(2);

    let pinned_list = gtk::Box::new(gtk::Orientation::Vertical, 3);
    pinned_list.add_css_class("visor-pinned-list");

    // Subtle divider between pinned machines and ad-hoc tabs
    let divider = gtk::Separator::new(gtk::Orientation::Horizontal);
    divider.add_css_class("visor-section-divider");
    divider.set_margin_top(6);
    divider.set_margin_bottom(4);

    // Ad-hoc tabs section header with `+` button
    let tabs_header_row = gtk::Box::new(gtk::Orientation::Horizontal, 4);
    tabs_header_row.set_margin_start(6);
    tabs_header_row.set_margin_end(2);
    tabs_header_row.set_margin_bottom(2);

    let tabs_header_label = gtk::Label::new(Some("TABS"));
    tabs_header_label.add_css_class("visor-section-label");
    tabs_header_label.set_xalign(0.0);
    tabs_header_label.set_hexpand(true);
    tabs_header_label.set_valign(gtk::Align::Center);

    let new_tab_btn = gtk::Button::with_label("+");
    new_tab_btn.add_css_class("visor-new-tab-btn");
    new_tab_btn.set_can_focus(false);
    new_tab_btn.set_tooltip_text(Some("New tab on active host (Ctrl+Shift+T)"));

    tabs_header_row.append(&tabs_header_label);
    tabs_header_row.append(&new_tab_btn);

    let tabs_list = gtk::Box::new(gtk::Orientation::Vertical, 3);
    tabs_list.add_css_class("visor-tabs-list");

    sidebar_content.append(&pinned_header);
    sidebar_content.append(&pinned_list);
    sidebar_content.append(&divider);
    sidebar_content.append(&tabs_header_row);
    sidebar_content.append(&tabs_list);
    let panel = SessionPanel::new();
    sidebar_content.append(&panel.root);

    let sidebar_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vscrollbar_policy(gtk::PolicyType::Automatic)
        .vexpand(true)
        .child(&sidebar_content)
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

    let picker = TabPicker::new();
    let window_overlay = gtk::Overlay::new();
    window_overlay.set_hexpand(true);
    window_overlay.set_vexpand(true);
    window_overlay.set_child(Some(&root));
    window_overlay.add_overlay(&picker.backdrop);

    root.append(&sidebar_box);
    root.append(&accent_bar);
    root.append(&terminal_frame);
    window.set_child(Some(&window_overlay));

    let controller = Rc::new(RefCell::new(AppController {
        config: config.clone(),
        titles,
        sidebar_box,
        pinned_list,
        tabs_list,
        panel,
        picker,
        new_tab_btn: new_tab_btn.clone(),
        stack,
        css_provider,
        slots: Vec::new(),
        pinned_by_host: HashMap::new(),
        active_slot_id: Cell::new(None),
        previous_slot_id: Cell::new(None),
        next_slot_id: Cell::new(1),
        next_tab_seq: Cell::new(2),
    }));

    picker::connect_signals(&controller);

    // `+` button spawns a new ad-hoc tab on the currently active host.
    {
        let ctrl_weak = Rc::downgrade(&controller);
        new_tab_btn.connect_clicked(move |_| {
            if let Some(ctrl) = ctrl_weak.upgrade() {
                open_new_tab_for_active_host(&ctrl);
            }
        });
    }

    let weak = Rc::downgrade(&controller);
    controller.borrow().panel.refresh.connect_clicked(move |_| {
        if let Some(ctrl) = weak.upgrade() {
            refresh_sessions(&ctrl, true);
        }
    });

    // Initial discovery & pinned host population.
    let initial_hosts = discover_hosts(&config);
    populate_or_update_hosts(&controller, initial_hosts);
    let first_id = controller.borrow().slots.first().map(|s| s.slot_id);
    if let Some(id) = first_id {
        select_slot(&controller, id);
    }

    // Periodic background Tailscale discovery so new hosts or online/offline changes
    // show up automatically without disturbing live terminal surfaces.
    {
        let ctrl_weak = Rc::downgrade(&controller);
        let cfg = config.clone();
        let win = window.downgrade();
        let interval = Duration::from_secs(config.refresh_interval_secs);
        glib::timeout_add_local(interval, move || {
            let Some(ctrl) = ctrl_weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            if win.upgrade().is_some_and(|w| w.is_active())
                && ctrl.borrow().sidebar_box.is_visible()
            {
                refresh_sessions(&ctrl, true);
            }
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

    // Window-level capture key shortcuts so switching/tab actions work while typing.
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

            if ctrl.borrow().picker.is_open() {
                if clean.is_empty() {
                    match keyval {
                        gtk::gdk::Key::Escape => {
                            picker::close(&ctrl);
                            return glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::Down | gtk::gdk::Key::Tab => {
                            picker::move_selection(&ctrl, 1);
                            return glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::Up => {
                            picker::move_selection(&ctrl, -1);
                            return glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::Return | gtk::gdk::Key::KP_Enter => {
                            picker::confirm_selection(&ctrl);
                            return glib::Propagation::Stop;
                        }
                        _ => {}
                    }
                } else if clean == gtk::gdk::ModifierType::SHIFT_MASK
                    && matches!(keyval, gtk::gdk::Key::ISO_Left_Tab | gtk::gdk::Key::Tab)
                {
                    picker::move_selection(&ctrl, -1);
                    return glib::Propagation::Stop;
                } else if clean == gtk::gdk::ModifierType::CONTROL_MASK {
                    match keyval {
                        gtk::gdk::Key::g | gtk::gdk::Key::G => {
                            picker::close(&ctrl);
                            return glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::n | gtk::gdk::Key::N => {
                            picker::move_selection(&ctrl, 1);
                            return glib::Propagation::Stop;
                        }
                        gtk::gdk::Key::p | gtk::gdk::Key::P => {
                            picker::move_selection(&ctrl, -1);
                            return glib::Propagation::Stop;
                        }
                        _ => {}
                    }
                } else if (clean
                    == (gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK)
                    || clean
                        == (gtk::gdk::ModifierType::CONTROL_MASK
                            | gtk::gdk::ModifierType::ALT_MASK))
                    && matches!(keyval, gtk::gdk::Key::p | gtk::gdk::Key::P)
                {
                    picker::close(&ctrl);
                    return glib::Propagation::Stop;
                }
                return glib::Propagation::Proceed;
            }

            if ctrl
                .borrow()
                .slots
                .iter()
                .any(|s| WidgetExt::is_visible(&s.editor))
            {
                return glib::Propagation::Proceed;
            }

            // Alt+1..9 -> jump to sidebar slot 1..9 (pinned hosts then ad-hoc tabs)
            if clean == gtk::gdk::ModifierType::ALT_MASK
                && let Some(digit) = keyval_to_digit(keyval)
            {
                let idx = digit - 1;
                let target_id = ctrl.borrow().slots.get(idx).map(|s| s.slot_id);
                if let Some(id) = target_id {
                    select_slot(&ctrl, id);
                    return glib::Propagation::Stop;
                }
            }

            // Ctrl+Alt+Up/K, Down/J, R (reconnect), M (toggle sidebar), T (new tab)
            if clean == (gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::ALT_MASK) {
                match keyval {
                    gtk::gdk::Key::Up | gtk::gdk::Key::k | gtk::gdk::Key::K => {
                        step_slot(&ctrl, -1);
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::Down | gtk::gdk::Key::j | gtk::gdk::Key::J => {
                        step_slot(&ctrl, 1);
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::r | gtk::gdk::Key::R => {
                        let id = ctrl.borrow().active_slot_id.get();
                        if let Some(id) = id {
                            reconnect_slot(&ctrl, id);
                        }
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::m | gtk::gdk::Key::M => {
                        let c = ctrl.borrow();
                        c.sidebar_box.set_visible(!c.sidebar_box.is_visible());
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::t | gtk::gdk::Key::T => {
                        open_new_tab_for_active_host(&ctrl);
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::p | gtk::gdk::Key::P => {
                        picker::open(&ctrl);
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }
            }

            // Ctrl+Shift+T (new tab), Ctrl+Shift+W (close ad-hoc tab), clipboard & font zoom
            if clean == (gtk::gdk::ModifierType::CONTROL_MASK | gtk::gdk::ModifierType::SHIFT_MASK)
            {
                match keyval {
                    gtk::gdk::Key::T | gtk::gdk::Key::t => {
                        open_new_tab_for_active_host(&ctrl);
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::P | gtk::gdk::Key::p => {
                        picker::open(&ctrl);
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::R | gtk::gdk::Key::r => {
                        let id = ctrl.borrow().active_slot_id.get();
                        if let Some(id) = id {
                            begin_rename(&ctrl, id);
                        }
                        return glib::Propagation::Stop;
                    }
                    gtk::gdk::Key::W | gtk::gdk::Key::w => {
                        let active_ad_hoc = {
                            let c = ctrl.borrow();
                            c.active_index()
                                .and_then(|i| c.slots.get(i))
                                .filter(|s| !s.is_pinned)
                                .map(|s| s.slot_id)
                        };
                        if let Some(id) = active_ad_hoc {
                            close_ad_hoc_tab(&ctrl, id);
                            return glib::Propagation::Stop;
                        }
                        return glib::Propagation::Stop;
                    }
                    _ => {}
                }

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
                    if let Some(idx) = c.active_index()
                        && let Some(slot) = c.slots.get(idx)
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
                if ctrl.borrow().sidebar_box.is_visible() {
                    refresh_sessions(&ctrl, true);
                }
                let c = ctrl.borrow();
                if c.picker.is_open() {
                    c.picker.focus_entry();
                } else if let Some(idx) = c.active_index()
                    && let Some(slot) = c.slots.get(idx)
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
            for slot in &mut c.slots {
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
            if let Some(&slot_id) = c.pinned_by_host.get(&key) {
                if let Some(idx) = c.index_of(slot_id) {
                    let slot = &mut c.slots[idx];
                    slot.entry.online = entry.online;
                    slot.entry.os = entry.os;
                    slot.entry.ssh_target = entry.ssh_target;
                    update_slot_status_widgets(slot);
                }
                continue;
            }

            let slot_id = c.alloc_slot_id();
            let session = Session::for_host(&entry, &c.config, None);
            let slot = create_tab_slot(ctrl, &c.titles, slot_id, entry, true, session, false);
            c.pinned_list.append(&slot.row_container);
            c.stack
                .add_named(&slot.page_overlay, Some(&slot.stack_name));
            c.pinned_by_host.insert(key, slot_id);
            // Insert pinned hosts before any ad-hoc tabs so ordering matches visual layout.
            let insert_pos = c
                .slots
                .iter()
                .position(|s| !s.is_pinned)
                .unwrap_or(c.slots.len());
            c.slots.insert(insert_pos, slot);
        }

        refresh_shortcut_badges(&c);
    }

    refresh_dynamic_css(ctrl);
}

fn open_new_tab_for_active_host(ctrl: &Rc<RefCell<AppController>>) {
    let (entry, session) = {
        let c = ctrl.borrow();
        let Some(idx) = c.active_index() else { return };
        let entry = c.slots[idx].entry.clone();
        let session = loop {
            let name = format!("visor-tab-{}", c.alloc_tab_seq());
            let Some(candidate) = Session::for_host(&entry, &c.config, Some(&name)) else {
                break None;
            };
            if !c.panel.sessions.contains(&candidate)
                && !c
                    .slots
                    .iter()
                    .any(|s| s.entry.id == entry.id && s.session.as_ref() == Some(&candidate))
            {
                break Some(candidate);
            }
        };
        (entry, session)
    };
    open_tab(ctrl, entry, session, false);
}

fn open_tab(
    ctrl: &Rc<RefCell<AppController>>,
    entry: HostEntry,
    session: Option<Session>,
    attach_only: bool,
) {
    let slot_id = {
        let mut c = ctrl.borrow_mut();
        let slot_id = c.alloc_slot_id();
        let slot = create_tab_slot(ctrl, &c.titles, slot_id, entry, false, session, attach_only);
        c.tabs_list.append(&slot.row_container);
        c.stack
            .add_named(&slot.page_overlay, Some(&slot.stack_name));
        c.slots.push(slot);
        refresh_shortcut_badges(&c);
        slot_id
    };
    select_slot(ctrl, slot_id);
}

fn close_ad_hoc_tab(ctrl: &Rc<RefCell<AppController>>, slot_id: u64) {
    let next_to_select = {
        let mut c = ctrl.borrow_mut();
        let Some(idx) = c.index_of(slot_id) else {
            return;
        };
        if c.slots[idx].is_pinned {
            return;
        }
        let was_active = c.active_slot_id.get() == Some(slot_id);
        let mut slot = c.slots.remove(idx);
        if let Some(timer) = slot.reconnect_timer.take() {
            timer.remove();
        }
        clear_slot_terminal(&mut slot);
        c.tabs_list.remove(&slot.row_container);
        c.stack.remove(&slot.page_overlay);
        refresh_shortcut_badges(&c);

        if was_active {
            c.slots[..idx]
                .iter()
                .rev()
                .find(|s| s.entry.id == slot.entry.id)
                .map(|s| s.slot_id)
        } else {
            None
        }
    };

    if let Some(next_id) = next_to_select {
        select_slot(ctrl, next_id);
    } else {
        refresh_dynamic_css(ctrl);
    }
}

fn refresh_shortcut_badges(c: &AppController) {
    for (i, slot) in c.slots.iter().enumerate() {
        if i < 9 {
            slot.shortcut_label.set_text(&format!("{}", i + 1));
            slot.shortcut_label.set_visible(true);
        } else {
            slot.shortcut_label.set_visible(false);
        }
    }
}

fn create_tab_slot(
    ctrl: &Rc<RefCell<AppController>>,
    titles: &Titles,
    slot_id: u64,
    entry: HostEntry,
    is_pinned: bool,
    session: Option<Session>,
    attach_only: bool,
) -> TabSlot {
    let stack_name = if is_pinned {
        format!("pin-{}", entry.id)
    } else {
        format!("tab-{slot_id}")
    };

    let row_container = gtk::Box::new(gtk::Orientation::Horizontal, 2);
    row_container.add_css_class("visor-row-wrap");
    row_container.add_css_class(&format!("visor-slot-{slot_id}"));
    if is_pinned {
        row_container.add_css_class("visor-row-pinned");
    } else {
        row_container.add_css_class("visor-row-tab");
    }

    let row_button = gtk::Button::new();
    row_button.add_css_class("visor-host-row");
    row_button.set_can_focus(false);
    row_button.set_hexpand(true);

    let row_inner = gtk::Box::new(gtk::Orientation::Horizontal, 7);
    row_inner.set_valign(gtk::Align::Center);

    let swatch = gtk::Box::new(gtk::Orientation::Vertical, 0);
    swatch.add_css_class("visor-host-swatch");
    swatch.add_css_class(&format!("visor-swatch-{slot_id}"));
    swatch.set_width_request(4);
    swatch.set_height_request(if is_pinned { 16 } else { 24 });
    swatch.set_valign(gtk::Align::Center);

    let text_col = gtk::Box::new(gtk::Orientation::Vertical, 0);
    text_col.set_hexpand(true);
    text_col.set_valign(gtk::Align::Center);

    let title_row = gtk::Box::new(gtk::Orientation::Horizontal, 5);
    let status_dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    status_dot.add_css_class("visor-status-dot");
    status_dot.set_width_request(6);
    status_dot.set_height_request(6);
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
    if is_pinned {
        status_label.set_visible(false);
    }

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
                select_slot(&ctrl, slot_id);
            }
        });
    }

    row_container.append(&row_button);

    let editor = titles::install_editor(ctrl, slot_id, &row_button);
    row_container.append(&editor);

    if !is_pinned {
        let close_btn = gtk::Button::with_label("×");
        close_btn.add_css_class("visor-close-tab-btn");
        close_btn.set_can_focus(false);
        close_btn.set_valign(gtk::Align::Center);
        close_btn.set_tooltip_text(Some("Close tab (Ctrl+Shift+W)"));
        let ctrl_weak = Rc::downgrade(ctrl);
        close_btn.connect_clicked(move |_| {
            if let Some(ctrl) = ctrl_weak.upgrade() {
                close_ad_hoc_tab(&ctrl, slot_id);
            }
        });
        row_container.append(&close_btn);
    }

    let terminal_slot = gtk::Box::new(gtk::Orientation::Vertical, 0);
    terminal_slot.set_hexpand(true);
    terminal_slot.set_vexpand(true);

    let page_overlay = gtk::Overlay::new();
    page_overlay.set_hexpand(true);
    page_overlay.set_vexpand(true);
    page_overlay.set_child(Some(&terminal_slot));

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
                reconnect_slot(&ctrl, slot_id);
            }
        });
    }

    banner.append(&banner_label);
    banner.append(&reconnect_btn);
    page_overlay.add_overlay(&banner);

    let custom_title = title_key(&entry.id, is_pinned, session.as_ref())
        .and_then(|key| titles.get(&key).map(str::to_owned));
    let slot = TabSlot {
        slot_id,
        stack_name,
        is_pinned,
        entry,
        session,
        attach_only,
        editor,
        custom_title,
        live_title: None,
        row_container,
        name_label,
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
    titles::update_title(&slot);
    update_slot_status_widgets(&slot);
    slot
}

fn step_slot(ctrl: &Rc<RefCell<AppController>>, delta: isize) {
    let target_id = {
        let c = ctrl.borrow();
        let len = c.slots.len();
        if len == 0 {
            return;
        }
        let cur = c.active_index().unwrap_or(0);
        let next = (cur as isize + delta).rem_euclid(len as isize) as usize;
        c.slots[next].slot_id
    };
    select_slot(ctrl, target_id);
}

fn select_slot(ctrl: &Rc<RefCell<AppController>>, slot_id: u64) {
    let needs_spawn = {
        let c = ctrl.borrow();
        let Some(idx) = c.index_of(slot_id) else {
            return;
        };
        let prev = c.active_slot_id.get();
        if prev != Some(slot_id) {
            c.previous_slot_id.set(prev);
        }
        c.active_slot_id.set(Some(slot_id));
        sessions::update_session_labels(&c);
        for slot in &c.slots {
            if slot.slot_id == slot_id {
                slot.row_container.add_css_class("visor-host-active");
            } else {
                slot.row_container.remove_css_class("visor-host-active");
            }
        }
        let active = &c.slots[idx];
        c.new_tab_btn.set_tooltip_text(Some(&format!(
            "New tab on {} (Ctrl+Shift+T)",
            active.entry.label
        )));
        c.stack.set_visible_child_name(&active.stack_name);
        active.terminal.is_none()
    };

    refresh_dynamic_css(ctrl);

    refresh_sessions(ctrl, false);
    if needs_spawn {
        spawn_slot_terminal(ctrl, slot_id);
    }

    let ctrl_weak = Rc::downgrade(ctrl);
    glib::idle_add_local_once(move || {
        if let Some(ctrl) = ctrl_weak.upgrade() {
            let c = ctrl.borrow();
            if c.active_slot_id.get() == Some(slot_id)
                && !c.picker.is_open()
                && !c.slots.iter().any(|s| WidgetExt::is_visible(&s.editor))
                && let Some(idx) = c.index_of(slot_id)
                && let Some(term) = &c.slots[idx].terminal
            {
                term.focus();
            }
        }
    });
}

fn reconnect_slot(ctrl: &Rc<RefCell<AppController>>, slot_id: u64) {
    {
        let mut c = ctrl.borrow_mut();
        let Some(idx) = c.index_of(slot_id) else {
            return;
        };
        let slot = &mut c.slots[idx];
        if let Some(timer) = slot.reconnect_timer.take() {
            timer.remove();
        }
        slot.tracker.reset();
        clear_slot_terminal(slot);
    }
    spawn_slot_terminal(ctrl, slot_id);
    let c = ctrl.borrow();
    if c.active_slot_id.get() == Some(slot_id)
        && let Some(idx) = c.index_of(slot_id)
        && let Some(term) = &c.slots[idx].terminal
    {
        term.focus();
    }
}

fn clear_slot_terminal(slot: &mut TabSlot) {
    if let Some(term) = slot.terminal.take() {
        slot.terminal_slot.remove(term.widget());
        term.shutdown();
    }
}

fn spawn_slot_terminal(ctrl: &Rc<RefCell<AppController>>, slot_id: u64) {
    let (entry, session, attach_only, is_pinned, config) = {
        let mut c = ctrl.borrow_mut();
        let Some(idx) = c.index_of(slot_id) else {
            return;
        };
        let slot = &mut c.slots[idx];
        if let Some(timer) = slot.reconnect_timer.take() {
            timer.remove();
        }
        clear_slot_terminal(slot);
        slot.state = ConnectionState::Connected;
        slot.banner.set_visible(false);
        update_slot_status_widgets(slot);
        (
            slot.entry.clone(),
            slot.session.clone(),
            slot.attach_only,
            slot.is_pinned,
            c.config.clone(),
        )
    };

    let command = match &session {
        Some(session) if attach_only => session.attach_argv(&entry).map(Some),
        _ => build_host_argv_with_session(&entry, &config, session.as_ref().map(Session::name)),
    };
    let argv = match command {
        Ok(argv) => argv,
        Err(err) => {
            eprintln!("ghostty-visor: invalid SSH target for {}: {err}", entry.id);
            let mut c = ctrl.borrow_mut();
            if let Some(idx) = c.index_of(slot_id) {
                let slot = &mut c.slots[idx];
                slot.state = ConnectionState::Disconnected { exit_code: None };
                slot.banner_label
                    .set_text(&format!("SSH config error: {err}"));
                slot.banner.set_visible(true);
                update_slot_status_widgets(slot);
            }
            return;
        }
    };

    let on_title: Option<TitleCallback> = if !is_pinned {
        let ctrl_weak = Rc::downgrade(ctrl);
        Some(Box::new(move |title: &str| {
            if let Some(ctrl) = ctrl_weak.upgrade() {
                let mut c = ctrl.borrow_mut();
                if let Some(idx) = c.index_of(slot_id) {
                    let slot = &mut c.slots[idx];
                    slot.live_title = Some(title.into());
                    titles::update_title(slot);
                }
            }
        }))
    } else {
        None
    };

    let ctrl_weak = Rc::downgrade(ctrl);
    let term = create_terminal(TerminalSpec {
        argv,
        accent_color: entry.color,
        tint_strength: config.terminal_tint_strength,
        on_title,
        on_exit: Box::new(move |exit| {
            if let Some(ctrl) = ctrl_weak.upgrade() {
                handle_slot_exit(&ctrl, slot_id, exit);
            }
        }),
    });

    let mut c = ctrl.borrow_mut();
    if let Some(idx) = c.index_of(slot_id) {
        let slot = &mut c.slots[idx];
        slot.terminal_slot.append(term.widget());
        slot.terminal = Some(term);
    }
}

fn handle_slot_exit(ctrl: &Rc<RefCell<AppController>>, slot_id: u64, exit: Option<ChildExit>) {
    let exit_code = exit.map(|e| e.code);
    let runtime = exit.map(|e| e.runtime).unwrap_or(Duration::ZERO);

    let (should_close_tab, schedule_delay) = {
        let mut c = ctrl.borrow_mut();
        let Some(idx) = c.index_of(slot_id) else {
            return;
        };
        let slot = &mut c.slots[idx];

        // Clean exit of an ad-hoc local shell closes the tab automatically.
        if !slot.is_pinned && slot.entry.is_local && matches!(exit_code, Some(0) | None) {
            (true, None)
        } else if slot.entry.is_local {
            slot.state = ConnectionState::Disconnected { exit_code };
            slot.banner_label.set_text("Local shell exited");
            slot.banner.set_visible(true);
            update_slot_status_widgets(slot);
            (false, None)
        } else {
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
                    (false, Some(delay))
                }
                ExitDisposition::StayDisconnected => {
                    if !slot.is_pinned && matches!(exit_code, Some(0) | None) {
                        (true, None)
                    } else {
                        slot.state = ConnectionState::Disconnected { exit_code };
                        let msg = match exit_code {
                            Some(0) | None => "Session ended".to_string(),
                            Some(code) => format!("Disconnected (exit {code})"),
                        };
                        slot.banner_label.set_text(&msg);
                        slot.banner.set_visible(true);
                        update_slot_status_widgets(slot);
                        (false, None)
                    }
                }
            }
        }
    };

    if should_close_tab {
        close_ad_hoc_tab(ctrl, slot_id);
        return;
    }

    if let Some(delay) = schedule_delay {
        let ctrl_weak = Rc::downgrade(ctrl);
        let source_id = glib::timeout_add_local_once(delay, move || {
            if let Some(ctrl) = ctrl_weak.upgrade() {
                spawn_slot_terminal(&ctrl, slot_id);
            }
        });
        let mut c = ctrl.borrow_mut();
        if let Some(idx) = c.index_of(slot_id) {
            c.slots[idx].reconnect_timer = Some(source_id);
        }
    }
}

fn update_slot_status_widgets(slot: &TabSlot) {
    slot.status_dot.remove_css_class("dot-connected");
    slot.status_dot.remove_css_class("dot-idle");
    slot.status_dot.remove_css_class("dot-reconnecting");
    slot.status_dot.remove_css_class("dot-offline");

    let text = if !slot.is_pinned {
        match slot.state {
            ConnectionState::Connected => {
                slot.status_dot.add_css_class("dot-connected");
                if slot.entry.is_local {
                    "local".to_string()
                } else {
                    slot.entry.label.clone()
                }
            }
            ConnectionState::Reconnecting { delay_secs, .. } => {
                slot.status_dot.add_css_class("dot-reconnecting");
                format!("{} · retry {delay_secs}s", slot.entry.label)
            }
            ConnectionState::Disconnected { .. } => {
                slot.status_dot.add_css_class("dot-offline");
                format!("{} · closed", slot.entry.label)
            }
            ConnectionState::Idle => {
                slot.status_dot.add_css_class("dot-idle");
                slot.entry.label.clone()
            }
        }
    } else if slot.entry.is_local {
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
    if slot.is_pinned && slot.custom_title.is_some() {
        slot.status_label.set_text(&slot.entry.label);
    } else if let Some(session) = &slot.session
        && !slot.is_pinned
        && slot.state == ConnectionState::Connected
    {
        slot.status_label
            .set_text(&format!("{text} · {}", session.kind()));
    } else {
        slot.status_label.set_text(&text);
    }
    slot.row_container.set_tooltip_text(Some(&format!(
        "{} · {text}\nRight-click to rename · Ctrl+Shift+R",
        slot.entry.label
    )));
}

fn refresh_dynamic_css(ctrl: &Rc<RefCell<AppController>>) {
    let c = ctrl.borrow();
    let active_color = c
        .active_index()
        .and_then(|i| c.slots.get(i))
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
    border-radius: 0;
    box-shadow: none;
    outline: none;
    margin: 0;
    padding: 0;
}}
.visor-sidebar {{
    background-color: {sidebar_bg};
    border-right: 1px solid rgba(255, 255, 255, 0.06);
}}
.visor-section-label {{
    font-size: 10px;
    font-weight: 700;
    letter-spacing: 0.08em;
    color: rgba(203, 213, 225, 0.45);
}}
.visor-section-divider {{
    background-color: rgba(255, 255, 255, 0.08);
    min-height: 1px;
}}
button.visor-new-tab-btn {{
    min-width: 22px;
    min-height: 20px;
    padding: 0 6px;
    border-radius: 5px;
    background-color: rgba(255, 255, 255, 0.06);
    color: rgba(226, 232, 240, 0.85);
    border: 1px solid rgba(255, 255, 255, 0.08);
    font-weight: 700;
    font-size: 13px;
    box-shadow: none;
}}
button.visor-new-tab-btn:hover {{
    background-color: {active_bg_soft};
    border-color: {active_border};
    color: #ffffff;
}}
.visor-session-host {{
    color: {active_hex};
    font-size: 11px;
    font-weight: 600;
}}
button.visor-session {{
    padding: 3px 6px;
    min-height: 20px;
    font-size: 12px;
}}
button.visor-session:hover {{
    background: {active_bg_soft};
}}
.visor-session .visor-host-key {{
    color: {active_hex};
    opacity: 0.88;
}}
entry.visor-title-entry {{
    font-size: 12px;
    min-height: 26px;
    padding: 0 5px;
}}
.visor-accent-bar {{
    background-color: {active_hex};
    box-shadow: 0 0 12px {active_glow};
}}
.visor-terminal-frame {{
    background-color: {frame_bg};
    border-top: {border_w}px solid {active_hex};
}}
.visor-row-wrap {{
    border: 1px solid transparent;
    border-radius: 7px;
    transition: background-color 120ms ease, border-color 120ms ease;
}}
.visor-row-wrap:hover {{
    background-color: rgba(255, 255, 255, 0.06);
}}
.visor-row-pinned button.visor-host-row {{
    padding: 3px 6px 3px 5px;
}}
button.visor-host-row {{
    background: transparent;
    border: none;
    border-radius: 7px;
    padding: 5px 6px 5px 5px;
    margin: 0;
    box-shadow: none;
    color: rgba(235, 240, 250, 0.78);
}}
button.visor-host-row:hover {{
    color: rgba(255, 255, 255, 0.95);
}}
button.visor-close-tab-btn {{
    min-width: 18px;
    min-height: 18px;
    padding: 0 4px;
    margin-right: 4px;
    background: transparent;
    border: none;
    box-shadow: none;
    border-radius: 4px;
    color: rgba(226, 232, 240, 0.45);
    font-size: 13px;
    font-weight: 600;
}}
button.visor-close-tab-btn:hover {{
    background-color: rgba(255, 255, 255, 0.12);
    color: #ffffff;
}}
.visor-host-swatch {{
    border-radius: 3px;
    opacity: 0.72;
}}
.visor-host-active .visor-host-swatch {{
    opacity: 1.0;
}}
.visor-host-name {{
    font-weight: 600;
    font-size: 12.5px;
}}
.visor-host-sub {{
    font-size: 10px;
    opacity: 0.56;
}}
.visor-host-key {{
    font-size: 10px;
    font-weight: 600;
    opacity: 0.36;
    padding: 1px 4px;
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
.visor-picker-backdrop {{
    background-color: rgba(8, 10, 14, 0.45);
}}
.visor-picker-card {{
    background-color: rgba(18, 21, 28, 0.96);
    border: 1px solid {active_border};
    border-radius: 10px;
    padding: 10px;
    box-shadow: 0 14px 36px rgba(0, 0, 0, 0.55);
}}
entry.visor-picker-entry {{
    background-color: rgba(255, 255, 255, 0.06);
    color: #f8fafc;
    border: 1px solid rgba(255, 255, 255, 0.12);
    border-radius: 6px;
    padding: 4px 10px;
    font-size: 13px;
    min-height: 30px;
}}
entry.visor-picker-entry:focus {{
    border-color: {active_hex};
}}
.visor-picker-count {{
    font-size: 11px;
    color: rgba(203, 213, 225, 0.55);
    padding: 0 4px;
}}
list.visor-picker-list {{
    background-color: transparent;
}}
list.visor-picker-list row.visor-picker-row {{
    border-radius: 6px;
    border: 1px solid transparent;
    padding: 1px 2px;
    margin: 1px 0;
    background-color: transparent;
    color: rgba(235, 240, 250, 0.85);
}}
list.visor-picker-list row.visor-picker-row:hover {{
    background-color: rgba(255, 255, 255, 0.06);
}}
list.visor-picker-list row.visor-picker-row:selected {{
    background-color: {active_bg_soft};
    border-color: {active_border};
    color: #ffffff;
}}
.visor-picker-title {{
    font-size: 13px;
    font-weight: 600;
}}
.visor-picker-sub {{
    font-size: 10.5px;
    color: rgba(203, 213, 225, 0.62);
}}
.visor-picker-current {{
    font-size: 10px;
    font-weight: 600;
    color: {active_hex};
    padding: 1px 5px;
    border-radius: 4px;
    background-color: rgba(255, 255, 255, 0.06);
}}
.visor-picker-session-swatch {{
    background-color: {active_hex};
}}
.visor-picker-empty {{
    font-size: 12px;
    color: rgba(203, 213, 225, 0.55);
    padding: 12px 6px;
}}
.visor-picker-hint {{
    font-size: 10px;
    color: rgba(203, 213, 225, 0.45);
    padding: 2px 4px 0 4px;
}}
"#,
        sidebar_bg = sidebar_bg,
        frame_bg = frame_bg,
        active_hex = active_color.to_hex(),
        active_glow = active_color.to_css_rgba(0.55),
        active_border = active_color.to_css_rgba(0.65),
        active_bg_soft = active_color.to_css_rgba(0.24),
        border_w = c.config.accent_border_width,
    );

    // Per-slot dedicated swatch + active highlight styling.
    for slot in &c.slots {
        let slot_id = slot.slot_id;
        let color = slot.entry.color;
        css.push_str(&format!(
            r#"
.visor-swatch-{slot_id} {{
    background-color: {hex};
}}
.visor-slot-{slot_id}.visor-host-active {{
    background-color: {active_bg};
    border-color: {active_border};
}}
.visor-slot-{slot_id}.visor-host-active button.visor-host-row {{
    color: #ffffff;
}}
.visor-slot-{slot_id}.visor-host-active .visor-host-key {{
    background-color: {key_bg};
    color: #ffffff;
    opacity: 0.95;
}}
.visor-slot-{slot_id}.visor-host-active .dot-connected {{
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
