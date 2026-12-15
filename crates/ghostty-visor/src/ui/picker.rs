use super::*;
use visor_core::{PickerCandidate, PickerTarget, filter_candidates};

pub(super) struct TabPicker {
    pub(super) backdrop: gtk::Box,
    card: gtk::Box,
    entry: gtk::Entry,
    count_label: gtk::Label,
    scroll: gtk::ScrolledWindow,
    list: gtk::ListBox,
    empty_label: gtk::Label,
    candidates: Vec<PickerCandidate>,
    visible_indices: Vec<usize>,
    selected_pos: Option<usize>,
    updating: bool,
}

impl TabPicker {
    pub(super) fn new() -> Self {
        let backdrop = gtk::Box::new(gtk::Orientation::Vertical, 0);
        backdrop.add_css_class("visor-picker-backdrop");
        backdrop.set_hexpand(true);
        backdrop.set_vexpand(true);
        backdrop.set_visible(false);

        let card = gtk::Box::new(gtk::Orientation::Vertical, 6);
        card.add_css_class("visor-picker-card");
        card.set_halign(gtk::Align::Center);
        card.set_valign(gtk::Align::Start);
        card.set_margin_top(20);
        card.set_width_request(540);

        let input_row = gtk::Box::new(gtk::Orientation::Horizontal, 8);
        input_row.add_css_class("visor-picker-input-row");

        let entry = gtk::Entry::builder()
            .hexpand(true)
            .placeholder_text("Switch tab, machine, or session…")
            .build();
        entry.add_css_class("visor-picker-entry");

        let count_label = gtk::Label::new(None);
        count_label.add_css_class("visor-picker-count");
        count_label.set_valign(gtk::Align::Center);

        input_row.append(&entry);
        input_row.append(&count_label);

        let list = gtk::ListBox::new();
        list.add_css_class("visor-picker-list");
        list.set_selection_mode(gtk::SelectionMode::Single);
        list.set_activate_on_single_click(true);
        list.set_can_focus(false);

        let scroll = gtk::ScrolledWindow::builder()
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(280)
            .child(&list)
            .build();
        scroll.add_css_class("visor-picker-scroll");

        let empty_label = gtk::Label::new(Some("No matching tabs or sessions"));
        empty_label.add_css_class("visor-picker-empty");
        empty_label.set_visible(false);

        let hint_label = gtk::Label::new(Some(
            "↑/↓ or C-p/C-n move · Enter switch · Esc or C-g cancel",
        ));
        hint_label.add_css_class("visor-picker-hint");
        hint_label.set_xalign(0.0);

        card.append(&input_row);
        card.append(&scroll);
        card.append(&empty_label);
        card.append(&hint_label);
        backdrop.append(&card);

        Self {
            backdrop,
            card,
            entry,
            count_label,
            scroll,
            list,
            empty_label,
            candidates: Vec::new(),
            visible_indices: Vec::new(),
            selected_pos: None,
            updating: false,
        }
    }

    pub(super) fn is_open(&self) -> bool {
        self.backdrop.is_visible()
    }

    pub(super) fn focus_entry(&self) {
        self.entry.grab_focus();
    }
}

pub(super) fn connect_signals(ctrl: &Rc<RefCell<AppController>>) {
    let (backdrop, card, entry, list) = {
        let c = ctrl.borrow();
        (
            c.picker.backdrop.clone(),
            c.picker.card.clone(),
            c.picker.entry.clone(),
            c.picker.list.clone(),
        )
    };

    // Click on backdrop outside card closes the picker.
    let backdrop_click = gtk::GestureClick::new();
    let weak = Rc::downgrade(ctrl);
    let card_ref = card.clone();
    backdrop_click.connect_released(move |_, _, x, y| {
        let Some(ctrl) = weak.upgrade() else { return };
        let inside_card = card_ref
            .compute_bounds(&ctrl.borrow().picker.backdrop)
            .is_some_and(|b| b.contains_point(&gtk::graphene::Point::new(x as f32, y as f32)));
        if !inside_card {
            close(&ctrl);
        }
    });
    backdrop.add_controller(backdrop_click);

    // Filter live as the user types.
    let weak = Rc::downgrade(ctrl);
    entry.connect_changed(move |entry| {
        let Some(ctrl) = weak.upgrade() else { return };
        if ctrl.borrow().picker.updating {
            return;
        }
        let query = entry.text().to_string();
        refilter(&ctrl, &query, None);
    });

    // Clicking a row switches to that candidate immediately.
    let weak = Rc::downgrade(ctrl);
    list.connect_row_activated(move |_, row| {
        let Some(ctrl) = weak.upgrade() else { return };
        let idx = row.index();
        if idx >= 0 {
            activate_position(&ctrl, idx as usize);
        }
    });
}

pub(super) fn open(ctrl: &Rc<RefCell<AppController>>) {
    let (candidates, initial_target) = {
        let c = ctrl.borrow();
        let candidates = collect_candidates(&c);
        let prev = c
            .previous_slot_id
            .get()
            .filter(|id| c.index_of(*id).is_some())
            .map(PickerTarget::Slot);
        (candidates, prev)
    };

    {
        let mut c = ctrl.borrow_mut();
        c.picker.candidates = candidates;
        c.picker.updating = true;
        c.picker.entry.set_text("");
        c.picker.updating = false;
        c.picker.backdrop.set_visible(true);
    }

    refilter(ctrl, "", initial_target.as_ref());

    let c = ctrl.borrow();
    c.picker.entry.grab_focus();
}

pub(super) fn close(ctrl: &Rc<RefCell<AppController>>) {
    let c = ctrl.borrow();
    if !c.picker.is_open() {
        return;
    }
    c.picker.backdrop.set_visible(false);
    if let Some(idx) = c.active_index()
        && let Some(slot) = c.slots.get(idx)
        && let Some(term) = &slot.terminal
    {
        term.focus();
    }
}

pub(super) fn move_selection(ctrl: &Rc<RefCell<AppController>>, delta: isize) {
    let mut c = ctrl.borrow_mut();
    let count = c.picker.visible_indices.len();
    if count == 0 {
        return;
    }
    let current = c.picker.selected_pos.unwrap_or(0) as isize;
    let next = (current + delta).rem_euclid(count as isize) as usize;
    select_row(&mut c.picker, next);
}

pub(super) fn confirm_selection(ctrl: &Rc<RefCell<AppController>>) {
    let pos = {
        let c = ctrl.borrow();
        if c.picker.visible_indices.is_empty() {
            None
        } else {
            Some(c.picker.selected_pos.unwrap_or(0))
        }
    };
    if let Some(pos) = pos {
        activate_position(ctrl, pos);
    }
}

fn activate_position(ctrl: &Rc<RefCell<AppController>>, pos: usize) {
    let target = {
        let c = ctrl.borrow();
        c.picker
            .visible_indices
            .get(pos)
            .and_then(|&cand_idx| c.picker.candidates.get(cand_idx))
            .map(|cand| cand.target.clone())
    };

    close(ctrl);

    match target {
        Some(PickerTarget::Slot(slot_id)) => select_slot(ctrl, slot_id),
        Some(PickerTarget::Session { host_id, session }) => {
            sessions::open_session(ctrl, &host_id, &session);
        }
        None => {}
    }
}

fn refilter(
    ctrl: &Rc<RefCell<AppController>>,
    query: &str,
    preferred_target: Option<&PickerTarget>,
) {
    let mut c = ctrl.borrow_mut();
    let picker = &mut c.picker;
    let total = picker.candidates.len();
    let matches = filter_candidates(&picker.candidates, query);

    while let Some(child) = picker.list.first_child() {
        picker.list.remove(&child);
    }

    picker.visible_indices = matches.iter().map(|m| m.index).collect();
    picker
        .count_label
        .set_text(&format!("{} / {}", picker.visible_indices.len(), total));

    let empty = picker.visible_indices.is_empty();
    picker.empty_label.set_visible(empty);
    picker.scroll.set_visible(!empty);

    for &cand_idx in &picker.visible_indices {
        let cand = &picker.candidates[cand_idx];
        let row = build_candidate_row(cand);
        picker.list.append(&row);
    }

    if empty {
        picker.selected_pos = None;
        return;
    }

    let initial_pos = preferred_target
        .and_then(|target| {
            picker
                .visible_indices
                .iter()
                .position(|&cand_idx| &picker.candidates[cand_idx].target == target)
        })
        .unwrap_or(0);
    select_row(picker, initial_pos);
}

fn select_row(picker: &mut TabPicker, pos: usize) {
    picker.selected_pos = Some(pos);
    let Some(row) = picker.list.row_at_index(pos as i32) else {
        return;
    };
    picker.list.select_row(Some(&row));

    let vadj = picker.scroll.vadjustment();
    if let Some(bounds) = row.compute_bounds(&picker.list) {
        let top = f64::from(bounds.y());
        let bottom = top + f64::from(bounds.height());
        let current = vadj.value();
        let page = vadj.page_size();
        if page > 0.0 {
            if top < current {
                vadj.set_value(top);
            } else if bottom > current + page {
                vadj.set_value((bottom - page).max(0.0));
            }
        }
    }
}

fn build_candidate_row(cand: &PickerCandidate) -> gtk::ListBoxRow {
    let row = gtk::ListBoxRow::new();
    row.add_css_class("visor-picker-row");
    row.set_can_focus(false);

    let hbox = gtk::Box::new(gtk::Orientation::Horizontal, 8);
    hbox.set_margin_start(6);
    hbox.set_margin_end(6);
    hbox.set_margin_top(4);
    hbox.set_margin_bottom(4);

    let swatch = gtk::Box::new(gtk::Orientation::Vertical, 0);
    swatch.add_css_class("visor-host-swatch");
    match cand.target {
        PickerTarget::Slot(slot_id) => swatch.add_css_class(&format!("visor-swatch-{slot_id}")),
        PickerTarget::Session { .. } => swatch.add_css_class("visor-picker-session-swatch"),
    }
    swatch.set_width_request(4);
    swatch.set_vexpand(true);

    let text_box = gtk::Box::new(gtk::Orientation::Vertical, 1);
    text_box.set_hexpand(true);

    let title = gtk::Label::new(Some(&cand.title));
    title.add_css_class("visor-picker-title");
    title.set_xalign(0.0);
    title.set_ellipsize(gtk::pango::EllipsizeMode::End);

    let subtitle = gtk::Label::new(Some(&cand.subtitle));
    subtitle.add_css_class("visor-picker-sub");
    subtitle.set_xalign(0.0);
    subtitle.set_ellipsize(gtk::pango::EllipsizeMode::End);

    text_box.append(&title);
    text_box.append(&subtitle);

    hbox.append(&swatch);
    hbox.append(&text_box);

    if cand.is_active {
        let current = gtk::Label::new(Some("current"));
        current.add_css_class("visor-picker-current");
        current.set_valign(gtk::Align::Center);
        hbox.append(&current);
    }

    if let Some(badge_text) = &cand.badge {
        let badge = gtk::Label::new(Some(badge_text));
        badge.add_css_class("visor-host-key");
        badge.set_valign(gtk::Align::Center);
        hbox.append(&badge);
    }

    let dot = gtk::Box::new(gtk::Orientation::Horizontal, 0);
    dot.add_css_class("visor-status-dot");
    dot.add_css_class(if cand.is_connected {
        "dot-connected"
    } else {
        "dot-idle"
    });
    dot.set_size_request(6, 6);
    dot.set_valign(gtk::Align::Center);
    hbox.append(&dot);

    row.set_child(Some(&hbox));
    row
}

fn collect_candidates(c: &AppController) -> Vec<PickerCandidate> {
    let active_id = c.active_slot_id.get();
    let mut out = Vec::with_capacity(c.slots.len() + c.panel.sessions.len());

    for (idx, slot) in c.slots.iter().enumerate() {
        let title = slot.name_label.text().to_string();
        let mut subtitle_parts = Vec::new();
        if slot.is_pinned {
            if slot.entry.is_local {
                subtitle_parts.push("local".to_string());
            } else {
                subtitle_parts.push("machine".to_string());
            }
            if slot.custom_title.is_some() {
                subtitle_parts.push(slot.entry.label.clone());
            }
        } else {
            subtitle_parts.push(slot.entry.label.clone());
        }
        if let Some(session) = &slot.session {
            subtitle_parts.push(format!("{} · {}", session.kind(), session.name()));
        }
        if let Some(live) = &slot.live_title
            && live != &title
            && !live.trim().is_empty()
        {
            subtitle_parts.push(live.clone());
        }

        let mut search_fields = vec![
            slot.entry.id.clone(),
            slot.entry.label.clone(),
            if slot.is_pinned {
                "machine pinned".to_string()
            } else {
                "tab".to_string()
            },
        ];
        if slot.entry.is_local {
            search_fields.push("local".to_string());
        }
        if let Some(session) = &slot.session {
            search_fields.push(session.kind().to_string());
            search_fields.push(session.name().to_string());
        }
        if let Some(live) = &slot.live_title {
            search_fields.push(live.clone());
        }

        out.push(PickerCandidate {
            target: PickerTarget::Slot(slot.slot_id),
            title,
            subtitle: subtitle_parts.join(" · "),
            search_fields,
            badge: (idx < 9).then(|| format!("Alt+{}", idx + 1)),
            color: slot.entry.color,
            is_active: active_id == Some(slot.slot_id),
            is_connected: slot.state == ConnectionState::Connected,
        });
    }

    if let Some(host_id) = c.panel.target.as_deref()
        && let Some(host_slot) = c.slots.iter().find(|s| s.entry.id == host_id)
    {
        let host = &host_slot.entry;
        for session in &c.panel.sessions {
            let already_open = c
                .slots
                .iter()
                .any(|s| s.entry.id == host_id && s.session.as_ref() == Some(session));
            if already_open {
                continue;
            }
            let alias = title_key(host_id, false, Some(session))
                .as_deref()
                .and_then(|k| c.titles.get(k));
            let title = match alias {
                Some(alias) => format!("{alias} · {}", session.name()),
                None => session.name().to_string(),
            };
            let subtitle = format!("{} · {} (attach)", host.label, session.kind());
            let mut search_fields = vec![
                host.id.clone(),
                host.label.clone(),
                session.kind().to_string(),
                session.name().to_string(),
                "session".to_string(),
            ];
            if host.is_local {
                search_fields.push("local".to_string());
            }
            out.push(PickerCandidate {
                target: PickerTarget::Session {
                    host_id: host_id.to_string(),
                    session: session.clone(),
                },
                title,
                subtitle,
                search_fields,
                badge: Some(session.kind().to_string()),
                color: host.color,
                is_active: false,
                is_connected: false,
            });
        }
    }

    out
}
