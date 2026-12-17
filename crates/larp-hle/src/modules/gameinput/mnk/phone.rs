// Created by Sorrymybad
//! The in-game phone with mouse and keyboard, kept apart from `mnk.rs` (which only
//! calls in here) so upstream changes to that file merge without touching this one:
//!
//! - Middle click opens the phone (D-pad Up), held as Up is so the game tells a tap
//!   from a hold. Old stock bindings (`RS = C, Mouse3`, `DpadUp = Up`) move it over.
//! - On the phone, left click confirms (A) outside the camera and right click goes back (B).
//! - The mouse wheel moves through the phone (`native_actions/wheel.rs` decides where),
//!   up and down the home screen's to-do list once X has opened it ([`track_todo`]).
//! - Driving, Shift is the player's A binding on the phone instead of a forward lean.

use super::*;
use crate::native_actions::{PhoneDirection, PhoneMode};

// ---------------------------------------------------------------------------
// Middle click opens the phone
// ---------------------------------------------------------------------------

/// The stock pair before middle click opened the phone. Only that pair is moved:
/// custom bindings and explicit unbinds are respected.
fn legacy_middle_click(b: &Bindings) -> bool {
    let keys = |bit| b.buttons.iter().filter_map(move |&(vk, btn)| (btn == bit).then_some(vk));
    keys(RIGHT_STICK).eq([b'C', 4]) && keys(UP).eq([0x26])
}

/// `b` with an old stock middle click moved from Look Behind to the phone.
pub(super) fn migrate_middle_click(mut b: Bindings) -> Bindings {
    if legacy_middle_click(&b) {
        b.buttons.retain(|&pair| pair != (4, RIGHT_STICK));
        b.buttons.push((4, UP));
    }
    b
}

/// `text` with one binding changed in F10. Changing either half of the old stock pair
/// writes the other half too, or the reload would silently move it back.
pub(super) fn edit_binding(text: &str, key_name: &str, aliases: &[&str], value: &str) -> Result<String, String> {
    parse_bindings(text, true)?;
    let legacy = legacy_middle_click(&decode_bindings(text)?.0);
    let mut edited = upsert_ini_key(text, key_name, aliases, value);
    if legacy {
        if key_name.eq_ignore_ascii_case("RS") {
            edited = upsert_ini_key(&edited, "DpadUp", &[], "Up, Mouse3");
        } else if key_name.eq_ignore_ascii_case("DpadUp") {
            edited = upsert_ini_key(&edited, "RS", &[], "C");
        }
    }
    Ok(edited)
}

// ---------------------------------------------------------------------------
// Shift confirms on the phone while driving
// ---------------------------------------------------------------------------

/// Driving normally reserves Shift for a forward lean (`lean_fwd`, 0 or 1). On the
/// phone (`phone`: open while driving, no weapon wheel or Quick Navigation over it,
/// [`crate::native_actions::driving_phone_active`]), a held Shift that the
/// player bound to A presses A instead. Left/right-specific bindings are respected.
/// Returns the pad button to add and the forward lean left.
pub(super) fn driving_confirm(
    b: &Bindings,
    keys: &[KeyState],
    phone: bool,
    reserved: impl Fn(u8) -> bool,
    lean_fwd: f32,
) -> (u32, f32) {
    let confirm = phone
        && lean_fwd > 0.0
        && b.buttons.iter().any(|&(vk, bit)| {
            bit == A && matches!(vk, 0x10 | 0xA0 | 0xA1) && !reserved(vk) && key_held(keys, vk)
        });
    if confirm { (A, 0.0) } else { (0, lean_fwd) }
}

// ---------------------------------------------------------------------------
// Left click confirms and right click goes back on the phone
// ---------------------------------------------------------------------------

/// Left and right clicks that began on the phone, a bit per virtual key: confirm and
/// back there, and ignored by the bindings until let go, so a right click that closes
/// the phone does not aim.
static CLICK: AtomicU32 = AtomicU32::new(0);
/// The mouse buttons at the previous poll, to see which press is new.
static SEEN: AtomicU32 = AtomicU32::new(0);
const BUTTONS: u32 = (1 << 1) | (1 << 2);

/// The clicks the phone keeps and the pad buttons they press now. Only a press that
/// starts on the phone counts. `ignored` excludes the phone's own clicks.
fn take_clicks(claimed: u32, pressed: u32, previous: u32, ignored: u32, mode: PhoneMode) -> (u32, u32) {
    let mask = match mode {
        PhoneMode::Off => 0,
        PhoneMode::Menu => BUTTONS,
        PhoneMode::Camera => 1 << 2,
    };
    // Keep the opening click swallowed until release. New left clicks reach the shutter.
    let claimed = pressed & (claimed | (mask & !previous & !ignored));
    let active = claimed & mask;
    let pad = (if active & (1 << 1) != 0 { A } else { 0 }) | (if active & (1 << 2) != 0 { B } else { 0 });
    (claimed, pad)
}

/// The clicks the phone holds now, which the bindings ignore (`ignored_buttons`).
pub(super) fn held() -> u32 {
    CLICK.load(Relaxed)
}

/// No button-up may come (focus lost, menu open): a button held on return is not a
/// new phone click.
pub(super) fn forget() {
    CLICK.store(0, Relaxed);
    SEEN.store(BUTTONS, Relaxed);
}

/// This poll's phone clicks from the held and latched mouse buttons: the buttons the
/// phone takes from the bindings, and the pad buttons they press.
pub(super) fn clicks(b: &Bindings, ui: UiMode, pressed: u32) -> (u32, u32) {
    let mode = if ui == UiMode::None
        && !USER_UNLOCKED.load(Relaxed)
        && b.native_actions.enabled
        && !larp_gpu::pipeline::holding_input()
        && !crate::mouselook::radial_wheel_active()
    {
        crate::native_actions::phone_mode()
    } else {
        PhoneMode::Off
    };
    let others = SWALLOWED.load(Relaxed) | ACTIVATING.load(Acquire) | FOCUS_CLICK.load(Relaxed);
    let previous = SEEN.swap(pressed, Relaxed);
    let (claimed, pad) = take_clicks(CLICK.load(Relaxed), pressed, previous, others, mode);
    CLICK.store(claimed, Relaxed);
    (claimed, pad)
}

/// The menus' pad with the phone's clicks and wheel step on it.
pub(super) fn pad(b: &Bindings, ui: UiMode, mut ui_pad: PadState, clicks: u32) -> PadState {
    ui_pad.buttons |= clicks;
    if ui == UiMode::None
        && !USER_UNLOCKED.load(Relaxed)
        && b.native_actions.enabled
        && !larp_gpu::pipeline::holding_input()
        && let Some(direction) = crate::native_actions::phone_wheel_direction()
    {
        ui_pad.buttons |= match direction {
            PhoneDirection::Left => LEFT,
            PhoneDirection::Right => RIGHT,
            PhoneDirection::Up => UP,
            PhoneDirection::Down => DOWN,
        };
    }
    ui_pad
}

// ---------------------------------------------------------------------------
// The to-do list on the home screen
// ---------------------------------------------------------------------------

/// The pad buttons at the previous poll, to see which press is new.
static PAD_SEEN: AtomicU32 = AtomicU32::new(0);

/// Hands new X and B presses (Space and Backspace or right click by default) to the
/// wheel, which follows the to-do list's focus from them.
pub(super) fn track_todo(buttons: u32) {
    let pressed = buttons & !PAD_SEEN.swap(buttons, Relaxed);
    if pressed & (X | B) != 0 {
        crate::native_actions::note_phone_buttons(pressed & X != 0, pressed & B != 0);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ks(vk: u8) -> KeyState {
        KeyState { virtual_key: vk, ..Default::default() }
    }

    #[test]
    fn stock_bindings_put_middle_click_on_the_phone() {
        let b = parse(DEFAULT_BINDINGS_INI).unwrap();
        assert!(b.buttons.contains(&(4, UP)) && b.buttons.contains(&(0x26, UP)));
        assert!(!b.buttons.contains(&(4, RIGHT_STICK)) && b.buttons.contains(&(b'C', RIGHT_STICK)));
    }

    /// An untouched file from before middle click opened the phone still counts as the
    /// stock keys, so upstream's automatic controller layout stays on for it.
    #[test]
    fn old_stock_bindings_keep_the_automatic_controller_layout() {
        let old: String = DEFAULT_BINDINGS_INI
            .lines()
            .filter(|line| !line.starts_with("AutoPadLayout"))
            .map(|line| match line {
                "RS = C" => "RS = C, Mouse3",
                "DpadUp = Up, Mouse3" => "DpadUp = Up",
                line => line,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(old.contains("RS = C, Mouse3") && old.contains("DpadUp = Up\n"));
        let b = parse(&old).unwrap();
        assert!(b.auto_pad_layout);
        assert!(b.buttons.contains(&(4, UP)) && !b.buttons.contains(&(4, RIGHT_STICK)));
    }

    #[test]
    fn middle_click_matches_up_for_tap_hold_and_release() {
        for ini in [DEFAULT_BINDINGS_INI, "RS = C, MMB\nDpadUp = Up\n"] {
            let b = parse(ini).unwrap();
            for seat in [Seat::None, Seat::Driver] {
                let sample = |vk| eval_pad(
                    &b, |key| key == vk, &[], seat, false, false,
                    UiMode::None, PadState::default(), 0, [0.0; 2], GameplayControls::default(),
                );
                assert_eq!(sample(0x26).buttons, UP);
                assert_eq!(sample(b'C').buttons, RIGHT_STICK);
                for polls in [1, 150] {
                    for _ in 0..polls {
                        assert_eq!(sample(4).buttons, UP);
                    }
                    assert_eq!(sample(0).buttons, 0);
                }
            }
        }
    }

    #[test]
    fn editing_legacy_phone_or_look_behind_keeps_the_other_binding() {
        let old = "RS = C, Mouse3\r\nDpadUp = Up\r\n# keep\r\n";
        let rs = edit_binding(old, "RS", &[], "Z").unwrap();
        assert_eq!(rs, "RS = Z\r\nDpadUp = Up, Mouse3\r\n# keep\r\n");
        let phone = edit_binding(old, "DpadUp", &[], "T").unwrap();
        assert_eq!(phone, "RS = C\r\nDpadUp = T\r\n# keep\r\n");
        for custom in ["RS = C, Mouse3\nDpadUp = none", "RS = Mouse3\nDpadUp = Up"] {
            let b = parse_bindings(custom, true).unwrap();
            assert!(b.buttons.contains(&(4, RIGHT_STICK)));
            assert!(!b.buttons.contains(&(4, UP)));
        }
    }

    #[test]
    fn shift_confirms_only_where_the_player_bound_it_to_a() {
        let b = parse(DEFAULT_BINDINGS_INI).unwrap();
        for shift in [0xA0, 0xA1] {
            let keys = [ks(b'W'), ks(shift)];
            assert_eq!(driving_confirm(&b, &keys, false, |_| false, 1.0), (0, 1.0));
            assert_eq!(driving_confirm(&b, &keys, true, |_| false, 1.0), (A, 0.0));
            // No lean, no Shift to take.
            assert_eq!(driving_confirm(&b, &keys, true, |_| false, 0.0), (0, 0.0));
        }
        let right = parse("A = RShift, Enter\n").unwrap();
        assert_eq!(driving_confirm(&right, &[ks(0xA0)], true, |_| false, 1.0), (0, 1.0));
        assert_eq!(driving_confirm(&right, &[ks(0xA1)], true, |_| false, 1.0), (A, 0.0));
        // A Shift side reserved for the horn or handbrake is not A either.
        assert_eq!(driving_confirm(&right, &[ks(0xA1)], true, |vk| vk == 0xA1, 1.0), (0, 1.0));
        let enter = parse("A = Enter\n").unwrap();
        assert_eq!(driving_confirm(&enter, &[ks(0xA0)], true, |_| false, 1.0), (0, 1.0));
    }

    #[test]
    fn camera_preserves_shutter_and_back_without_replaying_the_opening_click() {
        use PhoneMode::{Camera, Menu};
        const L: u32 = 1 << 1;
        const R: u32 = 1 << 2;
        assert_eq!(take_clicks(0, L, 0, 0, Menu), (L, A));
        assert_eq!(take_clicks(L, L, L, 0, Camera), (L, 0));
        assert_eq!(take_clicks(L, 0, L, 0, Camera), (0, 0));
        assert_eq!(take_clicks(0, L, 0, 0, Camera), (0, 0));
        assert_eq!(take_clicks(0, L | R, L, 0, Camera), (R, B));
        assert_eq!(take_clicks(R, L, L | R, 0, Menu), (0, 0));
        assert_eq!(take_clicks(0, L, 0, 0, Menu), (L, A));
    }

    #[test]
    fn phone_takes_left_and_right_clicks_until_released() {
        use PhoneMode::{Menu, Off};
        const L: u32 = 1 << 1;
        const R: u32 = 1 << 2;
        const M: u32 = 1 << 4;
        // Left confirms, right goes back, other buttons stay with the bindings.
        assert_eq!(take_clicks(0, L, 0, 0, Menu), (L, A));
        assert_eq!(take_clicks(L, L, L, 0, Menu), (L, A));
        assert_eq!(take_clicks(0, R | M, 0, 0, Menu), (R, B));
        assert_eq!(take_clicks(0, L | R, 0, 0, Off), (0, 0));
        // A click swallowed elsewhere (menu, focus) is not the phone's either.
        assert_eq!(take_clicks(0, R, 0, R, Menu), (0, 0));
        // Closing the phone keeps a held click away from aiming without pressing B again.
        assert_eq!(take_clicks(R, R, R, 0, Off), (R, 0));
        assert_eq!(take_clicks(R, 0, R, 0, Off), (0, 0));
        // Fire or aim held while the phone opens stays with the bindings until let go.
        assert_eq!(take_clicks(0, L | R, L | R, 0, Menu), (0, 0));
    }
}
