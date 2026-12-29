use indexmap::IndexMap;

use super::labels::route_label_layout;
use super::layout::Layout;
use super::layout::Options;
use super::layout::layout;
use super::routing::source_connector;
use super::types::Diagram;
use super::types::EdgeStyle;
use super::types::Endpoint;
use super::types::LabelSide;
use super::types::Node;
use super::types::NodeBounds;
use super::types::Route;
use super::types::Shape;
use super::types::SubgraphBounds;
use crate::mermaid::core::canvas::Canvas;
use crate::mermaid::core::canvas::Cell;
use crate::mermaid::core::drawing::BorderChars;
use crate::mermaid::core::drawing::CornerStyle;
use crate::mermaid::core::drawing::Directions;
use crate::mermaid::core::drawing::LineStyle;
use crate::mermaid::core::drawing::ROUNDED;
use crate::mermaid::core::drawing::arrow_head_between;
use crate::mermaid::core::drawing::diamond_chars;
use crate::mermaid::core::drawing::draw_diamond;
use crate::mermaid::core::drawing::draw_frame;
use crate::mermaid::core::drawing::draw_orthogonal_path;
use crate::mermaid::core::drawing::fill_frame_interior;
use crate::mermaid::core::drawing::is_arrow_head;
use crate::mermaid::core::drawing::line_glyph;
use crate::mermaid::core::drawing::merge_line_glyph;
use crate::mermaid::core::geometry::Point;
use crate::mermaid::core::geometry::direction_between;
use crate::mermaid::core::text::LABEL_PADDING_X;
use crate::mermaid::core::text::TextRun;
use crate::mermaid::core::text::parse_lines;
use crate::mermaid::core::text::width;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Style {
    Node,
    Border,
    Edge,
    Label,
    Group,
    GroupLabel,
}

pub type Grid = Canvas<Style>;

/// The attribute bit of italic text.
pub fn italic() -> u8 {
    4
}

/// The attribute bit of bold text.
pub fn bold() -> u8 {
    1
}

fn merge(existing: &Cell<Style>, incoming: Cell<Style>) -> Cell<Style> {
    if incoming.style != Some(Style::Edge) {
        return incoming;
    }
    if existing.style == Some(Style::Label) || incoming.ch == " " {
        return existing.clone();
    }
    if existing.style != Some(Style::Edge) || existing.ch == " " {
        return incoming;
    }
    if is_arrow_head(&existing.ch) {
        return existing.clone();
    }
    if is_arrow_head(&incoming.ch) {
        return incoming;
    }
    let ch = merge_line_glyph(&existing.ch, &incoming.ch, CornerStyle::Rounded).map(str::to_string);
    Cell {
        ch: ch.unwrap_or(incoming.ch),
        ..incoming
    }
}

fn set_rich_text(grid: &mut Grid, x: i32, y: i32, runs: &[TextRun], style: Style) -> i32 {
    let mut offset = 0;
    for run in runs {
        let attributes =
            (if run.italic { italic() } else { 0 }) | (if run.bold { bold() } else { 0 });
        grid.text_with(x + offset, y, &run.text, Some(style), |_| attributes);
        offset += width(&run.text);
    }
    offset
}

fn draw_node(grid: &mut Grid, node: &Node, bounds: &NodeBounds, chars: &BorderChars) {
    let b = &bounds.bounds;
    let (style, border) = (Style::Node, Style::Border);
    match node.shape {
        Shape::Decision => draw_diamond(b, &diamond_chars(chars), |x, y, ch| {
            grid.set(x, y, ch, Some(border))
        }),
        Shape::Subroutine => {
            fill_frame_interior(b, |x, y| grid.set(x, y, " ", Some(style)));
            draw_frame(b, chars, |x, y, ch| grid.set(x, y, ch, Some(border)));
            let left_rail = b.left + 2;
            let right_rail = b.left + b.width - 3;
            let bottom = b.top + b.height - 1;
            grid.set(left_rail, b.top, chars.top_t, Some(border));
            grid.set(right_rail, b.top, chars.top_t, Some(border));
            grid.set(left_rail, bottom, chars.bottom_t, Some(border));
            grid.set(right_rail, bottom, chars.bottom_t, Some(border));
            for y in b.top + 1..bottom {
                grid.set(left_rail, y, chars.vertical, Some(border));
                grid.set(right_rail, y, chars.vertical, Some(border));
            }
        }
        Shape::Database => {
            fill_frame_interior(b, |x, y| grid.set(x, y, " ", Some(style)));
            draw_frame(b, chars, |x, y, ch| grid.set(x, y, ch, Some(border)));
            for y in [b.top + 1, b.top + b.height - 2] {
                grid.set(b.left, y, chars.left_t, Some(border));
                grid.set(b.left + b.width - 1, y, chars.right_t, Some(border));
                for x in b.left + 1..b.left + b.width - 1 {
                    grid.set(x, y, chars.horizontal, Some(border));
                }
            }
        }
        Shape::Box | Shape::Rounded => {
            fill_frame_interior(b, |x, y| grid.set(x, y, " ", Some(style)));
            draw_frame(b, chars, |x, y, ch| grid.set(x, y, ch, Some(border)));
        }
    }
    let text_top = match node.shape {
        Shape::Decision => b.top + (b.height - bounds.lines.len() as i32).div_euclid(2),
        Shape::Database => b.top + 2,
        _ => b.top + 1,
    };
    let lines = parse_lines(&node.label);
    for (index, line) in bounds.lines.iter().enumerate() {
        let x = if node.shape == Shape::Subroutine {
            b.left + 3
        } else {
            b.left + 1.max((b.width - width(line)).div_euclid(2))
        };
        if let Some(parsed) = lines.get(index) {
            set_rich_text(grid, x, text_top + index as i32, &parsed.runs, style);
        }
    }
}

fn draw_subgraph_label(grid: &mut Grid, frame: &SubgraphBounds) {
    if frame.label.is_empty() {
        return;
    }
    let lines = parse_lines(&frame.label);
    let b = &frame.bounds;
    let top = if frame.label_side == LabelSide::Top {
        b.top
    } else {
        b.top + b.height - lines.len() as i32
    };
    for (index, line) in lines.iter().enumerate() {
        let y = top + index as i32;
        grid.text(b.left + 2, y, " ", Some(Style::GroupLabel));
        let label_width = set_rich_text(grid, b.left + 3, y, &line.runs, Style::GroupLabel);
        grid.text(b.left + label_width + 3, y, " ", Some(Style::GroupLabel));
    }
}

fn draw_edge_label(grid: &mut Grid, route: &Route) {
    let label = route_label_layout(route);
    let padding = " ".repeat(LABEL_PADDING_X as usize);
    for (index, line) in parse_lines(&route.edge.label).iter().enumerate() {
        let y = label.point.y + index as i32;
        grid.text(label.point.x, y, &padding, Some(Style::Label));
        let label_width = set_rich_text(
            grid,
            label.point.x + LABEL_PADDING_X,
            y,
            &line.runs,
            Style::Label,
        );
        grid.text(
            label.point.x + label_width + LABEL_PADDING_X,
            y,
            &padding,
            Some(Style::Label),
        );
    }
}

fn draw_routed_edge(grid: &mut Grid, route: &Route) {
    let points = &route.points;
    if points.len() < 2 {
        return;
    }
    let line = match route.edge.style {
        Some(EdgeStyle::Thick) => LineStyle::Heavy,
        Some(EdgeStyle::Dashed) => LineStyle::Dashed,
        None => LineStyle::Single,
    };
    draw_orthogonal_path(points, CornerStyle::Rounded, line, |x, y, ch| {
        grid.set(x, y, ch, Some(Style::Edge))
    });
    let end = points[points.len() - 1];
    let before = points[points.len() - 2];
    if route.edge.arrowhead {
        grid.set(
            end.x,
            end.y,
            arrow_head_between(before, end),
            Some(Style::Edge),
        );
    } else if let Some(direction) = direction_between(before, end) {
        let glyph = line_glyph(
            Directions::of(&[direction]),
            CornerStyle::Square,
            LineStyle::Single,
        );
        grid.set(end.x, end.y, glyph, Some(Style::Edge));
    }
    if !route.edge.label.is_empty() {
        draw_edge_label(grid, route);
    }
}

fn draw_source_connectors(grid: &mut Grid, layout: &Layout) {
    let mut junctions: IndexMap<String, (Directions, bool)> = IndexMap::new();
    for route in &layout.routes {
        let (Some(&source), Some(&next)) = (route.points.first(), route.points.get(1)) else {
            continue;
        };
        let junction = junctions
            .entry(format!("{}:{}:{}", route.edge.from, source.x, source.y))
            .or_insert((Directions::default(), true));
        if let Some(direction) = direction_between(source, next) {
            junction.0.add(direction);
        }
        junction.1 &= route.edge.style == Some(EdgeStyle::Thick);
    }
    for route in &layout.routes {
        let from = layout
            .bounds
            .get(&route.edge.from)
            .map(Endpoint::Node)
            .or_else(|| {
                layout
                    .subgraph_bounds
                    .get(&route.edge.from)
                    .map(Endpoint::Subgraph)
            });
        let (Some(from), Some(&source)) = (from, route.points.first()) else {
            continue;
        };
        let connector = source_connector(from.bounds(), source);
        grid.set(connector.x, connector.y, connector.ch, Some(Style::Edge));
        let connector_point = Point {
            x: connector.x,
            y: connector.y,
        };
        if let Some(direction) = direction_between(source, connector_point)
            && let Some(cell) = grid.cell(source.x, source.y)
            && cell.style != Some(Style::Label)
            && !is_arrow_head(&cell.ch)
        {
            let junction = junctions.get(&format!("{}:{}:{}", route.edge.from, source.x, source.y));
            let mut directions = junction.map(|junction| junction.0).unwrap_or_default();
            directions.add(direction);
            let heavy = junction.map_or(route.edge.style == Some(EdgeStyle::Thick), |junction| {
                junction.1
            });
            let glyph = line_glyph(
                directions,
                CornerStyle::Rounded,
                if heavy {
                    LineStyle::Heavy
                } else {
                    LineStyle::Single
                },
            );
            grid.replace(source.x, source.y, glyph, Some(Style::Edge));
        }
        if route.edge.source_arrowhead
            && let Some(&next) = route.points.get(1)
        {
            grid.set(
                source.x,
                source.y,
                arrow_head_between(next, source),
                Some(Style::Edge),
            );
        }
    }
}

/// `None` where there is no layout, or one too large for the canvas.
pub fn draw(diagram: &Diagram, options: &Options) -> Option<Grid> {
    let layout = layout(diagram, options).ok()?;
    let mut grid = Grid::new(layout.width, layout.height, Some(merge)).ok()?;
    let chars = ROUNDED;
    for subgraph in &layout.diagram.subgraphs {
        if let Some(frame) = layout.subgraph_bounds.get(&subgraph.id) {
            draw_frame(&frame.bounds, &chars, |x, y, ch| {
                grid.set(x, y, ch, Some(Style::Group))
            });
        }
    }
    for route in &layout.routes {
        draw_routed_edge(&mut grid, route);
    }
    for node in &layout.diagram.nodes {
        if let Some(bounds) = layout.bounds.get(&node.id) {
            draw_node(&mut grid, node, bounds, &chars);
        }
    }
    draw_source_connectors(&mut grid, &layout);
    for subgraph in &layout.diagram.subgraphs {
        if let Some(frame) = layout.subgraph_bounds.get(&subgraph.id) {
            draw_subgraph_label(&mut grid, frame);
        }
    }
    Some(grid)
}
