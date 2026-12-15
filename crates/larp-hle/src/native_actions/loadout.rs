// Created by Sorrymybad
//! On-foot wheel selection for build 1.0.2.1. Layout and equip ABI from
//! FiveNine/truekeys (3d9d54e, crates/controls/src/weapons.rs, GPL-3.0)
//! and the instruction checks in larpcity/larp#4843. No inventory writes.
//! Only read the inventory on a new notch, outside the control system lock.

use super::wheel::WheelDir;
use larp_loader::callhook;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use windows_sys::Win32::System::Diagnostics::Debug::ReadProcessMemory;
use windows_sys::Win32::System::Threading::GetCurrentProcess;

const EQUIP: usize = 0x0053_32f0;
const PROLOGUE: &[u8] = &[
    0x41, 0x57, 0x41, 0x56, 0x56, 0x57, 0x53, 0x48, 0x81, 0xec, 0x60, 0x03, 0, 0,
];
const CALLS: [usize; 3] = [0x0053_2bbd, 0x00a4_ab54, 0x0146_3c01];
const UNARMED: u32 = 0xa271_9263;
const RIGHT: u8 = 1;
const BACK: u8 = (1 << 4) | (1 << 5);
const SETTLE_MS: u64 = 1000;
const TOOLS: [u32; 3] = [0x316c_3f7e, 0x44e7_75a3, 0x6260_cdb7]; // binoculars, flashlight, rod
static VERIFIED: AtomicBool = AtomicBool::new(false);

pub(super) fn verified() -> bool {
    VERIFIED.load(Ordering::Acquire)
}

/// Safety: the mapped build has already passed the full image hash check.
pub(super) unsafe fn verify(base: usize) {
    // SAFETY: these locations are inside the checked image.
    let bytes = |at, len| unsafe { std::slice::from_raw_parts((base + at) as *const u8, len) };
    let ok = bytes(EQUIP, PROLOGUE.len()) == PROLOGUE
        && CALLS
            .iter()
            .all(|&at| callhook::is_call_to(bytes(at, 5), base + at, base + EQUIP));
    VERIFIED.store(ok, Ordering::Release);
    tracing::info!(verified = ok, "native actions: on-foot loadout");
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
#[repr(C, align(16))]
struct Guid([u64; 2]);

impl Guid {
    fn from_bytes(b: &[u8]) -> Self {
        Self([word(b), word(&b[8..])])
    }
}

fn word(b: &[u8]) -> u64 {
    u64::from_le_bytes(b[..8].try_into().unwrap())
}

fn address(value: u64) -> Option<u64> {
    super::ptr_ok(value).then_some(value)
}

// An inventory page may disappear while the title changes characters.
fn copy(at: u64, out: &mut [u8]) -> Option<()> {
    let mut done = 0;
    // SAFETY: the OS checks the source and the destination covers exactly out.len() bytes.
    let ok = unsafe {
        ReadProcessMemory(
            GetCurrentProcess(),
            at as *const _,
            out.as_mut_ptr().cast(),
            out.len(),
            &mut done,
        )
    };
    (ok != 0 && done == out.len()).then_some(())
}

fn read<const N: usize>(at: u64) -> Option<[u8; N]> {
    let mut bytes = [0; N];
    copy(at, &mut bytes)?;
    Some(bytes)
}

fn pointer(at: u64) -> Option<u64> {
    address(u64::from_le_bytes(read(at)?))
}

fn number(at: u64) -> Option<u32> {
    Some(u32::from_le_bytes(read(at)?))
}

// Current (not pending) GUID in each hand, holster and back slot. Slot zero is the right hand.
fn carried(manager: u64) -> Option<[Guid; 6]> {
    let owner = pointer(manager)?;
    let records = read::<{ 6 * 0x28 }>(owner + 0x88)?;
    let mut ids = [Guid::default(); 6];
    for (id, record) in ids.iter_mut().zip(records.chunks_exact(0x28)) {
        let current = word(&record[8..]);
        if current != 0 {
            // Compare the full identifier with the inventory entry. Only the
            // all-zero value denotes an empty slot.
            *id = Guid::from_bytes(&read::<16>(address(current)?)?);
        }
    }
    Some(ids)
}

// Keep the order stable as items move between the right hand and other slots.
fn category(hash: u32, slots: u8, live: u8, firearm: bool, has_ammo: bool) -> Option<u8> {
    if live == 0 || hash == UNARMED || TOOLS.contains(&hash) {
        return None;
    }
    // An actual back slot matched by inventory GUID takes priority over the
    // optional configuration and type flags, which can both be missing.
    if live & BACK != 0 {
        return Some(2);
    }
    if hash == 0 {
        return None;
    }
    if slots & RIGHT == 0 {
        if live & RIGHT != 0 && (slots & BACK != 0 || (slots == 0 && firearm)) {
            return Some(2);
        }
        return None;
    }
    if slots & BACK != 0 {
        Some(2) // back
    } else if slots & 0b1100 != 0 {
        Some(1) // holster
    } else if firearm || has_ammo {
        Some(3)
    } else if slots != 1 {
        Some(0) // melee
    } else {
        None // right-hand-only tool
    }
}

fn slot_mask(config: u64) -> Option<u8> {
    let mut mask = 0;
    for off in [0x28, 0x30, 0x38] {
        let Some(list) = pointer(config + off).and_then(|p| pointer(p + 0x10)) else {
            continue;
        };
        let count = number(list + 0x14)?;
        if count == 0 {
            continue;
        }
        if count > 16 {
            return None;
        }
        let array = pointer(list + 0x18)?;
        for i in 0..count {
            let slot = number(array + u64::from(i) * 4)?;
            if slot < 6 {
                mask |= 1 << slot;
            }
        }
    }
    Some(mask)
}

fn item_info(item: u64) -> Option<(u64, u64, u64, u32)> {
    let part = pointer(item + 0x78)?;
    let def = pointer(part + 0x28)?;
    let info = pointer(def + 0x10)?;
    Some((part, def, info, number(info + 0x20)?))
}

fn classify(item: u64, live: u8) -> Option<(u8, u32)> {
    let details = item_info(item);
    if live & BACK != 0 {
        let hash = details.map_or(0, |(_, _, _, hash)| hash);
        let class = category(hash, 0, live, false, false);
        if class.is_none() {
            tracing::info!(
                hash,
                "native actions: skipping tool or unarmed in back slot"
            );
        }
        return Some((class?, hash));
    }
    let (part, def, info, hash) = details?;
    let mask = pointer(part + 0x30)
        .and_then(slot_mask)
        .filter(|&m| m != 0)
        .or_else(|| pointer(def + 0x100).and_then(slot_mask))
        .unwrap_or(0);
    let firearm = read::<1>(info + 0x364)?[0] & 2 != 0;
    let ammo = !firearm
        && u16::from_le_bytes(read(info + 0x118)?) != 0
        && pointer(info + 0x110)
            .and_then(pointer)
            .and_then(|first| pointer(first + 0x28))
            .and_then(|ammo| number(ammo + 0x20))
            .is_some_and(|hash| hash != 0);
    Some((category(hash, mask, live, firearm, ammo)?, hash))
}

// Remember only the origin of the current hand, never add a cached item to the
// ring. An item still has to match both a live slot and the current inventory.
#[derive(Default)]
struct BackSlots {
    inventory: u64,
    ids: [Guid; 3],
}

impl BackSlots {
    fn update(&mut self, inventory: u64, carried: &[Guid; 6]) -> bool {
        let hand = carried[0];
        let from_back =
            hand != Guid::default() && self.inventory == inventory && self.ids.contains(&hand);
        self.inventory = inventory;
        self.ids = [
            carried[4],
            carried[5],
            if from_back { hand } else { Guid::default() },
        ];
        from_back
    }
}

fn choices(inventory: u64, carried: &[Guid; 6]) -> Option<Vec<Guid>> {
    let tab = pointer(pointer(inventory + 0x18)? + 0x10)?;
    let groups = number(tab + 0x60)? as usize;
    if !groups.is_power_of_two() || groups > 1024 {
        return None;
    }
    let mut bytes = vec![0; groups * 0x190];
    copy(pointer(tab + 0x68)?, &mut bytes)?;
    static BACK_SLOTS: Mutex<BackSlots> = Mutex::new(BackSlots {
        inventory: 0,
        ids: [Guid([0, 0]); 3],
    });
    let from_back = BACK_SLOTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .update(inventory, carried);
    Some(ordered(&bytes, carried, |item, live| {
        let origin = if from_back && live & RIGHT != 0 {
            BACK
        } else {
            live
        };
        classify(item, origin)
    }))
}

fn ordered(
    bytes: &[u8],
    carried: &[Guid; 6],
    describe: impl Fn(u64, u8) -> Option<(u8, u32)>,
) -> Vec<Guid> {
    let mut items = Vec::with_capacity(6);
    let mut matched = 0u8;
    let mut included = 0u8;
    for group in bytes.chunks_exact(0x190) {
        for (&state, entry) in group[..16].iter().zip(group[16..].chunks_exact(24)) {
            if state & 0x80 != 0 {
                continue;
            }
            let id = Guid::from_bytes(entry);
            if id == Guid::default() {
                continue;
            }
            let mut live = 0u8;
            for (index, &slot) in carried.iter().enumerate() {
                if slot == id {
                    live |= 1 << index;
                }
            }
            if live == 0 {
                continue;
            }
            matched |= live;
            let Some(addr) = address(word(&entry[16..])) else {
                tracing::warn!(live, "native actions: invalid inventory item address");
                continue;
            };
            if let Some((class, hash)) = describe(addr, live) {
                included |= live;
                // Long items sort by GUID even when the metadata changes during a swap.
                let order = if class == 2 { 0 } else { hash };
                items.push(((class, order), id));
            }
        }
    }
    items.sort_unstable();
    items.dedup_by_key(|item| item.1);
    tracing::info!(
        back_occupied = carried[4..]
            .iter()
            .filter(|&&id| id != Guid::default())
            .count(),
        back_matched = (matched & BACK).count_ones(),
        back_included = (included & BACK).count_ones(),
        categories = ?items.iter().map(|&((class, _), _)| match class {
            0 => "melee",
            1 => "sidearm",
            2 => "long",
            _ => "other",
        }).collect::<Vec<_>>(),
        "native actions: loadout slots"
    );
    std::iter::once(Guid::default())
        .chain(items.into_iter().map(|item| item.1))
        .collect()
}

#[derive(Clone, Copy)]
struct Selection {
    player: u32,
    from: Guid,
    to: Guid,
    at: u64,
}

fn next(
    items: &[Guid],
    player: u32,
    hand: Guid,
    previous: Option<Selection>,
    dir: WheelDir,
    now: u64,
) -> Option<Selection> {
    if items.len() < 2 {
        return None;
    }
    // While switching items the hand can briefly go empty after stowing the old one.
    // A different equipped item, a player change or a removed target cancels the prediction.
    let pending = previous.filter(|p| {
        p.player == player
            && (p.from == hand || hand == Guid::default())
            && now.saturating_sub(p.at) < SETTLE_MS
            && items.contains(&p.to)
    });
    let current = pending.map_or(hand, |p| p.to);
    let index = items.iter().position(|&id| id == current).unwrap_or(0);
    let to = match dir {
        WheelDir::Down => items[(index + 1) % items.len()],
        WheelDir::Up => items[(index + items.len() - 1) % items.len()],
    };
    Some(Selection {
        player,
        from: hand,
        to,
        at: now,
    })
}

static LAST: Mutex<Option<Selection>> = Mutex::new(None);

pub(super) fn reset() {
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

// Check once after the last animation. The function return alone doesn't tell us
// which item actually ended up in the hand.
pub(super) fn observe(now: u64) {
    let pending = LAST
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .take_if(|p| now.saturating_sub(p.at) >= SETTLE_MS);
    if let Some(p) = pending
        && let Some((player, equipment, _)) = crate::vehicle::on_foot_loadout()
        && player == p.player
        && let Some(ids) = carried(equipment + 0x10)
    {
        tracing::info!(
            matches_request = ids[0] == p.to,
            hand_changed = ids[0] != p.from,
            "native actions: loadout observed"
        );
    }
}

#[repr(C, align(32))]
struct Options([u8; 64]);

/// Safety: called once per wheel press on the checked title's input thread, with no locks held.
pub(super) unsafe fn step(base: usize, dir: WheelDir, now: u64) {
    let previous = LAST.lock().unwrap_or_else(|e| e.into_inner()).take();
    let Some(player) = crate::vehicle::on_foot_loadout() else {
        tracing::info!("native actions: on-foot player loadout unavailable");
        return;
    };
    let (handle, equipment, inventory) = player;
    let manager = equipment + 0x10;
    let Some(ids) = carried(manager) else {
        tracing::warn!("native actions: unable to read carried slots");
        return;
    };
    let Some(items) = choices(inventory, &ids) else {
        tracing::warn!("native actions: unable to read loadout inventory");
        return;
    };
    let Some(choice) = next(&items, handle, ids[0], previous, dir, now) else {
        tracing::info!("native actions: no carried weapons");
        return;
    };
    if !verified()
        || crate::vehicle::on_foot_loadout() != Some(player)
        || carried(manager) != Some(ids)
    {
        return;
    }
    let mut options = Options([0; 64]);
    options.0[..8].copy_from_slice(&0x0000_0003_0000_0002u64.to_le_bytes());
    options.0[13..15].copy_from_slice(&[1, 1]);
    if choice.to == Guid::default() {
        options.0[32..36].copy_from_slice(&UNARMED.to_le_bytes());
    }
    // SAFETY: verified ABI and call sites; the player and all six slots were rechecked above.
    let equip: unsafe extern "system" fn(u64, *const Guid, u32, *const Options) -> u32 =
        unsafe { std::mem::transmute(base + EQUIP) };
    let result = unsafe { equip(manager, &choice.to, 0, &options) };
    *LAST.lock().unwrap_or_else(|e| e.into_inner()) = Some(choice);
    tracing::info!(
        ?dir, count = items.len() - 1, hand = ?items.iter().position(|id| *id == ids[0]),
        requested = ?items.iter().position(|id| *id == choice.to), result,
        "native actions: loadout request"
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use WheelDir::{Down, Up};

    const EMPTY: Guid = Guid([0, 0]);
    const A: Guid = Guid([1, 2]);
    const B: Guid = Guid([3, 4]);
    const C: Guid = Guid([5, 6]);

    #[test]
    fn cycle_wraps_at_unarmed_in_both_directions() {
        let items = [EMPTY, A, B, C];
        for (from, to) in [(EMPTY, A), (A, B), (B, C), (C, EMPTY)] {
            assert_eq!(next(&items, 1, from, None, Down, 10).unwrap().to, to);
            assert_eq!(next(&items, 1, to, None, Up, 10).unwrap().to, from);
        }
        assert!(next(&[EMPTY], 1, EMPTY, None, Down, 0).is_none());
        assert_eq!(next(&[EMPTY, A], 1, A, None, Up, 1).unwrap().to, EMPTY);
    }

    #[test]
    fn rapid_scroll_follows_animation_but_yields_to_external_changes() {
        let items = [EMPTY, A, B, C];
        let prev = next(&items, 1, EMPTY, None, Down, 0);
        assert_eq!(next(&items, 1, EMPTY, prev, Down, 160).unwrap().to, B);
        assert_eq!(next(&items, 1, C, prev, Down, 160).unwrap().to, EMPTY);
        assert_eq!(next(&items, 2, EMPTY, prev, Down, 160).unwrap().to, A);
        assert_eq!(next(&items, 1, EMPTY, prev, Down, 1200).unwrap().to, A);
        assert_eq!(
            next(&[EMPTY, B, C], 1, EMPTY, prev, Down, 160).unwrap().to,
            B
        );
    }

    #[test]
    fn back_slots_stay_in_the_cycle_while_drawing_and_stowing() {
        for back in [1 << 4, 1 << 5] {
            for config in [0, back, back | RIGHT] {
                assert_eq!(category(9, config, back, true, false), Some(2));
                assert_eq!(category(9, config, RIGHT, true, false), Some(2));
                assert_eq!(category(9, config, 0, true, false), None);
            }
            assert_eq!(category(9, back, back, false, false), Some(2));
            assert_eq!(category(0, 0, back, false, false), Some(2));
            assert_eq!(category(UNARMED, 0, back, false, false), None);
            assert_eq!(category(0, 0, RIGHT, false, false), None);
        }
        let items = [EMPTY, A, B, C];
        let drawing = next(&items, 1, A, None, Down, 0);
        assert_eq!(drawing.unwrap().to, B);
        assert_eq!(next(&items, 1, EMPTY, drawing, Down, 160).unwrap().to, C);
        assert_eq!(next(&items, 1, EMPTY, drawing, Up, 160).unwrap().to, A);
        assert_eq!(
            next(&items, 1, EMPTY, drawing, Down, SETTLE_MS).unwrap().to,
            A
        );
    }

    #[test]
    fn only_track_back_items_still_in_the_same_players_hand() {
        let mut origin = BackSlots::default();
        let stowed = [EMPTY, EMPTY, A, B, C, EMPTY];
        let drawn = [C, EMPTY, A, B, EMPTY, EMPTY];
        assert!(!origin.update(1, &stowed));
        assert!(origin.update(1, &drawn));
        assert!(origin.update(1, &drawn));
        assert!(!origin.update(2, &drawn));
        assert!(!origin.update(2, &stowed));
        assert!(!origin.update(2, &[EMPTY; 6]));
        assert!(!origin.update(2, &drawn));
    }

    fn inventory_group(ids: &[Guid]) -> [u8; 0x190] {
        let mut group = [0xffu8; 0x190];
        for (i, id) in ids.iter().enumerate() {
            group[i] = 0;
            let offset = 16 + i * 24;
            for (bytes, value) in
                group[offset..]
                    .chunks_exact_mut(8)
                    .zip([id.0[0], id.0[1], 0x10000 + 8 * i as u64])
            {
                bytes.copy_from_slice(&value.to_le_bytes());
            }
        }
        group
    }

    #[test]
    fn two_sidearms_and_two_long_guns_follow_the_hand_in_both_directions() {
        let d = Guid([7, 0]);
        let stored = Guid([9, 10]);
        let group = inventory_group(&[A, B, C, d, stored]);
        let ring = [EMPTY, A, B, C, d];
        for (i, hand) in ring.into_iter().enumerate() {
            let mut slots = [hand, EMPTY, A, B, C, d];
            if i != 0 {
                slots[i + 1] = EMPTY;
            }
            let choices = ordered(&group, &slots, |addr, live| {
                let n = ((addr - 0x10000) / 8) as usize;
                let config = [RIGHT | 4, RIGHT | 8, 16, 32][n];
                let hash = 10 + n as u32;
                Some((category(hash, config, live, true, false)?, hash))
            });
            assert_eq!(choices, ring);
            assert_eq!(
                next(&choices, 1, hand, None, Down, 0).unwrap().to,
                ring[(i + 1) % 5]
            );
            assert_eq!(
                next(&choices, 1, hand, None, Up, 0).unwrap().to,
                ring[(i + 4) % 5]
            );
        }
    }

    #[test]
    fn carried_only_skips_storage_tools_and_duplicate_slots() {
        let group = inventory_group(&[C, A, B, A]);
        let ids = [A, EMPTY, A, B, EMPTY, EMPTY];
        let ring = ordered(&group, &ids, |addr, _| {
            assert_ne!(addr, 0x10000, "stored item should never be examined");
            if addr == 0x10010 {
                Some((1, 10))
            } else {
                Some((2, 20))
            }
        });
        assert_eq!(ring, [EMPTY, B, A]);
        for tool in TOOLS {
            assert!(category(tool, 0b111111, BACK, true, true).is_none());
        }
        assert!(category(9, 1, RIGHT, false, false).is_none());
        assert!(category(9, 2, 2, true, true).is_none());
        assert!(category(9, 3, RIGHT, false, false).is_some());
        assert!(category(9, 1, RIGHT, true, false).is_some());
    }
}
