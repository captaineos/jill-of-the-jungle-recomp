//! Screen handler implementations for each game screen.

pub mod dos_play;
pub mod editor_screen;
pub mod high_score_entry;
pub mod intro_background;
pub mod intro_screens;
pub mod jn_object_layer;
pub mod level_screen;
pub mod map_screen;
mod motion;
pub mod start_menu;

/// Finds the first local CMF track declared in a screen's existing string list.
fn first_music_track(jn: &jill_data::jn::JnFile) -> Option<&str> {
    jn.strings()
        .iter()
        .find_map(|entry| music_track_name(entry.value()))
}

/// Validates a soundtrack directive before it is used as a local filename.
fn music_track_name(directive: &str) -> Option<&str> {
    let name = directive
        .strip_prefix('*')
        .or_else(|| directive.strip_prefix('#'))?;
    let (stem, ext) = name.rsplit_once('.')?;
    (!stem.is_empty()
        && stem.len() <= 8
        && ext.eq_ignore_ascii_case("ddt")
        && stem
            .bytes()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_' || ch == b'-'))
    .then_some(name)
}
