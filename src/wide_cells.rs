use ratatui::buffer::Buffer;
use ratatui::buffer::CellDiffOption;
use ratatui::buffer::CellWidth;

/// Remember which cells are covered by wide glyphs in the finished frame.
///
/// Ratatui normally stores a blank in a covered cell. When the glyph goes
/// away, that blank may compare equal to the next frame's blank and never
/// be written. Some terminals, including Neovim's, then keep treating it
/// as a continuation. Marking covered cells makes them differ from real
/// blanks, so they are repainted as soon as they become visible.
pub(crate) fn mark_wide_continuations(buffer: &mut Buffer) {
    let width = usize::from(buffer.area.width);
    if width == 0 {
        return;
    }

    for row in buffer.content.chunks_mut(width) {
        let mut col = 0;
        while let Some(cell) = row.get(col) {
            let end = (col + usize::from(cell.cell_width().max(1))).min(row.len());
            // Preserve Ratatui's special updates behind emoji that some
            // terminals draw one cell wide despite the presentation selector.
            if end > col + 1 && !cell.symbol().contains('\u{fe0f}') {
                for continuation in &mut row[col + 1..end] {
                    continuation.set_diff_option(CellDiffOption::Skip);
                }
            }
            col = end;
        }
    }
}

#[cfg(test)]
mod tests {
    use ratatui::layout::Rect;
    use ratatui::style::Color;
    use ratatui::style::Style;

    use super::*;

    #[test]
    fn the_vacated_half_of_a_wide_glyph_is_written_even_on_default_background() {
        let area = Rect::new(0, 0, 6, 1);
        let mut before = Buffer::empty(area);
        before.set_string(1, 0, "文", Style::new());
        before[(5, 0)].set_symbol("║");

        let mut after = Buffer::empty(area);
        after[(5, 0)].set_symbol("║");
        mark_wide_continuations(&mut before);
        mark_wide_continuations(&mut after);

        let changes: Vec<_> = before
            .diff_iter(&after)
            .map(|(x, _, cell)| (x, cell.symbol()))
            .collect();
        assert_eq!(changes, [(1, " "), (2, " ")]);
        assert_eq!(before.diff_iter(&before).count(), 0);
    }

    #[test]
    fn moving_a_wide_glyph_repaints_the_old_but_not_the_new_continuation() {
        let area = Rect::new(0, 0, 4, 1);
        let red = Style::new().bg(Color::Red);
        let mut before = Buffer::empty(area);
        before.set_string(1, 0, "文", red);
        let mut after = Buffer::empty(area);
        after.set_string(0, 0, "文", red);
        mark_wide_continuations(&mut before);
        mark_wide_continuations(&mut after);

        let changes: Vec<_> = before
            .diff_iter(&after)
            .map(|(x, _, cell)| (x, cell.symbol(), cell.bg))
            .collect();
        assert_eq!(changes, [(0, "文", Color::Red), (2, " ", Color::Reset)]);
    }

    #[test]
    fn an_emoji_with_uncertain_width_can_still_erase_its_trailing_cell() {
        let before = Buffer::with_lines(["xy"]);
        let mut after = Buffer::with_lines(["❤️"]);
        mark_wide_continuations(&mut after);

        let changes: Vec<_> = before
            .diff_iter(&after)
            .map(|(x, _, cell)| (x, cell.symbol()))
            .collect();
        assert_eq!(changes, [(0, "❤️"), (1, " ")]);
    }
}
