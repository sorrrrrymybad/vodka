// Created by Sorrymybad
//! Tests of the custom branch's changes to the bindings, kept apart from
//! `bindings.rs` so upstream's new tests merge without touching them.

use super::*;

/// Middle click opens the phone: only the old stock pair moves over.
#[test]
fn migrate_only_stock_middle_click() {
    let old = parse("RS = C, MMB\nDpadUp = Up\n").unwrap();
    assert_eq!(old.keys["RS"], ["C"]);
    assert_eq!(old.keys["DpadUp"], ["Up", "Mouse3"]);
    assert_eq!(parse(&format_ini(&old)).unwrap(), old);
    let custom = parse("RS = C, Mouse3\nDpadUp = T\n").unwrap();
    assert_eq!(custom.keys["RS"], ["C", "Mouse3"]);
    assert_eq!(custom.keys["DpadUp"], ["T"]);
}

/// The defaults put middle click on the phone, not on Look Behind.
#[test]
fn defaults_put_middle_click_on_the_phone() {
    let text = format_ini(&Bindings::default());
    assert!(text.contains("RS = C\n"));
    assert!(text.contains("DpadUp = Up, Mouse3\n"));
}
