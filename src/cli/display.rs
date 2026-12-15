//! Colored CLI tables, JSON output, and brief unit status lines.

use std::io::{self, IsTerminal};

use comfy_table::{
    Attribute as TableAttribute, Cell, Color as TableColor, ContentArrangement, Row, Table,
    presets::UTF8_FULL,
};
use ratatui::style::{Color, Modifier, Style};

use crate::{
    backend::{
        model::{UnitRecord, UnitScope},
        systemctl::TimerListEntry,
    },
    config::StyleConfig,
    tui::columns::{scope_label, state_style, state_summary},
};

fn table_color(color: Color) -> Option<TableColor> {
    Some(match color {
        Color::Reset => return None,
        Color::Black => TableColor::Black,
        Color::Red => TableColor::Red,
        Color::Green => TableColor::Green,
        Color::Yellow => TableColor::Yellow,
        Color::Blue => TableColor::Blue,
        Color::Magenta => TableColor::Magenta,
        Color::Cyan => TableColor::Cyan,
        Color::Gray => TableColor::Grey,
        Color::DarkGray => TableColor::DarkGrey,
        Color::LightRed => TableColor::Red,
        Color::LightGreen => TableColor::Green,
        Color::LightYellow => TableColor::Yellow,
        Color::LightBlue => TableColor::Blue,
        Color::LightMagenta => TableColor::Magenta,
        Color::LightCyan => TableColor::Cyan,
        Color::White => TableColor::White,
        Color::Rgb(r, g, b) => TableColor::Rgb { r, g, b },
        Color::Indexed(n) => TableColor::AnsiValue(n),
    })
}

fn styled_cell(content: impl ToString, style: Style, colorize: bool) -> Cell {
    let mut cell = Cell::new(content.to_string());
    if !colorize {
        return cell;
    }
    if let Some(color) = style.fg.and_then(table_color) {
        cell = cell.fg(color);
    }
    if style.add_modifier.contains(Modifier::BOLD) {
        cell = cell.add_attribute(TableAttribute::Bold);
    }
    if style.add_modifier.contains(Modifier::DIM) {
        cell = cell.add_attribute(TableAttribute::Dim);
    }
    if style.add_modifier.contains(Modifier::ITALIC) {
        cell = cell.add_attribute(TableAttribute::Italic);
    }
    if style.add_modifier.contains(Modifier::UNDERLINED) {
        cell = cell.add_attribute(TableAttribute::Underlined);
    }
    if style.add_modifier.contains(Modifier::CROSSED_OUT) {
        cell = cell.add_attribute(TableAttribute::CrossedOut);
    }
    cell
}

fn new_table() -> Table {
    let mut table = Table::new();
    table.load_style(UTF8_FULL);
    table.set_content_arrangement(ContentArrangement::Dynamic);
    table
}

pub fn render_units_table(units: &[UnitRecord], styles: &StyleConfig) -> String {
    let colorize = io::stdout().is_terminal();
    let mut table = new_table();
    table.set_header(Row::from([
        "SCOPE",
        "UNIT",
        "LOAD",
        "ACTIVE",
        "SUB",
        "DESCRIPTION",
    ]));
    for unit in units {
        let scope_style: Style = match unit.id.scope {
            UnitScope::System => styles.scopes.system.into(),
            UnitScope::User => styles.scopes.user.into(),
        };
        let state = state_style(unit, styles);
        table.add_row(Row::from([
            styled_cell(scope_label(unit.id.scope), scope_style, colorize),
            styled_cell(&unit.id.name, Style::default(), colorize),
            styled_cell(&unit.load_state, state, colorize),
            styled_cell(&unit.active_state, state, colorize),
            styled_cell(&unit.sub_state, state, colorize),
            styled_cell(&unit.description, Style::default(), colorize),
        ]));
    }
    table.to_string()
}

pub fn render_timers_table(
    entries: &[(UnitScope, TimerListEntry)],
    styles: &StyleConfig,
) -> String {
    let colorize = io::stdout().is_terminal();
    let mut table = new_table();
    table.set_header(Row::from(["SCOPE", "TIMER", "NEXT", "LAST", "ACTIVATES"]));
    for (scope, entry) in entries {
        let scope_style: Style = match scope {
            UnitScope::System => styles.scopes.system.into(),
            UnitScope::User => styles.scopes.user.into(),
        };
        table.add_row(Row::from([
            styled_cell(scope_label(*scope), scope_style, colorize),
            styled_cell(&entry.timer, Style::default(), colorize),
            styled_cell(
                entry.next_elapse.as_deref().unwrap_or("-"),
                Style::default(),
                colorize,
            ),
            styled_cell(
                entry.last_trigger.as_deref().unwrap_or("-"),
                Style::default(),
                colorize,
            ),
            styled_cell(
                entry.activates.as_deref().unwrap_or("-"),
                Style::default(),
                colorize,
            ),
        ]));
    }
    table.to_string()
}

pub fn print_units_json(units: &[UnitRecord]) -> anyhow::Result<()> {
    println!("{}", serde_json::to_string_pretty(units)?);
    Ok(())
}

pub fn print_timers_json(entries: &[(UnitScope, TimerListEntry)]) -> anyhow::Result<()> {
    let values: Vec<serde_json::Value> = entries
        .iter()
        .map(|(scope, entry)| {
            serde_json::json!({
                "scope": scope,
                "timer": entry.timer,
                "next_elapse": entry.next_elapse,
                "last_trigger": entry.last_trigger,
                "activates": entry.activates,
            })
        })
        .collect();
    println!("{}", serde_json::to_string_pretty(&values)?);
    Ok(())
}

fn ansi_sgr(style: Style) -> String {
    let mut codes = Vec::new();
    if style.add_modifier.contains(Modifier::BOLD) {
        codes.push("1".to_string());
    }
    if style.add_modifier.contains(Modifier::DIM) {
        codes.push("2".to_string());
    }
    if style.add_modifier.contains(Modifier::ITALIC) {
        codes.push("3".to_string());
    }
    if style.add_modifier.contains(Modifier::UNDERLINED) {
        codes.push("4".to_string());
    }
    if let Some(color) = style.fg {
        let code = match color {
            Color::Reset => None,
            Color::Black => Some("30".to_string()),
            Color::Red => Some("31".to_string()),
            Color::Green => Some("32".to_string()),
            Color::Yellow => Some("33".to_string()),
            Color::Blue => Some("34".to_string()),
            Color::Magenta => Some("35".to_string()),
            Color::Cyan => Some("36".to_string()),
            Color::Gray => Some("37".to_string()),
            Color::DarkGray => Some("90".to_string()),
            Color::LightRed => Some("91".to_string()),
            Color::LightGreen => Some("92".to_string()),
            Color::LightYellow => Some("93".to_string()),
            Color::LightBlue => Some("94".to_string()),
            Color::LightMagenta => Some("95".to_string()),
            Color::LightCyan => Some("96".to_string()),
            Color::White => Some("97".to_string()),
            Color::Rgb(r, g, b) => Some(format!("38;2;{r};{g};{b}")),
            Color::Indexed(n) => Some(format!("38;5;{n}")),
        };
        if let Some(code) = code {
            codes.push(code);
        }
    }
    if codes.is_empty() {
        String::new()
    } else {
        format!("\x1b[{}m", codes.join(";"))
    }
}

/// Print a one-line colored summary of a unit's current state.
pub fn print_brief_status(record: &UnitRecord, styles: &StyleConfig) {
    let colorize = io::stdout().is_terminal();
    let (glyph, _) = state_summary(record);
    let style = state_style(record, styles);
    let mut line = format!(
        "{glyph} {} [{}] — {} ({})",
        record.id.name,
        scope_label(record.id.scope),
        record.active_state,
        record.sub_state
    );
    if !record.description.is_empty() {
        line.push_str(&format!(" — {}", record.description));
    }
    if colorize {
        let sgr = ansi_sgr(style);
        if sgr.is_empty() {
            println!("{line}");
        } else {
            println!("{sgr}{line}\x1b[0m");
        }
    } else {
        println!("{line}");
    }
}
