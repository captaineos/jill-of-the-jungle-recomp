//! Pixel-precise presentation offsets between completed simulation ticks.

use jill_core::RenderCommand;

/// Returns the display position, treating large steps as cuts.
pub(super) fn position(previous: (i32, i32), current: (i32, i32), phase: f64) -> (i32, i32) {
    if current.0.abs_diff(previous.0) > 32 || current.1.abs_diff(previous.1) > 32 {
        return current;
    }
    let phase = phase.clamp(0.0, 1.0);
    let x = f64::from(previous.0) + f64::from(current.0 - previous.0) * phase;
    let y = f64::from(previous.1) + f64::from(current.1 - previous.1) * phase;
    (x.round() as i32, y.round() as i32)
}

/// Repositions a tile, sprite, or world text label (text-tile signs) while
/// retaining its original clip, palette, and text.
pub(super) fn translate(mut command: RenderCommand, delta: (i32, i32)) -> RenderCommand {
    if let RenderCommand::Blit { x, y, .. } | RenderCommand::DrawText { x, y, .. } = &mut command
    {
        *x += delta.0;
        *y += delta.1;
    }
    command
}

#[cfg(test)]
mod tests {
    use super::position;

    #[test]
    fn positions_include_single_pixel_steps_and_match_tick_endpoints() {
        assert_eq!(position((8, -4), (12, 0), 0.0), (8, -4));
        assert_eq!(position((8, -4), (12, 0), 0.25), (9, -3));
        assert_eq!(position((8, -4), (12, 0), 0.75), (11, -1));
        assert_eq!(position((8, -4), (12, 0), 1.0), (12, 0));
    }

    #[test]
    fn large_position_changes_cut_to_the_new_view() {
        assert_eq!(position((50, 10), (4, 10), 0.25), (4, 10));
    }
}
