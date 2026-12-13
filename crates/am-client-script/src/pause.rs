//! Resources' entries in the game's pause menu (`AddPauseMenuEntry`):
//! what a script asks for, checked here. The client puts each entry in
//! the menu between Map and Settings and tells the resource when the
//! player picks it ([`PICKED_EVENT`]).

/// The client event a resource hears when the player picks one of its
/// entries: `(id)`.
pub const PICKED_EVENT: &str = "americanm:pauseMenuEntry";

/// The menu has room for this many resources' entries, all resources
/// together (the client gives them out first come, first served).
pub const ENTRIES_MAX: usize = 4;

/// Characters kept of an entry's label.
pub const LABEL_MAX: usize = 40;

/// What a resource asks of its pause menu entries.
#[derive(Debug, Clone, PartialEq)]
pub enum EntryOp {
    /// `AddPauseMenuEntry`: a new entry, or a new label for the entry with
    /// this id.
    Set { id: String, label: String },
    /// `RemovePauseMenuEntry`.
    Remove { id: String },
}

/// An entry's label as the menu shows it: one line, at most
/// [`LABEL_MAX`] characters, not empty.
pub fn label(s: &str) -> Result<String, String> {
    let l = crate::tabs::one_line(s, LABEL_MAX);
    if l.is_empty() {
        Err("a pause menu entry needs a label".into())
    } else {
        Ok(l)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn labels_are_one_short_line() {
        assert_eq!(label("  Garage\n menu ").unwrap(), "Garage  menu");
        assert_eq!(label(&"x".repeat(60)).unwrap().len(), LABEL_MAX);
        assert!(label(" \t").is_err());
    }
}
