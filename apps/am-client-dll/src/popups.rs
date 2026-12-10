//! No game popups in a sandbox (build b99f876b only).
//!
//! The game's own system scripts still tell the player about story things
//! right after the world loads: phone messages about hunger and tiredness,
//! "map updated", tutorial hints. The calls that put them on screen are
//! left out when a game script makes them. Our own calls
//! ([`crate::natives::call`]) do not go through this, so a resource can
//! still be given these popups.
//!
//! One more call is left out the same way: a new game (and a session keeps
//! no saves, so it always looks like one) puts the pause map in the story's
//! first state, which draws no streets at all.

/// A native that shows a popup: handler RVA, the hash it carries, what it shows.
type Popup = (usize, u64, &'static str);

const POPUPS: [Popup; 4] = [
    (0x044c_c680, 0x8b6e_7a69_382f_1ce0, "phone messages"),
    (0x044c_1d30, 0xdec4_39a6_d950_2cab, "ticker lines"),
    (0x044c_1970, 0x808d_0c83_bece_7ace, "hints"),
    (
        0x044c_25c0,
        0x9388_a28d_14c3_4cc7,
        "the story's empty pause map",
    ),
];

/// Turns the game's popups off; says which ones are. A handler that is not
/// the one expected is left alone.
pub fn off() -> String {
    let (found, missing): (Vec<&Popup>, Vec<&Popup>) = POPUPS
        .iter()
        .partition(|p| crate::natives::hash_at(p.0) == Some(p.1));
    crate::natives::mute(found.iter().map(|p| p.0).collect());
    let names = |l: &[&Popup]| l.iter().map(|p| p.2).collect::<Vec<_>>().join(", ");
    match (found.is_empty(), missing.is_empty()) {
        (true, _) => "game popups stay (natives not as expected)".into(),
        (_, true) => format!("game popups off: {}", names(&found)),
        _ => format!(
            "game popups off: {}; not as expected: {}",
            names(&found),
            names(&missing)
        ),
    }
}
