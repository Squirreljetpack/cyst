//! Clickable status bar chips: scope filters, failed count, preview mode,
//! toast-refresh resume badge, counts, and selection count.

use cba::bring::split::split_on_nesting;
use matchmaker::{Action, config::StatusInteractionSetting, render::MMState, ui::StatusUI};
use ratatui::{
    style::{Modifier, Style},
    text::{Line, Span},
};

use crate::{
    backend::model::ScopeFilter,
    config::StatusStyles,
    tui::{
        action::CystAction,
        columns::UnitItem,
        state::{units::UNITS, view::VIEW},
    },
};

pub const DEFAULT_STATUS_TEMPLATE: &str =
    r"{scope} {failed} {cyan:preview} {blue:status}\s{count} {selection}";

type CystState<'a> = MMState<'a, UnitItem, ()>;

fn chip_style(active: bool, base: impl Into<Style>) -> Style {
    let style: Style = base.into();
    if active {
        style.add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
    } else {
        style
    }
    .add_modifier(Modifier::RAPID_BLINK)
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum PlaceholderKind {
    Scope,
    Failed,
    Preview,
    Status,
    Count,
    Selection,
}

impl PlaceholderKind {
    fn parse(name: &str) -> Option<Self> {
        match name.trim() {
            "scope" => Some(Self::Scope),
            "failed" => Some(Self::Failed),
            "preview" => Some(Self::Preview),
            "status" | "toast" => Some(Self::Status),
            "count" => Some(Self::Count),
            "selection" => Some(Self::Selection),
            _ => None,
        }
    }
}

struct ParsedPlaceholder<'a> {
    kind: PlaceholderKind,
    style_prefix: Option<&'a str>,
    label: Option<&'a str>,
}

fn parse_placeholder(inner: &str) -> Option<ParsedPlaceholder<'_>> {
    if let Some(kind) = PlaceholderKind::parse(inner) {
        return Some(ParsedPlaceholder {
            kind,
            style_prefix: None,
            label: None,
        });
    }
    let (left, right) = inner.split_once(':')?;
    if let Some(kind) = PlaceholderKind::parse(left) {
        return Some(ParsedPlaceholder {
            kind,
            style_prefix: None,
            label: Some(right),
        });
    }
    let (name, label) = right
        .split_once(':')
        .map_or((right, None), |(name, label)| (name, Some(label)));
    let kind = PlaceholderKind::parse(name)?;
    Some(ParsedPlaceholder {
        kind,
        style_prefix: Some(left),
        label,
    })
}

fn resolved_style(base: impl Into<Style>, style_prefix: Option<&str>) -> Style {
    let mut style: Style = base.into();
    if let Some(prefix) = style_prefix {
        let custom = StatusUI::span_from_template(&format!("{prefix}:")).style;
        style = style.patch(custom);
    }
    style
}

fn pop_trailing_space_separator(spans: &mut Vec<Span<'static>>) {
    if spans
        .last()
        .is_some_and(|span| span.content == " " && span.style == Style::default())
    {
        spans.pop();
    }
}

struct StatusInputs {
    scope: ScopeFilter,
    scope_column_visible: bool,
    failed_count: usize,
    failed_active: bool,
    preview_label: String,
    toast_auto_refresh: bool,
    selected_count: usize,
}

fn render_placeholder(
    parsed: ParsedPlaceholder<'_>,
    inputs: &StatusInputs,
    styles: &StatusStyles,
) -> Option<(Span<'static>, Option<String>)> {
    match parsed.kind {
        PlaceholderKind::Scope => {
            let (default_label, base_style) = match (inputs.scope, inputs.scope_column_visible) {
                (ScopeFilter::All, true) => ("[all*]", styles.scope_all),
                (ScopeFilter::All, false) => ("[all]", styles.scope_all),
                (ScopeFilter::System, _) => ("[sys]", styles.scope_system),
                (ScopeFilter::User, _) => ("[usr]", styles.scope_user),
            };
            let label = parsed
                .label
                .map(|text| format!("[{text}]"))
                .unwrap_or_else(|| default_label.to_string());
            let style = chip_style(true, resolved_style(base_style, parsed.style_prefix));
            Some((
                Span::styled(label, style),
                Some(CystAction::CycleScopeChip.to_string()),
            ))
        }
        PlaceholderKind::Failed => {
            if inputs.failed_count == 0 && !inputs.failed_active {
                return None;
            }
            let inner = parsed.label.unwrap_or("failed");
            let style = chip_style(
                inputs.failed_active,
                resolved_style(styles.failed, parsed.style_prefix),
            );
            Some((
                Span::styled(format!("[{inner}]"), style),
                Some(CystAction::FilterFailed.to_string()),
            ))
        }
        PlaceholderKind::Preview => {
            let inner = match parsed.label {
                Some(label) => label.to_string(),
                None => inputs.preview_label.clone(),
            };
            // Color comes from the status template (e.g. {gray:preview}); no ui-config fallback.
            let base = Style::default();
            let style = chip_style(false, resolved_style(base, parsed.style_prefix));
            Some((
                Span::styled(format!("[{inner}]"), style),
                Some("preview:cycle".to_string()),
            ))
        }
        PlaceholderKind::Status => {
            if inputs.toast_auto_refresh {
                return None;
            }
            let inner = parsed.label.unwrap_or("!");
            let base = Style::default();
            let style = chip_style(false, resolved_style(base, parsed.style_prefix));
            Some((
                Span::styled(format!("[{inner}]"), style),
                Some(CystAction::EnableToastRefresh.to_string()),
            ))
        }
        PlaceholderKind::Count => {
            let text = parsed.label.unwrap_or(r"\m/\t").to_string();
            let style = resolved_style(styles.count, parsed.style_prefix);
            Some((Span::styled(text, style), None))
        }
        PlaceholderKind::Selection => {
            if inputs.selected_count == 0 {
                return None;
            }
            let prefix = parsed.label.unwrap_or("sel");
            let style = resolved_style(styles.selection, parsed.style_prefix)
                .add_modifier(Modifier::RAPID_BLINK);
            Some((
                Span::styled(format!("[{prefix}: {}]", inputs.selected_count), style),
                Some(Action::<CystAction>::ClearSelections.to_string()),
            ))
        }
    }
}

fn expand_status_template(
    raw_template: &str,
    inputs: &StatusInputs,
    styles: &StatusStyles,
) -> (Line<'static>, Vec<String>) {
    let template = if raw_template.is_empty() || raw_template == r"\m/\t" {
        DEFAULT_STATUS_TEMPLATE
    } else {
        raw_template
    };

    let Ok(parts) = split_on_nesting(template, ['{', '}']) else {
        return (
            StatusUI::parse_template_to_status_line(template),
            Vec::new(),
        );
    };

    let mut spans: Vec<Span<'static>> = Vec::new();
    let mut interactions: Vec<String> = Vec::new();
    let mut in_nested = !template.starts_with('{');
    let mut trim_leading_space = false;

    for part in parts {
        in_nested = !in_nested;
        let content = part.as_str();
        if in_nested {
            let inner = &content[1..content.len() - 1];
            if let Some(parsed) = parse_placeholder(inner) {
                match render_placeholder(parsed, inputs, styles) {
                    Some((span, action)) => {
                        trim_leading_space = false;
                        spans.push(span);
                        if let Some(action) = action {
                            interactions.push(action);
                        }
                    }
                    None => {
                        if spans.is_empty() {
                            trim_leading_space = true;
                        } else {
                            pop_trailing_space_separator(&mut spans);
                        }
                    }
                }
            } else {
                trim_leading_space = false;
                spans.push(StatusUI::span_from_template(inner));
            }
        } else {
            let text = if trim_leading_space {
                trim_leading_space = false;
                content.strip_prefix(' ').unwrap_or(content)
            } else {
                content
            };
            if !text.is_empty() {
                spans.push(Span::raw(text.to_string()));
            }
        }
    }

    (Line::from(spans), interactions)
}

pub fn update_status(state: &mut CystState<'_>) {
    let inputs = StatusInputs {
        scope: VIEW::scope(),
        scope_column_visible: !state.picker_ui.results.hidden_cols().contains(0),
        failed_count: UNITS::failed_count(),
        failed_active: VIEW::with_filter(|filter| filter.failed_only),
        preview_label: VIEW::preview_mode().to_string(),
        toast_auto_refresh: VIEW::toast_auto_refresh(),
        selected_count: state.selections().len(),
    };
    let (line, interactions) = expand_status_template(
        &state.picker_ui.status.status_config.template,
        &inputs,
        &crate::tui::styles().status,
    );

    state.picker_ui.status.status_config.interactions =
        StatusInteractionSetting::Actions(interactions);
    state.picker_ui.status.set(Some(line));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn inputs(
        toast_auto_refresh: bool,
        failed_count: usize,
        selected_count: usize,
    ) -> StatusInputs {
        StatusInputs {
            scope: ScopeFilter::All,
            scope_column_visible: false,
            failed_count,
            failed_active: false,
            preview_label: "unit".to_string(),
            toast_auto_refresh,
            selected_count,
        }
    }

    #[test]
    fn expands_status_placeholders_and_aligns_click_interactions() {
        let styles = StatusStyles::default();
        let (line, interactions) = expand_status_template(
            r"{scope} {failed} {preview} {status}\s{count} {selection}",
            &inputs(false, 2, 3),
            &styles,
        );
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, r"[all] [failed] [unit] [!]\s\m/\t [sel: 3]");
        assert_eq!(
            interactions,
            vec![
                "CycleScopeChip",
                "FilterFailed",
                "preview:cycle",
                "EnableToastRefresh",
                "ClearSelections",
            ]
        );

        // Omitting conditional chips collapses extra single spaces without breaking alignment.
        let (line, interactions) =
            expand_status_template(DEFAULT_STATUS_TEMPLATE, &inputs(true, 0, 0), &styles);
        let text: String = line.spans.iter().map(|s| s.content.as_ref()).collect();
        assert_eq!(text, r"[all] [unit]\s\m/\t");
        assert_eq!(interactions, vec!["CycleScopeChip", "preview:cycle"]);
    }
}
