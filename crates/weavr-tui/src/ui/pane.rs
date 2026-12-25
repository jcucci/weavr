//! Pane content rendering for the three-pane merge view.
//!
//! This module handles rendering the full document with conflicts highlighted
//! in the left, right, and result panes.

use std::time::Duration;

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph},
    Frame,
};
use weavr_core::HunkState;

use crate::input::InputMode;
use crate::{App, FocusedPane};

use super::document::{
    build_base_document, build_result_document, build_side_document, ResultSuggestions,
};
use super::PaneSide;

/// Renders the left pane showing the "ours" side of the document.
pub fn render_left_pane(frame: &mut Frame, area: Rect, app: &App) {
    render_side_pane(frame, area, app, PaneSide::Left);
}

/// Renders the right pane showing the "theirs" side of the document.
pub fn render_right_pane(frame: &mut Frame, area: Rect, app: &App) {
    render_side_pane(frame, area, app, PaneSide::Right);
}

/// Renders a side pane (left or right) with full document content.
fn render_side_pane(frame: &mut Frame, area: Rect, app: &App, side: PaneSide) {
    let theme = app.theme();
    let is_focused = app.focused_pane() == side.focused_pane();

    let border_style = if is_focused {
        Style::default().fg(theme.ui.border_focused)
    } else {
        Style::default().fg(theme.ui.border_unfocused)
    };

    let highlight_doc = if app.syntax_highlight() {
        app.highlight_cache().and_then(|cache| match side {
            PaneSide::Left => cache.left.as_ref(),
            PaneSide::Right => cache.right.as_ref(),
        })
    } else {
        None
    };

    let content = match app.session() {
        Some(session) => build_side_document(
            session.segments(),
            session.hunks(),
            side,
            app.current_hunk_index(),
            theme,
            *app.diff_config(),
            highlight_doc,
        ),
        None => vec![Line::from(Span::styled(
            "No file loaded",
            Style::default().fg(theme.base.muted),
        ))],
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .title(format!(" {} ", side.title()));

    let paragraph = Paragraph::new(content)
        .block(block)
        .scroll((app.left_right_scroll(), 0));

    frame.render_widget(paragraph, area);
}

/// Renders the base pane showing the common ancestor content for diff3 conflicts.
pub fn render_base_pane(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme();
    let is_focused = app.focused_pane() == FocusedPane::Base;

    let border_style = if is_focused {
        Style::default().fg(theme.ui.border_focused)
    } else {
        Style::default().fg(theme.ui.border_unfocused)
    };

    let highlight_doc = if app.syntax_highlight() {
        app.highlight_cache().and_then(|cache| cache.base.as_ref())
    } else {
        None
    };

    let content = match app.session() {
        Some(session) => build_base_document(
            session.segments(),
            session.hunks(),
            app.current_hunk_index(),
            theme,
            highlight_doc,
        ),
        None => vec![Line::from(Span::styled(
            "No file loaded",
            Style::default().fg(theme.base.muted),
        ))],
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .title(" Base (Ancestor) ");

    let paragraph = Paragraph::new(content)
        .block(block)
        .scroll((app.left_right_scroll(), 0));

    frame.render_widget(paragraph, area);
}

/// Renders the result pane showing the merged output.
#[allow(clippy::too_many_lines)]
pub fn render_result_pane(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme();
    let is_focused = app.focused_pane() == FocusedPane::Result;

    // Edit mode: render the edit buffer instead of normal content
    if let Some(edit_state) = app.edit_state() {
        let border_style = Style::default()
            .fg(theme.base.accent)
            .add_modifier(Modifier::BOLD);

        let content: Vec<Line<'_>> = edit_state
            .lines
            .iter()
            .enumerate()
            .map(|(i, line_text)| {
                let line_num = i + 1;
                let is_cursor_line = i == edit_state.cursor_row;
                let line_num_style = if is_cursor_line {
                    Style::default()
                        .fg(ratatui::style::Color::Yellow)
                        .add_modifier(Modifier::BOLD)
                } else {
                    Style::default().add_modifier(Modifier::DIM)
                };

                Line::from(vec![
                    Span::styled(format!("{line_num:4} "), line_num_style),
                    Span::styled(
                        line_text.as_str(),
                        Style::default().fg(theme.base.foreground),
                    ),
                ])
            })
            .collect();

        let title = match edit_state.sub_mode {
            crate::input::EditSubMode::Insert => " Result [INSERT] ",
            crate::input::EditSubMode::Normal => " Result [EDIT] ",
        };

        let block = Block::default()
            .borders(Borders::ALL)
            .border_type(BorderType::Rounded)
            .border_style(border_style)
            .title(title);

        // Compute scroll from cursor position and viewport height
        // (borders consume 2 rows)
        let viewport_height = area.height.saturating_sub(2) as usize;
        let scroll_offset = edit_state.scroll_offset;
        let scroll_y = if viewport_height > 0 {
            if edit_state.cursor_row < scroll_offset {
                edit_state.cursor_row
            } else if edit_state.cursor_row >= scroll_offset + viewport_height {
                edit_state.cursor_row - viewport_height + 1
            } else {
                scroll_offset
            }
        } else {
            0
        };
        #[allow(clippy::cast_possible_truncation)]
        let scroll_y_u16 = scroll_y as u16;
        let paragraph = Paragraph::new(content)
            .block(block)
            .scroll((scroll_y_u16, 0));

        frame.render_widget(paragraph, area);

        // Set cursor position within the pane
        // Account for border (1) and line number prefix (5 chars: "   1 ")
        #[allow(clippy::cast_possible_truncation)]
        let cursor_x = area.x + 1 + 5 + edit_state.cursor_col as u16;
        #[allow(clippy::cast_possible_truncation)]
        let cursor_y = area.y + 1 + (edit_state.cursor_row as u16).saturating_sub(scroll_y_u16);

        if cursor_x < area.x + area.width && cursor_y < area.y + area.height {
            frame.set_cursor_position((cursor_x, cursor_y));
        }

        return;
    }

    let border_style = if is_focused {
        Style::default().fg(theme.ui.border_focused)
    } else {
        Style::default().fg(theme.ui.border_unfocused)
    };

    let highlight_doc = if app.syntax_highlight() {
        app.highlight_cache()
            .and_then(|cache| cache.result.as_ref())
    } else {
        None
    };

    let content = match app.session() {
        Some(session) => build_result_document(
            session.segments(),
            session.hunks(),
            app.current_hunk_index(),
            theme,
            &ResultSuggestions {
                ai: app.ai_state(),
                ast: app.ast_state(),
                proposals: app.proposal_state(),
            },
            highlight_doc,
        ),
        None => vec![Line::from(Span::styled(
            "No file loaded",
            Style::default().fg(theme.base.muted),
        ))],
    };

    let block = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(border_style)
        .title(" Result ");

    let paragraph = Paragraph::new(content)
        .block(block)
        .scroll((app.result_scroll(), 0));

    frame.render_widget(paragraph, area);
}

/// Renders the title bar with file path and hunk counter.
pub fn render_title_bar(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme();

    let hunk_info = if app.total_hunks() > 0 {
        let resolved_count = app.session().map_or(0, |s| {
            s.hunks()
                .iter()
                .filter(|h| matches!(h.state, HunkState::Resolved(_)))
                .count()
        });

        format!(
            "[{}/{}] ({} resolved)",
            app.current_hunk_index() + 1,
            app.total_hunks(),
            resolved_count
        )
    } else {
        "No conflicts".to_string()
    };

    let mut spans = vec![Span::styled(" weavr ", theme.ui.title), Span::raw("| ")];

    // Add file position indicator in multi-file mode
    if let Some(ref ws) = app.workspace {
        let file_path = ws.current().path.to_string_lossy();
        spans.push(Span::styled(
            format!(
                "[{}/{}] {file_path} ",
                app.current_file_index() + 1,
                app.file_count()
            ),
            Style::default().fg(theme.base.foreground),
        ));
        spans.push(Span::raw("| "));
    }

    spans.push(Span::styled(
        hunk_info,
        Style::default().fg(theme.base.accent),
    ));

    let title = Line::from(spans);
    let paragraph = Paragraph::new(title).style(theme.ui.title.bg(theme.base.background));
    frame.render_widget(paragraph, area);
}

/// Duration before status messages auto-clear.
const STATUS_MESSAGE_DURATION: Duration = Duration::from_secs(3);

/// Renders the status bar with context-sensitive help.
#[allow(clippy::too_many_lines)]
pub fn render_status_bar(frame: &mut Frame, area: Rect, app: &App) {
    let theme = app.theme();

    // Edit mode: show submode-aware indicator
    if app.input_mode() == InputMode::Edit {
        let edit_status = if let Some(edit_state) = app.edit_state() {
            match edit_state.sub_mode {
                crate::input::EditSubMode::Insert => {
                    " -- INSERT -- (Esc: normal | Ctrl+C: discard)".to_string()
                }
                crate::input::EditSubMode::Normal => {
                    " -- EDIT -- (Esc/q: apply | i: insert | Ctrl+C: discard)".to_string()
                }
            }
        } else {
            String::new()
        };
        let status = Paragraph::new(edit_status).style(
            Style::default()
                .fg(theme.base.accent)
                .bg(theme.base.background),
        );
        frame.render_widget(status, area);
        return;
    }

    // Command mode: show the command line
    if app.input_mode() == InputMode::Command {
        let cmd_line = format!(":{}", app.command_buffer());
        let status = Paragraph::new(cmd_line).style(
            Style::default()
                .fg(theme.base.foreground)
                .bg(theme.base.background),
        );
        frame.render_widget(status, area);
        return;
    }

    // Check for status message first (auto-clears after timeout)
    if let Some((msg, timestamp)) = app.status_message() {
        if timestamp.elapsed() < STATUS_MESSAGE_DURATION {
            let status = Paragraph::new(format!(" {msg}")).style(
                Style::default()
                    .fg(theme.base.accent)
                    .bg(theme.base.background),
            );
            frame.render_widget(status, area);
            return;
        }
    }

    // Calculate unresolved count
    let unresolved_count = app.session().map_or(0, |s| {
        s.hunks()
            .iter()
            .filter(|h| matches!(h.state, HunkState::Unresolved))
            .count()
    });

    // Build pane indicator
    let pane_name = match app.focused_pane() {
        FocusedPane::Left => "Left",
        FocusedPane::Base => "Base",
        FocusedPane::Right => "Right",
        FocusedPane::Result => "Result",
    };

    // Build file prefix for multi-file mode
    let file_prefix = if let Some(ref ws) = app.workspace {
        let name = ws.current().display_name();
        format!(
            "[{}/{}] {name} | ",
            app.current_file_index() + 1,
            app.file_count()
        )
    } else {
        String::new()
    };

    // Format: "[2/3] src/lib.rs | Hunk 1/4 | Left pane | 3 unresolved"
    let status_text = if app.total_hunks() > 0 {
        format!(
            " {file_prefix}Hunk {}/{} | {} pane | {} unresolved",
            app.current_hunk_index() + 1,
            app.total_hunks(),
            pane_name,
            unresolved_count
        )
    } else {
        format!(" {file_prefix}{pane_name} pane | No conflicts")
    };

    // Add AI indicator when AI is available
    let ai_indicator = if app.ai_available() {
        if app.ai_state().is_loading() {
            format!(" | AI {}", app.ai_state().spinner_char())
        } else if app
            .current_hunk()
            .is_some_and(|h| app.ai_state().has_suggestion_for(h.id))
        {
            " | AI [ready]".to_string()
        } else {
            " | AI".to_string()
        }
    } else {
        String::new()
    };

    // Add AST indicator when AST merging is available
    let ast_indicator = if app.ast_available() {
        if app
            .current_hunk()
            .is_some_and(|h| app.ast_state().has_suggestion_for(h.id))
        {
            " | AST [ready]".to_string()
        } else {
            " | AST".to_string()
        }
    } else {
        String::new()
    };

    // Build undo/redo indicator
    let undo_redo_indicator = {
        let can_undo = app.can_undo();
        let can_redo = app.can_redo();
        match (can_undo, can_redo) {
            (false, false) => String::new(),
            (true, false) => format!(" | undo({})", app.action_history.undo_count()),
            (false, true) => format!(" | redo({})", app.action_history.redo_count()),
            (true, true) => format!(
                " | undo({}) redo({})",
                app.action_history.undo_count(),
                app.action_history.redo_count()
            ),
        }
    };

    let diff3_indicator = if app.show_base_pane() { " | diff3" } else { "" };

    let prefix =
        format!("{status_text}{undo_redo_indicator}{diff3_indicator}{ai_indicator}{ast_indicator}");
    let prefix_width = Span::raw(&prefix).width();
    let available_width = usize::from(area.width).saturating_sub(prefix_width);

    // Add external proposal indicator (with width-aware rationale summary when on an unresolved proposal hunk)
    let proposal_indicator = build_proposal_status_indicator(app, available_width);

    let full_status = format!("{prefix}{proposal_indicator}");
    let status = Paragraph::new(full_status).style(theme.ui.status.bg(theme.base.background));
    frame.render_widget(status, area);
}

/// Builds the status bar indicator for external proposals on the active file/hunk,
/// fitting the rationale summary within `available_width` terminal columns.
fn build_proposal_status_indicator(app: &App, available_width: usize) -> String {
    let state = app.proposal_state();
    if let Some(hunk_id) = crate::proposal::current_unresolved_hunk_id(app) {
        if let Some(proposal) = state.proposal_for(hunk_id) {
            let badge = proposal
                .confidence
                .map_or_else(|| "Proposal".to_string(), |c| format!("Proposal ({c}%)"));
            if let Some(ref rationale) = proposal.rationale {
                let first_line = rationale
                    .lines()
                    .find(|l| !l.trim().is_empty())
                    .map_or("", str::trim);
                if !first_line.is_empty() {
                    let lead = format!(" | {badge}: ");
                    let lead_width = Span::raw(&lead).width();
                    let summary_budget = available_width.saturating_sub(lead_width);
                    if summary_budget >= 4 {
                        let summary = truncate_display_width(first_line, summary_budget);
                        return format!("{lead}{summary}");
                    }
                    return format!(" | {badge}");
                }
            }
            return format!(" | {badge} [Enter: accept]");
        }
        if state.has_stale_for(hunk_id) {
            return " | Proposal [STALE: hash mismatch]".to_string();
        }
    }

    match (state.pending_count(), state.stale_count()) {
        (0, 0) => String::new(),
        (p, 0) => format!(" | Proposals: {p} left"),
        (0, s) => format!(" | Proposals: {s} stale"),
        (p, s) => format!(" | Proposals: {p} left, {s} stale"),
    }
}

/// Truncates `text` to fit within `max_width` terminal display columns,
/// appending `"..."` when trimmed.
fn truncate_display_width(text: &str, max_width: usize) -> String {
    if Span::raw(text).width() <= max_width {
        return text.to_string();
    }
    let ellipsis = "...";
    let budget = max_width.saturating_sub(ellipsis.len());
    let mut out = String::new();
    let mut width = 0usize;
    let mut buf = [0u8; 4];
    for ch in text.chars() {
        let s = ch.encode_utf8(&mut buf);
        let ch_width = Span::raw(&*s).width();
        if width + ch_width > budget {
            break;
        }
        out.push(ch);
        width += ch_width;
    }
    out.push_str(ellipsis);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::theme::ThemeName;
    use ratatui::{backend::TestBackend, Terminal};

    fn create_test_terminal() -> Terminal<TestBackend> {
        let backend = TestBackend::new(80, 24);
        Terminal::new(backend).unwrap()
    }

    #[test]
    fn render_left_pane_without_session() {
        let mut terminal = create_test_terminal();
        let app = App::new();
        terminal
            .draw(|frame| {
                let area = Rect::new(0, 0, 40, 10);
                render_left_pane(frame, area, &app);
            })
            .unwrap();
    }

    #[test]
    fn render_right_pane_without_session() {
        let mut terminal = create_test_terminal();
        let app = App::new();
        terminal
            .draw(|frame| {
                let area = Rect::new(0, 0, 40, 10);
                render_right_pane(frame, area, &app);
            })
            .unwrap();
    }

    #[test]
    fn render_result_pane_without_session() {
        let mut terminal = create_test_terminal();
        let app = App::new();
        terminal
            .draw(|frame| {
                let area = Rect::new(0, 0, 80, 10);
                render_result_pane(frame, area, &app);
            })
            .unwrap();
    }

    #[test]
    fn render_title_bar_shows_no_conflicts() {
        let mut terminal = create_test_terminal();
        let app = App::new();
        terminal
            .draw(|frame| {
                let area = Rect::new(0, 0, 80, 1);
                render_title_bar(frame, area, &app);
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let title_line: String = (0..buffer.area.width)
            .map(|x| buffer.cell((x, 0)).unwrap().symbol().to_string())
            .collect();
        assert!(title_line.contains("weavr"));
        assert!(title_line.contains("No conflicts"));
    }

    #[test]
    fn render_status_bar_shows_pane_and_conflicts() {
        let mut terminal = create_test_terminal();
        let app = App::new();
        terminal
            .draw(|frame| {
                let area = Rect::new(0, 0, 80, 1);
                render_status_bar(frame, area, &app);
            })
            .unwrap();

        let buffer = terminal.backend().buffer();
        let status_line: String = (0..buffer.area.width)
            .map(|x| buffer.cell((x, 0)).unwrap().symbol().to_string())
            .collect();
        // New format: "Left pane | No conflicts"
        assert!(status_line.contains("Left pane"));
        assert!(status_line.contains("No conflicts"));
    }

    #[test]
    fn pane_side_titles() {
        assert_eq!(PaneSide::Left.title(), "Left (Ours)");
        assert_eq!(PaneSide::Right.title(), "Right (Theirs)");
    }

    #[test]
    fn pane_side_focused_pane() {
        assert_eq!(PaneSide::Left.focused_pane(), FocusedPane::Left);
        assert_eq!(PaneSide::Right.focused_pane(), FocusedPane::Right);
    }

    #[test]
    fn renders_with_different_themes() {
        let mut terminal = create_test_terminal();

        for theme_name in [ThemeName::Dark, ThemeName::Light, ThemeName::Dracula] {
            let app = App::with_theme(theme_name);
            terminal
                .draw(|frame| {
                    let area = Rect::new(0, 0, 40, 10);
                    render_left_pane(frame, area, &app);
                })
                .unwrap();
        }
    }

    #[test]
    fn truncate_display_width_respects_columns_and_wide_chars() {
        assert_eq!(truncate_display_width("short", 10), "short");
        let trimmed = truncate_display_width("hello world from weavr", 10);
        assert!(Span::raw(&trimmed).width() <= 10);
        assert!(trimmed.ends_with("..."));

        // CJK characters occupy 2 terminal columns each
        let cjk = truncate_display_width("日本語テスト文字列", 9);
        assert!(Span::raw(&cjk).width() <= 9);
        assert!(cjk.ends_with("..."));
    }
}
