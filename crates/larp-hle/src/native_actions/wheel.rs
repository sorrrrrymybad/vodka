// Created by Sorrymybad
//! The mouse wheel in the world, for build 1.0.2.1: one destination per notch, chosen
//! from the input contexts on top (the phone's home screen or an app, a zoomed camera,
//! the weapon wheel, or the on-foot loadout), and the phone flags the pad poll reads
//! (`mnk::sample`). Kept apart from `native_actions.rs`, which only calls in here, so
//! upstream changes to that file merge without touching this one.

use super::*;

// Top input contexts for build 1.0.2.1 (larpcity/larp#4575).
const CONTEXT_TOP: usize = 0x041c_b7a0;
const CONTEXT_SLOTS: usize = 0x0ab7_8814;
const CONTEXT_USER: usize = 0x0ab7_a315;

static DRIVING_PHONE: AtomicBool = AtomicBool::new(false);
static PHONE_MODE: AtomicU32 = AtomicU32::new(PhoneMode::Off as u32);
static PHONE_HOME: AtomicBool = AtomicBool::new(false);
/// The home screen's to-do list has the focus. The game shows no sign of it in its
/// input contexts (the list is part of `CellphoneHomeUI`), so it is followed from the
/// pad: X on the home screen opens the list and B leaves it ([`note_phone_buttons`]).
static PHONE_TODO: AtomicBool = AtomicBool::new(false);

// ---------------------------------------------------------------------------
// Scroll-wheel pulse timer (100 ms press + 60 ms release gap, 70 + 40 ms on the phone)
// ---------------------------------------------------------------------------

const WHEEL_DELTA: i32 = 120;
const WHEEL_HOLD_MS: u64 = 100;
const WHEEL_GAP_MS: u64 = 60;
// Phone lists move one row per D-pad press, so a shorter pulse scrolls them faster.
const PHONE_HOLD_MS: u64 = 70;
const PHONE_GAP_MS: u64 = 40;
const WHEEL_QUEUE_MAX: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WheelDir {
    Up,
    Down,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum WheelScene {
    World,
    PhoneHome,
    Phone,
    PhoneCamera,
    Blocked,
}

const PHONE_UI: u32 = joaat("CellphoneUI");
const PHONE_HOME_UI: u32 = joaat("CellphoneHomeUI");
const PHONE_CAMERA: u32 = joaat("CellphoneCamera");

fn wheel_scene(contexts: impl Iterator<Item = u32>) -> WheelScene {
    let mut scene = WheelScene::World;
    let mut phone_layer = false;
    for hash in contexts {
        match hash {
            // Incoming calls, pause and modal dialogs take precedence over an underlying phone.
            0x4ee8_38ec | 0x4418_df2d | 0xd60d_9673 => return WheelScene::Blocked,
            // The generic phone layer can coexist with the home grid. More specific screens win.
            PHONE_HOME_UI if scene == WheelScene::World => scene = WheelScene::PhoneHome,
            PHONE_UI => phone_layer = true,
            PHONE_CAMERA => scene = WheelScene::PhoneCamera,
            0x8887_6a14 | 0x7f93_b6f9 if scene != WheelScene::PhoneCamera => scene = WheelScene::Phone,
            h if h == joaat("PhotoMode") || h == joaat("DocumentMenus") => return WheelScene::Blocked,
            _ => {}
        }
    }
    if phone_layer && scene == WheelScene::World { WheelScene::Phone } else { scene }
}

/// Read under SYSTEM_LOCK on the verified build's input thread.
unsafe fn read_input_scene(base: usize) -> WheelScene {
    let slots = unsafe { ((base + CONTEXT_SLOTS) as *const u32).read_unaligned() };
    if slots > 0x100 {
        return WheelScene::Blocked;
    }
    let user = u32::from(unsafe { ((base + CONTEXT_USER) as *const u8).read() });
    let top: unsafe extern "win64" fn(*mut u32, u32, u32) = unsafe { std::mem::transmute(base + CONTEXT_TOP) };
    let contexts: Vec<u32> = (0..slots)
        .map(|slot| {
            let mut hash = 0;
            unsafe { top(&mut hash, user, slot) };
            hash
        })
        .collect();
    let scene = wheel_scene(contexts.iter().copied());
    log_phone_contexts(&contexts, scene);
    scene
}

// ---------------------------------------------------------------------------
// Diagnostics: the input contexts while the phone is up
// ---------------------------------------------------------------------------

/// Logs the context stack each time it changes while the phone is (or just was) up,
/// so a screen inside the phone that pushes its own context (the home screen's to-do
/// list, say) can be told apart. At most [`PHONE_LOG_MAX`] lines a session.
fn log_phone_contexts(contexts: &[u32], scene: WheelScene) {
    const PHONE_LOG_MAX: u32 = 400;
    static LAST: Mutex<Vec<u32>> = Mutex::new(Vec::new());
    static LOGGED: AtomicU32 = AtomicU32::new(0);
    let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
    if last.as_slice() == contexts {
        return;
    }
    let involved = |stack: &[u32]| stack.iter().any(|&h| phone_context_name(h).is_some());
    if (involved(contexts) || involved(&last)) && LOGGED.fetch_add(1, Ordering::Relaxed) < PHONE_LOG_MAX {
        tracing::info!(?scene, contexts = %describe_contexts(contexts), "native actions: phone contexts");
    }
    last.clear();
    last.extend_from_slice(contexts);
}

fn phone_context_name(hash: u32) -> Option<&'static str> {
    match hash {
        PHONE_UI => Some("CellphoneUI"),
        PHONE_HOME_UI => Some("CellphoneHomeUI"),
        PHONE_CAMERA => Some("CellphoneCamera"),
        0x8887_6a14 => Some("phone:88876a14"),
        0x7f93_b6f9 => Some("phone:7f93b6f9"),
        _ => None,
    }
}

/// The stack bottom first, known phone contexts by name, the rest in hex, empty slots left out.
fn describe_contexts(contexts: &[u32]) -> String {
    let names: Vec<String> = contexts
        .iter()
        .filter(|&&h| h != 0)
        .map(|&h| match phone_context_name(h) {
            Some(name) => name.to_owned(),
            None => match h {
                0x4ee8_38ec => "IncomingCall?:4ee838ec".to_owned(),
                h if h == joaat("PhotoMode") => "PhotoMode".to_owned(),
                h if h == joaat("DocumentMenus") => "DocumentMenus".to_owned(),
                h => format!("{h:08x}"),
            },
        })
        .collect();
    format!("[{}]", names.join(", "))
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WheelTarget {
    PhoneHome,
    Phone,
    Radial,
    Zoom,
    Loadout,
    Cycle,
}

fn wheel_target(cfg: mnk::NativeActionSettings, scene: WheelScene, radial: bool, zoomed: bool) -> Option<WheelTarget> {
    if !cfg.enabled || scene == WheelScene::Blocked {
        None
    } else if radial {
        cfg.wheel_weapon_switch.then_some(WheelTarget::Radial)
    } else if scene == WheelScene::PhoneHome {
        Some(WheelTarget::PhoneHome)
    } else if matches!(scene, WheelScene::Phone | WheelScene::PhoneCamera) {
        Some(WheelTarget::Phone)
    } else if zoomed {
        Some(WheelTarget::Zoom)
    } else {
        cfg.wheel_weapon_switch.then_some(WheelTarget::Cycle)
    }
}

fn on_foot_target(allowed: bool, verified: bool, busy: bool) -> Option<WheelTarget> {
    if busy || !allowed {
        None
    } else if verified {
        Some(WheelTarget::Loadout)
    } else {
        Some(WheelTarget::Cycle)
    }
}

fn wheel_slot(target: WheelTarget, dir: WheelDir, can_select: impl Fn(usize) -> bool) -> Option<usize> {
    match (target, dir) {
        (WheelTarget::PhoneHome | WheelTarget::Phone | WheelTarget::Loadout, _) => None,
        (WheelTarget::Radial, WheelDir::Down) => Some(SLOT_WHEEL_NEXT_HUD),
        (WheelTarget::Radial, WheelDir::Up) => Some(SLOT_WHEEL_PREV_HUD),
        (WheelTarget::Cycle, WheelDir::Down) if can_select(SLOT_SELECT_NEXT) => Some(SLOT_SELECT_NEXT),
        (WheelTarget::Cycle, WheelDir::Up) if can_select(SLOT_SELECT_PREV) => Some(SLOT_SELECT_PREV),
        (WheelTarget::Cycle, WheelDir::Down) => Some(SLOT_WHEEL_NEXT_FOOT),
        (WheelTarget::Cycle, WheelDir::Up) => Some(SLOT_WHEEL_PREV_FOOT),
        (WheelTarget::Zoom, WheelDir::Down) => Some(SLOT_ZOOM_OUT),
        (WheelTarget::Zoom, WheelDir::Up) => Some(SLOT_ZOOM_IN),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PhoneDirection {
    Left,
    Right,
    Up,
    Down,
}

#[derive(Default)]
struct WheelPulse {
    target: Option<WheelTarget>,
    incoming: i32,
    rest: i32,
    queue: VecDeque<WheelDir>,
    active: Option<(WheelDir, u64)>,
    active_slot: Option<usize>,
    free_at: u64,
}

impl WheelPulse {
    // Keep new window messages separate from the previous scene's queue until the input tick.
    fn receive(&mut self, delta: i32) {
        if delta.signum() != self.incoming.signum() {
            self.incoming = 0;
        }
        self.incoming = self.incoming.saturating_add(delta);
    }

    fn scroll(&mut self, delta: i32) {
        if delta == 0 {
            return;
        }
        // Reversing scroll direction drops fractional remainder and opposite-direction backlog.
        if self.rest != 0 && (delta < 0) != (self.rest < 0) {
            self.rest = 0;
        }
        let dir = if delta > 0 { WheelDir::Up } else { WheelDir::Down };
        if self.queue.front().is_some_and(|&queued| queued != dir) {
            self.queue.clear();
        }
        self.rest = self.rest.saturating_add(delta);
        let notches = (self.rest / WHEEL_DELTA).unsigned_abs() as usize;
        self.rest %= WHEEL_DELTA;
        for _ in 0..notches.min(WHEEL_QUEUE_MAX - self.queue.len()) {
            self.queue.push_back(dir);
        }
    }

    fn clear(&mut self) {
        *self = Self::default();
    }

    fn pending(&self) -> bool {
        self.incoming != 0 || self.active.is_some() || !self.queue.is_empty()
    }

    fn route(
        &mut self,
        target: Option<WheelTarget>,
        now: u64,
        can_select: impl Fn(usize) -> bool,
    ) -> Option<usize> {
        // A queued phone or zoom gesture must never turn into a weapon switch on exit.
        let incoming = std::mem::take(&mut self.incoming);
        if target.is_none() || self.target != target {
            self.clear();
        }
        self.target = target;
        let target = target?;
        self.scroll(incoming);
        let previous = self.active;
        let dir = self.poll(now)?;
        if self.active != previous {
            // Resolve once per press. A mapping scan during the hold must not send another edge.
            self.active_slot = wheel_slot(target, dir, can_select);
        }
        self.active_slot
    }

    /// `todo`: the home screen's to-do list has the focus.
    fn phone_direction(&self, now: u64, todo: bool) -> Option<PhoneDirection> {
        let (dir, until) = self.active?;
        if now >= until {
            return None;
        }
        // The phone's own left/right navigation crosses row boundaries. The to-do
        // list on the home screen moves up and down only.
        match (self.target?, dir) {
            (WheelTarget::PhoneHome, WheelDir::Up) if todo => Some(PhoneDirection::Up),
            (WheelTarget::PhoneHome, WheelDir::Down) if todo => Some(PhoneDirection::Down),
            (WheelTarget::PhoneHome, WheelDir::Up) => Some(PhoneDirection::Left),
            (WheelTarget::PhoneHome, WheelDir::Down) => Some(PhoneDirection::Right),
            (WheelTarget::Phone, WheelDir::Up) => Some(PhoneDirection::Up),
            (WheelTarget::Phone, WheelDir::Down) => Some(PhoneDirection::Down),
            _ => None,
        }
    }

    fn loadout_step(&self, previous: Option<(WheelDir, u64)>) -> Option<WheelDir> {
        if self.target == Some(WheelTarget::Loadout) && self.active != previous {
            return self.active.map(|(dir, _)| dir);
        }
        None
    }

    fn discard_reserved(&mut self, cfg: mnk::NativeActionSettings) {
        // Forget claimed notches so leaving the pilot seat cannot replay them.
        if cfg.reserve_wheel_up || cfg.reserve_wheel_down {
            let reserved = |dir| match dir {
                WheelDir::Up => cfg.reserve_wheel_up,
                WheelDir::Down => cfg.reserve_wheel_down,
            };
            if (self.incoming > 0 && cfg.reserve_wheel_up) || (self.incoming < 0 && cfg.reserve_wheel_down) {
                self.incoming = 0;
            }
            if (self.rest > 0 && cfg.reserve_wheel_up) || (self.rest < 0 && cfg.reserve_wheel_down) {
                self.rest = 0;
            }
            if self.active.is_some_and(|(dir, _)| reserved(dir)) {
                self.active = None;
            }
            self.queue.retain(|&dir| !reserved(dir));
        }
    }

    fn timing(&self) -> (u64, u64) {
        match self.target {
            Some(WheelTarget::PhoneHome | WheelTarget::Phone) => (PHONE_HOLD_MS, PHONE_GAP_MS),
            _ => (WHEEL_HOLD_MS, WHEEL_GAP_MS),
        }
    }

    fn poll(&mut self, now_ms: u64) -> Option<WheelDir> {
        let (hold, gap) = self.timing();
        if let Some((dir, until)) = self.active {
            if now_ms < until {
                return Some(dir);
            }
            self.active = None;
            self.free_at = until + gap;
        }
        if now_ms >= self.free_at
            && let Some(dir) = self.queue.pop_front()
        {
            self.active = Some((dir, now_ms + hold));
            return Some(dir);
        }
        None
    }
}

fn wheel_pulse() -> std::sync::MutexGuard<'static, WheelPulse> {
    static PULSE: OnceLock<Mutex<WheelPulse>> = OnceLock::new();
    PULSE
        .get_or_init(Default::default)
        .lock()
        .unwrap_or_else(|e| e.into_inner())
}

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64
}

/// The pad poll only samples the pulse. The game input tick owns its timing and destination.
pub(crate) fn phone_wheel_direction() -> Option<PhoneDirection> {
    wheel_pulse().phone_direction(now_ms(), PHONE_TODO.load(Ordering::Acquire))
}

/// New presses of the pad's X and B on the phone (from `mnk::sample`, keyboard and
/// mouse included). On the home screen X opens the to-do list; there B leaves it.
pub(crate) fn note_phone_buttons(x: bool, b: bool) {
    if !PHONE_HOME.load(Ordering::Acquire) {
        return;
    }
    let todo = PHONE_TODO.load(Ordering::Acquire);
    let next = todo_after(todo, x, b);
    if next != todo {
        PHONE_TODO.store(next, Ordering::Release);
        tracing::info!(todo = next, "native actions: phone to-do list focus");
    }
}

fn todo_after(todo: bool, x: bool, b: bool) -> bool {
    if todo { !b } else { x }
}

/// Phone confirmation must work even when the user hasn't scrolled.
pub(crate) fn driving_phone_active() -> bool {
    DRIVING_PHONE.load(Ordering::Acquire)
}

/// The phone has the input on foot or in a vehicle, with no call, pause or dialog above it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PhoneMode {
    Off,
    Menu,
    Camera,
}

pub(crate) fn phone_mode() -> PhoneMode {
    match PHONE_MODE.load(Ordering::Acquire) {
        v if v == PhoneMode::Camera as u32 => PhoneMode::Camera,
        v if v == PhoneMode::Menu as u32 => PhoneMode::Menu,
        _ => PhoneMode::Off,
    }
}

/// Records an in-world `WM_MOUSEWHEEL` delta.
pub(crate) fn note_wheel(delta: i32) {
    if BASE.load(Ordering::Acquire) == 0 || delta == 0 {
        return;
    }
    // Zoom and phone navigation always follow NativeActions, even with weapon switching off.
    if !mnk::user_unlocked() && mnk::native_action_settings().is_some_and(|cfg| cfg.enabled) {
        wheel_pulse().receive(delta);
    }
}

/// Clears any pending native wheel pulses (called on UI transition, F10 open, or focus loss).
pub(crate) fn clear_wheel() {
    if BASE.load(Ordering::Acquire) != 0 {
        wheel_pulse().clear();
        loadout::reset();
    }
}

/// Whether a notch is waiting or being sent.
pub(super) fn pending() -> bool {
    wheel_pulse().pending()
}

/// Reads the input contexts once per tick and updates the phone flags; the scene for the
/// wheel when a notch is pending. `in_world` is the world with no menu or pause on it,
/// `readable` that the control system's state has been read this session.
///
/// Safety: under SYSTEM_LOCK, on the input-update thread of the verified build.
pub(super) unsafe fn read_scene(base: usize, pending: bool, in_world: bool, enabled: bool, readable: bool) -> Option<WheelScene> {
    let driving = crate::vehicle::keyboard_driving()
        && matches!(crate::vehicle::seat(), Seat::Driver | Seat::BoatDriver);
    // Share the scene read, but never create a wheel event just to update the phone flags.
    let current = if (pending || driving || (in_world && enabled)) && readable {
        // SAFETY: the caller holds SYSTEM_LOCK on the verified build.
        unsafe { read_input_scene(base) }
    } else {
        WheelScene::Blocked
    };
    let mode = match current {
        WheelScene::PhoneCamera if in_world => PhoneMode::Camera,
        WheelScene::PhoneHome | WheelScene::Phone if in_world => PhoneMode::Menu,
        _ => PhoneMode::Off,
    };
    PHONE_MODE.store(mode as u32, Ordering::Release);
    PHONE_HOME.store(in_world && current == WheelScene::PhoneHome, Ordering::Release);
    // An app over the home screen means the to-do list was left. Closing the phone
    // keeps the focus: the home screen reopens on the list it was closed on.
    if in_world && matches!(current, WheelScene::Phone | WheelScene::PhoneCamera)
        && PHONE_TODO.swap(false, Ordering::AcqRel)
    {
        tracing::info!(todo = false, "native actions: phone to-do list focus (app opened)");
    }
    DRIVING_PHONE.store(driving && mode != PhoneMode::Off, Ordering::Release);
    pending.then_some(current)
}

/// The native slot this tick's wheel notch presses, if any. Steps the on-foot loadout
/// itself, and keeps watching it for changes made elsewhere while the wheel is idle.
///
/// Safety: on the title's input-update thread, outside SYSTEM_LOCK.
#[allow(clippy::too_many_arguments)]
pub(super) unsafe fn route(
    base: usize,
    cfg: mnk::NativeActionSettings,
    in_world: bool,
    unlocked: bool,
    radial: bool,
    cinematic: bool,
    scene: Option<WheelScene>,
    wheel_allowed: bool,
) -> Option<usize> {
    if !in_world || unlocked {
        clear_wheel();
        None
    } else if let Some(scene) = scene {
        let zoomed = crate::mouselook::view_zoomed();
        let mut target = wheel_target(cfg, scene, radial, zoomed);
        let on_foot = target == Some(WheelTarget::Cycle)
            && crate::vehicle::seat() == crate::vehicle::Seat::None;
        let stick = STICK_CONTEXT.load(Ordering::Acquire);
        if on_foot {
            let busy = cinematic || zoomed || stick != StickContext::Idle as u8;
            target = on_foot_target(wheel_allowed, loadout::verified(), busy);
        }
        let mut pulse = wheel_pulse();
        pulse.discard_reserved(cfg);
        let blocked = on_foot && target.is_none() && pulse.incoming != 0;
        let previous = pulse.active;
        let slot = pulse.route(target, now_ms(), |select| on_foot && slot_bound(select));
        let step = pulse.loadout_step(previous);
        if blocked || (pulse.active.is_some() && pulse.active != previous) {
            static LOGGED: AtomicU32 = AtomicU32::new(0);
            if LOGGED.fetch_add(1, Ordering::Relaxed) < 32 {
                let action = slot.and_then(|slot| match slot {
                    SLOT_SELECT_NEXT => Some(SELECT_NEXT.2),
                    SLOT_SELECT_PREV => Some(SELECT_PREV.2),
                    SLOT_WHEEL_NEXT_FOOT => Some("INPUT_NEXT_WEAPON"),
                    SLOT_WHEEL_PREV_FOOT => Some("INPUT_PREV_WEAPON"),
                    _ => None,
                });
                tracing::info!(
                    ?target, ?action, ?slot, bound = ?slot.map(slot_bound), wheel_allowed,
                    blocked, cinematic, zoomed, stick,
                    direction = ?pulse.active.map(|(dir, _)| dir), "native actions: wheel"
                );
            }
        }
        drop(pulse);
        if target != Some(WheelTarget::Loadout) {
            loadout::reset();
        }
        if let Some(dir) = step {
            // SAFETY: on the input thread outside SYSTEM_LOCK and the pulse mutex.
            unsafe { loadout::step(base, dir, now_ms()) };
        }
        slot
    } else {
        // Input arriving after the context snapshot belongs to the next tick.
        if radial {
            loadout::reset();
        } else {
            loadout::observe(now_ms());
        }
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn loadout_consumes_each_notch_once_and_yields_to_tab() {
        let direct = on_foot_target(true, true, false);
        assert_eq!(direct, Some(WheelTarget::Loadout));
        assert_eq!(on_foot_target(true, false, false), Some(WheelTarget::Cycle));
        assert_eq!(on_foot_target(false, true, false), None);
        assert_eq!(on_foot_target(true, true, true), None);
        let mut p = WheelPulse::default();
        p.receive(-360);
        for (time, expected) in [(0, Some(WheelDir::Down)), (20, None), (100, None), (160, Some(WheelDir::Down))] {
            let previous = p.active;
            assert_eq!(p.route(direct, time, |_| true), None);
            assert_eq!(p.loadout_step(previous), expected);
            assert_eq!(p.phone_direction(time, false), None);
        }
        let previous = p.active;
        p.receive(120);
        assert_eq!(p.route(Some(WheelTarget::Radial), 190, |_| true), Some(SLOT_WHEEL_PREV_HUD));
        assert_eq!(p.loadout_step(previous), None);
        assert_eq!(p.route(direct, 400, |_| true), None);
        assert!(!p.pending());
    }

    #[test]
    fn on_foot_wheel_prefers_selection_and_keeps_one_source_until_release() {
        let cfg = mnk::NativeActionSettings::default();
        let target = wheel_target(cfg, WheelScene::World, false, false);
        for (delta, hash, select, fallback) in [
            (-120, 0xd084_2edf, SLOT_SELECT_NEXT, SLOT_WHEEL_NEXT_FOOT),
            (120, 0xf78d_7337, SLOT_SELECT_PREV, SLOT_WHEEL_PREV_FOOT),
        ] {
            assert_eq!(slot_for_hash(hash), Some(select));
            assert!(CREATED_TARGETS.iter().any(|&(h, s, _)| h == hash && s == select));
            let mut p = WheelPulse::default();
            p.receive(delta * 2);
            assert_eq!(p.route(target, 0, |s| s == select), Some(select));
            assert_eq!(p.route(target, 50, |_| false), Some(select));
            assert_eq!(p.route(target, 100, |_| false), None);
            assert_eq!(p.route(target, 160, |_| false), Some(fallback));
            assert_eq!(p.route(target, 170, |_| true), Some(fallback));
            assert_eq!(p.phone_direction(170, false), None);
        }
    }

    #[test]
    fn reserved_scroll_does_not_leak_or_block_the_other_direction() {
        for (delta, expected) in [(120, WheelDir::Down), (-120, WheelDir::Up)] {
            let cfg = mnk::NativeActionSettings {
                reserve_wheel_up: delta > 0,
                reserve_wheel_down: delta < 0,
                ..Default::default()
            };
            let mut p = WheelPulse::default();
            p.scroll(2 * delta + delta / 2);
            assert!(p.poll(1000).is_some());
            p.receive(delta);
            p.discard_reserved(cfg);
            assert_eq!(p.incoming, 0);
            assert_eq!(p.poll(1001), None);
            assert_eq!(p.rest, 0);
            assert_eq!(p.poll(1002), None);
            p.scroll(-delta);
            p.discard_reserved(cfg);
            assert_eq!(p.poll(1003), Some(expected));
        }
    }

    #[test]
    fn selection_sources_are_exclusive_to_normal_world_scroll() {
        let cfg = mnk::NativeActionSettings::default();
        for (scene, radial, zoomed, expected) in [
            (WheelScene::World, true, false, Some(SLOT_WHEEL_NEXT_HUD)),
            (WheelScene::World, false, true, Some(SLOT_ZOOM_OUT)),
            (WheelScene::PhoneHome, false, false, None),
            (WheelScene::Phone, false, false, None),
            (WheelScene::Blocked, false, false, None),
        ] {
            let mut p = WheelPulse::default();
            p.receive(-120);
            let target = wheel_target(cfg, scene, radial, zoomed);
            assert_eq!(p.route(target, 0, |_| panic!("unexpected selection lookup")), expected);
        }
    }

    #[test]
    fn wheel_chooses_one_destination_and_only_weapon_switch_is_optional() {
        use WheelScene::{Blocked, Phone, PhoneHome, World};
        let mut cfg = mnk::NativeActionSettings::default();
        assert_eq!(wheel_target(cfg, World, false, false), Some(WheelTarget::Cycle));
        assert_eq!(wheel_target(cfg, World, false, true), Some(WheelTarget::Zoom));
        assert_eq!(wheel_target(cfg, Phone, false, true), Some(WheelTarget::Phone));
        assert_eq!(wheel_target(cfg, PhoneHome, false, true), Some(WheelTarget::PhoneHome));
        assert_eq!(wheel_target(cfg, PhoneHome, true, false), Some(WheelTarget::Radial));
        assert_eq!(wheel_target(cfg, World, true, true), Some(WheelTarget::Radial));
        assert_eq!(wheel_target(cfg, Blocked, true, true), None);
        cfg.wheel_weapon_switch = false;
        assert_eq!(wheel_target(cfg, World, true, true), None);
        assert_eq!(wheel_target(cfg, World, false, false), None);
        assert_eq!(wheel_target(cfg, World, false, true), Some(WheelTarget::Zoom));
        assert_eq!(wheel_target(cfg, Phone, false, false), Some(WheelTarget::Phone));
        assert_eq!(wheel_target(cfg, PhoneHome, false, false), Some(WheelTarget::PhoneHome));
        cfg.enabled = false;
        assert_eq!(wheel_target(cfg, Phone, false, false), None);
    }

    #[test]
    fn phone_home_is_distinct_from_apps_and_respects_overlays() {
        use WheelScene::{Phone, PhoneCamera, PhoneHome};
        let home = 0xeac5_f72d;
        let generic = 0x908c_e3b8;
        assert_eq!(wheel_scene([home, generic].into_iter()), PhoneHome);
        assert_eq!(wheel_scene([generic, home].into_iter()), PhoneHome);
        assert_eq!(PHONE_CAMERA, 0x3086_6295);
        for layer in [home, generic, 0x8887_6a14, 0x7f93_b6f9] {
            assert_eq!(wheel_scene([layer, PHONE_CAMERA].into_iter()), PhoneCamera);
            assert_eq!(wheel_scene([PHONE_CAMERA, layer].into_iter()), PhoneCamera);
        }
        for phone in [generic, home, 0x8887_6a14, 0x3086_6295, 0x7f93_b6f9] {
            let expected = match phone {
                PHONE_HOME_UI => PhoneHome,
                PHONE_CAMERA => PhoneCamera,
                _ => Phone,
            };
            assert_eq!(wheel_scene([0, phone].into_iter()), expected);
            assert_eq!(wheel_scene([phone, 0x4ee8_38ec].into_iter()), WheelScene::Blocked);
            assert_eq!(wheel_scene([joaat("PhotoMode"), phone].into_iter()), WheelScene::Blocked);
        }
        assert_eq!(wheel_scene([0, 1].into_iter()), WheelScene::World);
    }

    #[test]
    fn todo_list_scrolls_vertically_and_follows_x_and_b() {
        assert!(todo_after(false, true, false));
        assert!(!todo_after(false, false, true));
        assert!(todo_after(true, true, false));
        assert!(!todo_after(true, false, true));
        assert!(!todo_after(true, true, true));
        let mut p = WheelPulse::default();
        p.receive(120);
        assert_eq!(p.route(Some(WheelTarget::PhoneHome), 0, |_| false), None);
        assert_eq!(p.phone_direction(0, false), Some(PhoneDirection::Left));
        assert_eq!(p.phone_direction(0, true), Some(PhoneDirection::Up));
        p.receive(-120);
        // The next notch follows the first pulse's 70 ms hold and 40 ms gap.
        assert_eq!(p.route(Some(WheelTarget::PhoneHome), 120, |_| false), None);
        assert_eq!(p.phone_direction(120, true), Some(PhoneDirection::Down));
        assert_eq!(p.phone_direction(120, false), Some(PhoneDirection::Right));
    }

    #[test]
    fn phone_home_scrolls_horizontally_and_drops_backlog_on_app_transitions() {
        let home = Some(WheelTarget::PhoneHome);
        let app = Some(WheelTarget::Phone);
        let mut p = WheelPulse::default();
        p.receive(-360);
        assert_eq!(p.route(home, 0, |_| false), None);
        assert_eq!(p.phone_direction(0, false), Some(PhoneDirection::Right));
        assert_eq!(p.phone_direction(100, false), None);
        assert_eq!(p.route(app, 110, |_| false), None);
        assert!(!p.pending());
        p.receive(240);
        assert_eq!(p.route(app, 160, |_| false), None);
        assert_eq!(p.phone_direction(160, false), Some(PhoneDirection::Up));
        p.receive(120);
        assert_eq!(p.route(home, 170, |_| false), None);
        assert_eq!(p.phone_direction(170, false), Some(PhoneDirection::Left));
        assert_eq!(p.route(home, 330, |_| false), None);
        assert!(!p.pending());
    }

    #[test]
    fn phone_context_and_dpad_pulses_exclude_native_wheel_actions() {
        let mut p = WheelPulse::default();
        let phone = Some(WheelTarget::Phone);
        p.receive(60);
        assert_eq!(p.route(phone, 0, |_| false), None);
        assert_eq!(p.phone_direction(0, false), None);
        p.receive(60);
        assert_eq!(p.route(phone, 5, |_| false), None);
        assert_eq!(p.phone_direction(74, false), Some(PhoneDirection::Up));
        assert_eq!(p.phone_direction(75, false), None);
        p.receive(-240);
        assert_eq!(p.route(phone, 165, |_| false), None);
        assert_eq!(p.phone_direction(165, false), Some(PhoneDirection::Down));
        assert_eq!(p.route(Some(WheelTarget::Cycle), 166, |_| false), None);
        assert_eq!(p.phone_direction(166, false), None);
        assert!(!p.pending());
    }

    #[test]
    fn zoom_uses_directional_sources_and_discards_backlog_when_leaving() {
        assert_eq!(slot_for_hash(0xa5bd_cd3c), Some(SLOT_ZOOM_IN));
        assert_eq!(slot_for_hash(0x4305_93aa), Some(SLOT_ZOOM_OUT));
        assert_eq!(slot_for_hash(0x6be9_c207), Some(SLOT_ZOOM_IN));
        assert_eq!(slot_for_hash(0x8a7b_8833), Some(SLOT_ZOOM_OUT));
        for (delta, slot) in [(120, SLOT_ZOOM_IN), (-120, SLOT_ZOOM_OUT)] {
            let mut p = WheelPulse::default();
            p.receive(delta * 3);
            assert_eq!(p.route(Some(WheelTarget::Zoom), 0, |_| false), Some(slot));
            assert_eq!(p.phone_direction(0, false), None);
            assert_eq!(p.route(Some(WheelTarget::Cycle), 120, |_| false), None);
            assert!(!p.pending());
            p.receive(120);
            assert_eq!(p.route(Some(WheelTarget::Cycle), 180, |_| false), Some(SLOT_WHEEL_PREV_FOOT));
            assert_eq!(p.route(None, 190, |_| false), None);
            assert!(!p.pending());
            p.receive(-120);
            assert_eq!(p.route(Some(WheelTarget::Radial), 200, |_| false), Some(SLOT_WHEEL_NEXT_HUD));
        }
    }

    #[test]
    fn fractional_scroll_does_not_cross_scenes_or_swallow_a_new_notch() {
        let mut p = WheelPulse::default();
        p.receive(80);
        assert_eq!(p.route(Some(WheelTarget::Phone), 0, |_| false), None);
        assert!(!p.pending());
        p.receive(40);
        assert_eq!(p.route(Some(WheelTarget::Cycle), 500, |_| false), None);
        p.receive(120);
        assert_eq!(p.route(Some(WheelTarget::Zoom), 600, |_| false), Some(SLOT_ZOOM_IN));
        p.receive(-120);
        assert_eq!(p.route(Some(WheelTarget::Phone), 610, |_| false), None);
        assert_eq!(p.phone_direction(610, false), Some(PhoneDirection::Down));
    }

    #[test]
    fn phone_pulses_hold_70ms_with_40ms_gap() {
        for target in [WheelTarget::Phone, WheelTarget::PhoneHome] {
            let mut p = WheelPulse::default();
            p.receive(-240);
            assert_eq!(p.route(Some(target), 1000, |_| false), None);
            assert!(p.phone_direction(1069, false).is_some());
            assert_eq!(p.route(Some(target), 1070, |_| false), None);
            assert_eq!(p.phone_direction(1070, false), None);
            assert_eq!(p.route(Some(target), 1109, |_| false), None);
            assert_eq!(p.phone_direction(1109, false), None);
            // The second notch starts after the 40 ms gap, 110 ms after the first.
            assert_eq!(p.route(Some(target), 1110, |_| false), None);
            assert!(p.phone_direction(1179, false).is_some());
            assert_eq!(p.phone_direction(1180, false), None);
        }
    }

    #[test]
    fn wheel_pulse_holds_100ms_with_60ms_gap() {
        let mut p = WheelPulse::default();
        // Two downward notches queued.
        p.scroll(-240);
        assert_eq!(p.poll(1000), Some(WheelDir::Down));
        assert_eq!(p.poll(1050), Some(WheelDir::Down));
        assert_eq!(p.poll(1099), Some(WheelDir::Down));
        // Released at 1100 ms; stays in 60 ms gap until 1160 ms.
        assert_eq!(p.poll(1100), None);
        assert_eq!(p.poll(1159), None);
        // Second notch starts at 1160 ms and holds for 100 ms.
        assert_eq!(p.poll(1160), Some(WheelDir::Down));
        assert_eq!(p.poll(1259), Some(WheelDir::Down));
        assert_eq!(p.poll(1260), None);

        // Direction reversal clears opposite-direction backlog.
        p.scroll(-360);
        p.scroll(120);
        assert_eq!(p.poll(1400), Some(WheelDir::Up));
        assert_eq!(p.poll(1600), None);
    }
}
