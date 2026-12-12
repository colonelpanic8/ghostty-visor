use std::os::raw::{c_char, c_int};
use std::ptr;

use ghostty_sys::*;
use gtk4 as gtk;
use gtk4::prelude::*;

pub struct TranslatedKeyEvent {
    pub input: ghostty_input_key_s,
    pub resolved_key: c_int,
}

pub fn translate_key_event(
    action: c_int,
    widget: Option<&gtk::Widget>,
    key_event: Option<&gtk::gdk::KeyEvent>,
    keyval: gtk::gdk::Key,
    keycode: u32,
    modifier: gtk::gdk::ModifierType,
) -> TranslatedKeyEvent {
    let mut mods = translate_mods(modifier);
    let resolved_key = ghostty_key_for_keyval(keyval);
    let own_modifier = modifier_for_ghostty_key(resolved_key);
    if action == GHOSTTY_ACTION_RELEASE {
        mods &= !own_modifier;
    } else {
        mods |= own_modifier;
    }

    let unshifted = widget
        .zip(key_event)
        .and_then(|(w, ev)| keyval_unicode_unshifted(w, ev, keycode))
        .unwrap_or_else(|| fallback_unshifted_codepoint(keyval));

    let consumed = key_event
        .map(translate_consumed_mods)
        .unwrap_or_else(|| fallback_consumed_mods(keyval, modifier));

    TranslatedKeyEvent {
        input: ghostty_input_key_s {
            action,
            mods,
            consumed_mods: consumed,
            keycode,
            text: ptr::null(),
            unshifted_codepoint: unshifted,
            composing: false,
        },
        resolved_key,
    }
}

pub fn translate_mods(state: gtk::gdk::ModifierType) -> c_int {
    let mut mods: c_int = GHOSTTY_MODS_NONE;
    if state.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
        mods |= GHOSTTY_MODS_SHIFT;
    }
    if state.contains(gtk::gdk::ModifierType::CONTROL_MASK) {
        mods |= GHOSTTY_MODS_CTRL;
    }
    if state.contains(gtk::gdk::ModifierType::ALT_MASK) {
        mods |= GHOSTTY_MODS_ALT;
    }
    if state.contains(gtk::gdk::ModifierType::SUPER_MASK) {
        mods |= GHOSTTY_MODS_SUPER;
    }
    mods
}

pub fn encode_scroll(
    dx: f64,
    dy: f64,
    scale_factor: i32,
    unit: gtk::gdk::ScrollUnit,
) -> (f64, f64, c_int) {
    match unit {
        gtk::gdk::ScrollUnit::Surface => {
            let factor = -(scale_factor.max(1) as f64);
            (dx * factor, dy * factor, 1)
        }
        _ => (-dx, -dy, 0),
    }
}

pub struct StackKeyText {
    buf: [u8; 5],
}

impl StackKeyText {
    pub fn from_keyval(keyval: gtk::gdk::Key) -> Option<Self> {
        let ch = keyval.to_unicode()?;
        if ch.is_control() {
            return None;
        }
        let mut buf = [0u8; 5];
        let encoded = ch.encode_utf8(&mut buf[..4]);
        buf[encoded.len()] = 0;
        Some(Self { buf })
    }

    pub fn as_ptr(&self) -> *const c_char {
        self.buf.as_ptr().cast::<c_char>()
    }
}

fn keyval_unicode_unshifted(
    widget: &gtk::Widget,
    key_event: &gtk::gdk::KeyEvent,
    keycode: u32,
) -> Option<u32> {
    widget
        .display()
        .map_keycode(keycode)
        .and_then(|entries| {
            entries
                .into_iter()
                .find(|(keymap_key, _)| {
                    keymap_key.group() == key_event.layout() as i32 && keymap_key.level() == 0
                })
                .and_then(|(_, key)| key.to_unicode())
        })
        .map(|ch| ch as u32)
        .filter(|cp| *cp != 0)
}

fn translate_consumed_mods(key_event: &gtk::gdk::KeyEvent) -> c_int {
    let consumed = key_event.consumed_modifiers() & gtk::gdk::MODIFIER_MASK;
    translate_mods(consumed)
}

fn fallback_consumed_mods(keyval: gtk::gdk::Key, modifier: gtk::gdk::ModifierType) -> c_int {
    let mut consumed = GHOSTTY_MODS_NONE;
    if modifier.contains(gtk::gdk::ModifierType::SHIFT_MASK) {
        let shifted = keyval.to_unicode().map(|c| c as u32).unwrap_or(0);
        let unshifted = fallback_unshifted_codepoint(keyval);
        if shifted != 0 && shifted != unshifted {
            consumed |= GHOSTTY_MODS_SHIFT;
        }
    }
    consumed
}

fn fallback_unshifted_codepoint(keyval: gtk::gdk::Key) -> u32 {
    match keyval.to_unicode() {
        Some('!') => '1' as u32,
        Some('@') => '2' as u32,
        Some('#') => '3' as u32,
        Some('$') => '4' as u32,
        Some('%') => '5' as u32,
        Some('^') => '6' as u32,
        Some('&') => '7' as u32,
        Some('*') => '8' as u32,
        Some('(') => '9' as u32,
        Some(')') => '0' as u32,
        Some('_') => '-' as u32,
        Some('+') => '=' as u32,
        Some('{') => '[' as u32,
        Some('}') => ']' as u32,
        Some('|') => '\\' as u32,
        Some(':') => ';' as u32,
        Some('"') => '\'' as u32,
        Some('<') => ',' as u32,
        Some('>') => '.' as u32,
        Some('?') => '/' as u32,
        Some('~') => '`' as u32,
        Some(ch) => ch.to_lowercase().next().map(|c| c as u32).unwrap_or(0),
        None => 0,
    }
}

fn modifier_for_ghostty_key(key: c_int) -> c_int {
    match key {
        GHOSTTY_KEY_SHIFT_LEFT | GHOSTTY_KEY_SHIFT_RIGHT => GHOSTTY_MODS_SHIFT,
        GHOSTTY_KEY_CONTROL_LEFT | GHOSTTY_KEY_CONTROL_RIGHT => GHOSTTY_MODS_CTRL,
        GHOSTTY_KEY_ALT_LEFT | GHOSTTY_KEY_ALT_RIGHT => GHOSTTY_MODS_ALT,
        GHOSTTY_KEY_META_LEFT | GHOSTTY_KEY_META_RIGHT => GHOSTTY_MODS_SUPER,
        _ => GHOSTTY_MODS_NONE,
    }
}

fn ghostty_key_for_keyval(keyval: gtk::gdk::Key) -> c_int {
    use gtk::gdk::Key;

    match keyval {
        Key::space => GHOSTTY_KEY_SPACE,
        Key::Up => GHOSTTY_KEY_ARROW_UP,
        Key::Down => GHOSTTY_KEY_ARROW_DOWN,
        Key::Right => GHOSTTY_KEY_ARROW_RIGHT,
        Key::Left => GHOSTTY_KEY_ARROW_LEFT,
        Key::Home => GHOSTTY_KEY_HOME,
        Key::End => GHOSTTY_KEY_END,
        Key::Insert => GHOSTTY_KEY_INSERT,
        Key::Delete => GHOSTTY_KEY_DELETE,
        Key::Caps_Lock => GHOSTTY_KEY_CAPS_LOCK,
        Key::Scroll_Lock => GHOSTTY_KEY_SCROLL_LOCK,
        Key::Num_Lock => GHOSTTY_KEY_NUM_LOCK,
        Key::Page_Up => GHOSTTY_KEY_PAGE_UP,
        Key::Page_Down => GHOSTTY_KEY_PAGE_DOWN,
        Key::Escape => GHOSTTY_KEY_ESCAPE,
        Key::Return => GHOSTTY_KEY_ENTER,
        Key::Tab => GHOSTTY_KEY_TAB,
        Key::BackSpace => GHOSTTY_KEY_BACKSPACE,
        Key::Print => GHOSTTY_KEY_PRINT_SCREEN,
        Key::Pause => GHOSTTY_KEY_PAUSE,
        Key::F1 => GHOSTTY_KEY_F1,
        Key::F2 => GHOSTTY_KEY_F2,
        Key::F3 => GHOSTTY_KEY_F3,
        Key::F4 => GHOSTTY_KEY_F4,
        Key::F5 => GHOSTTY_KEY_F5,
        Key::F6 => GHOSTTY_KEY_F6,
        Key::F7 => GHOSTTY_KEY_F7,
        Key::F8 => GHOSTTY_KEY_F8,
        Key::F9 => GHOSTTY_KEY_F9,
        Key::F10 => GHOSTTY_KEY_F10,
        Key::F11 => GHOSTTY_KEY_F11,
        Key::F12 => GHOSTTY_KEY_F12,
        Key::KP_0 => GHOSTTY_KEY_NUMPAD_0,
        Key::KP_1 => GHOSTTY_KEY_NUMPAD_1,
        Key::KP_2 => GHOSTTY_KEY_NUMPAD_2,
        Key::KP_3 => GHOSTTY_KEY_NUMPAD_3,
        Key::KP_4 => GHOSTTY_KEY_NUMPAD_4,
        Key::KP_5 => GHOSTTY_KEY_NUMPAD_5,
        Key::KP_6 => GHOSTTY_KEY_NUMPAD_6,
        Key::KP_7 => GHOSTTY_KEY_NUMPAD_7,
        Key::KP_8 => GHOSTTY_KEY_NUMPAD_8,
        Key::KP_9 => GHOSTTY_KEY_NUMPAD_9,
        Key::KP_Decimal => GHOSTTY_KEY_NUMPAD_DECIMAL,
        Key::KP_Divide => GHOSTTY_KEY_NUMPAD_DIVIDE,
        Key::KP_Multiply => GHOSTTY_KEY_NUMPAD_MULTIPLY,
        Key::KP_Subtract => GHOSTTY_KEY_NUMPAD_SUBTRACT,
        Key::KP_Add => GHOSTTY_KEY_NUMPAD_ADD,
        Key::KP_Enter => GHOSTTY_KEY_NUMPAD_ENTER,
        Key::KP_Equal => GHOSTTY_KEY_NUMPAD_EQUAL,
        Key::KP_Left => GHOSTTY_KEY_NUMPAD_LEFT,
        Key::KP_Right => GHOSTTY_KEY_NUMPAD_RIGHT,
        Key::KP_Up => GHOSTTY_KEY_NUMPAD_UP,
        Key::KP_Down => GHOSTTY_KEY_NUMPAD_DOWN,
        Key::KP_Page_Up => GHOSTTY_KEY_NUMPAD_PAGE_UP,
        Key::KP_Page_Down => GHOSTTY_KEY_NUMPAD_PAGE_DOWN,
        Key::KP_Home => GHOSTTY_KEY_NUMPAD_HOME,
        Key::KP_End => GHOSTTY_KEY_NUMPAD_END,
        Key::KP_Insert => GHOSTTY_KEY_NUMPAD_INSERT,
        Key::KP_Delete => GHOSTTY_KEY_NUMPAD_DELETE,
        Key::Shift_L => GHOSTTY_KEY_SHIFT_LEFT,
        Key::Control_L => GHOSTTY_KEY_CONTROL_LEFT,
        Key::Alt_L => GHOSTTY_KEY_ALT_LEFT,
        Key::Super_L => GHOSTTY_KEY_META_LEFT,
        Key::Shift_R => GHOSTTY_KEY_SHIFT_RIGHT,
        Key::Control_R => GHOSTTY_KEY_CONTROL_RIGHT,
        Key::Alt_R => GHOSTTY_KEY_ALT_RIGHT,
        Key::Super_R => GHOSTTY_KEY_META_RIGHT,
        _ => GHOSTTY_KEY_UNIDENTIFIED,
    }
}
