use super::Diagram;
use super::FragmentKind;
use super::Head;
use super::placement::GroupPlacement;
use super::placement::HBounds;
use super::placement::StepPlacement;
use super::placement::plan;
use crate::mermaid::core::canvas::Canvas;
use crate::mermaid::core::canvas::SizeError;
use crate::mermaid::core::drawing::DASH;
use crate::mermaid::core::drawing::ROUNDED;
use crate::mermaid::core::text::width;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    Participant,
    Line,
    Words,
}

pub type Grid = Canvas<Style>;

const BORDER: crate::mermaid::core::drawing::BorderChars = ROUNDED;

fn set(grid: &mut Grid, x: i32, y: i32, ch: &str, style: Style) {
    grid.set(x, y, ch, Some(style));
}

fn text(grid: &mut Grid, x: i32, y: i32, value: &str, style: Style) {
    grid.text(x.max(0), y, value, Some(style));
}

fn arrow_head(head: Option<Head>, direction: i32) -> &'static str {
    let right = direction == 1;
    match head {
        Some(Head::Open) => {
            if right {
                ">"
            } else {
                "<"
            }
        }
        Some(Head::Cross) => "✕",
        Some(Head::Async) => {
            if right {
                ")"
            } else {
                "("
            }
        }
        None => {
            if right {
                "→"
            } else {
                "←"
            }
        }
    }
}

/// Where an arrow leaves a lifeline.
fn departure(grid: &mut Grid, x: i32, y: i32, direction: i32) {
    set(
        grid,
        x,
        y,
        if direction == 1 {
            BORDER.left_t
        } else {
            BORDER.right_t
        },
        Style::Line,
    );
}

/// The line of a message: a reply's is dashed.
fn stroke(dashed: bool) -> &'static str {
    if dashed { DASH } else { BORDER.horizontal }
}

fn group_vertical(grid: &mut Grid, x: i32, y: i32) {
    let blank = grid
        .cell(x, y)
        .is_none_or(|cell| cell.ch == " " || cell.ch == BORDER.vertical);
    if blank {
        set(grid, x, y, BORDER.vertical, Style::Line);
    }
}

fn draw_groups(grid: &mut Grid, groups: &[GroupPlacement], bottom: i32) {
    for group in groups {
        for x in group.left..=group.right {
            set(grid, x, 0, BORDER.horizontal, Style::Line);
            set(grid, x, bottom, BORDER.horizontal, Style::Line);
        }
        set(grid, group.left, 0, BORDER.top_left, Style::Line);
        set(grid, group.right, 0, BORDER.top_right, Style::Line);
        set(grid, group.left, bottom, BORDER.bottom_left, Style::Line);
        set(grid, group.right, bottom, BORDER.bottom_right, Style::Line);
        for y in 1..bottom {
            group_vertical(grid, group.left, y);
            group_vertical(grid, group.right, y);
        }
        if !group.label.is_empty() {
            text(grid, group.left + 2, 0, &group.label, Style::Words);
        }
    }
}

fn draw_walls(grid: &mut Grid, bounds: HBounds, start: i32, end: i32) {
    for y in start..=end {
        set(grid, bounds.left, y, BORDER.vertical, Style::Line);
        set(grid, bounds.right, y, BORDER.vertical, Style::Line);
    }
}

pub fn draw(diagram: &Diagram, compact: bool) -> Result<Grid, SizeError> {
    let plan = plan(diagram, compact);
    if plan.width == 0 || plan.height == 0 {
        return Grid::new(0, 0, None);
    }
    let mut grid = Grid::new(plan.width, plan.height, None)?;
    if !plan.groups.is_empty() {
        draw_groups(&mut grid, &plan.groups, plan.height - 1);
    }
    let rows = &plan.rows;
    for participant in &plan.participants {
        let center = participant.center;
        for (index, line) in participant.label_lines.iter().enumerate() {
            text(
                &mut grid,
                center - width(line).div_euclid(2),
                rows.header_y + index as i32,
                line,
                Style::Participant,
            );
        }
        if !compact {
            for x in participant.header_left..=participant.header_right {
                set(
                    &mut grid,
                    x,
                    rows.rule_y,
                    BORDER.horizontal,
                    Style::Participant,
                );
            }
            set(
                &mut grid,
                center,
                rows.rule_y,
                BORDER.top_t,
                Style::Participant,
            );
        }
        for y in rows.lifeline_start..=rows.lifeline_end {
            set(&mut grid, center, y, BORDER.vertical, Style::Line);
        }
    }
    for step in &plan.steps {
        match step {
            StepPlacement::Note { lines, x, y } => {
                for (index, line) in lines.iter().enumerate() {
                    text(&mut grid, *x, y + index as i32, line, Style::Words);
                }
            }
            StepPlacement::Fragment {
                fragment,
                label,
                bounds,
                y,
                walls_before,
            } => {
                if let Some(walls) = walls_before
                    && walls.end >= walls.start
                {
                    draw_walls(&mut grid, walls.bounds, walls.start, walls.end);
                }
                let (left_ch, right_ch) = match fragment.kind {
                    FragmentKind::Alt | FragmentKind::Loop => (BORDER.top_left, BORDER.top_right),
                    FragmentKind::Else => (BORDER.left_t, BORDER.right_t),
                    FragmentKind::End => (BORDER.bottom_left, BORDER.bottom_right),
                };
                for x in bounds.left..=bounds.right {
                    set(&mut grid, x, *y, BORDER.horizontal, Style::Line);
                }
                set(&mut grid, bounds.left, *y, left_ch, Style::Line);
                set(&mut grid, bounds.right, *y, right_ch, Style::Line);
                if !label.is_empty() {
                    text(&mut grid, bounds.left + 2, *y, label, Style::Words);
                }
            }
            StepPlacement::SelfMessage {
                message,
                label_lines,
                center,
                right,
                top,
                bottom,
            } => {
                let (style, line) = (Style::Line, stroke(message.dashed));
                departure(&mut grid, *center, *top, 1);
                for x in center + 1..*right {
                    set(&mut grid, x, *top, line, style);
                }
                set(&mut grid, *right, *top, BORDER.top_right, style);
                for (index, label) in label_lines.iter().enumerate() {
                    let y = top + index as i32 + 1;
                    set(&mut grid, *center, y, BORDER.vertical, Style::Line);
                    text(&mut grid, center + 2, y, label, Style::Words);
                    set(&mut grid, *right, y, BORDER.vertical, style);
                }
                for x in center + 1..*right {
                    set(&mut grid, x, *bottom, line, style);
                }
                let head_x = if message.head.is_none() {
                    *center
                } else {
                    center + 1
                };
                set(
                    &mut grid,
                    head_x,
                    *bottom,
                    arrow_head(message.head, -1),
                    Style::Words,
                );
                set(&mut grid, *right, *bottom, BORDER.bottom_right, style);
            }
            StepPlacement::Message {
                message,
                label_lines,
                label_x,
                label_y,
                arrow_y,
                from_x,
                left,
                right,
                head_x,
                direction,
                inline_label,
            } => {
                let style = Style::Line;
                if inline_label.is_none() {
                    for (index, line) in label_lines.iter().enumerate() {
                        text(
                            &mut grid,
                            *label_x,
                            label_y + index as i32,
                            line,
                            Style::Words,
                        );
                    }
                }
                for x in left + 1..*right {
                    set(&mut grid, x, *arrow_y, stroke(message.dashed), style);
                }
                departure(&mut grid, *from_x, *arrow_y, *direction);
                set(
                    &mut grid,
                    *head_x,
                    *arrow_y,
                    arrow_head(message.head, *direction),
                    Style::Words,
                );
                if let Some(label) = inline_label {
                    text(&mut grid, *label_x, *label_y, label, Style::Words);
                }
            }
        }
    }
    for activation in &plan.activations {
        for y in activation.start..=activation.end {
            if grid
                .cell(activation.center, y)
                .is_some_and(|cell| cell.ch == BORDER.vertical)
            {
                set(&mut grid, activation.center, y, "┃", Style::Line);
            }
        }
    }
    Ok(grid)
}
