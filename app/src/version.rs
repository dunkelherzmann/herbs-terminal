//! What the program says its version is. Everything that shows it reads this, and `scripts/release.sh` looks for the
//! same text in the built files, so what's released can't say anything else.

const MARKER: &str = "app-version:";
/// Ends the number, or a search for 1.1.4 also finds 1.1.40.
const END: &str = ";";

/// Kept whole in the program, where a built file can be asked for it.
#[used]
static MARKED: &str = concat!("app-version:", env!("HT_SHOWN_VERSION"), ";");

pub fn version() -> &'static str {
    &MARKED[MARKER.len()..MARKED.len() - END.len()]
}
