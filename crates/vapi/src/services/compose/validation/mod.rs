use std::collections::BTreeSet;

use crate::{
    catalog,
    proto::{Anchor, Composition, Diagnostic, Severity, anchor::Target},
    services::compose::{
        aux::{is_blank, symbol_anchor},
        validation::settings::validate_setting_value,
    },
};

mod aux;
pub mod composition;
pub mod settings;

fn structural_diagnostics(composition: &Composition) -> Vec<Diagnostic> {
    let mut diagnostics = Vec::new();

    if composition.symbols.is_empty() {
        diagnostics.push(Diagnostic {
            code: "empty_composition".into(),
            message: "Nothing has been placed yet.".into(),
            severity: Severity::Error as i32,
            anchor: None,
            remedy: "Add a root to begin.".into(),
        });
        return diagnostics;
    }

    let ids: BTreeSet<&str> = composition
        .symbols
        .iter()
        .map(|symbol| symbol.id.as_str())
        .collect();

    for link in &composition.links {
        if !ids.contains(link.from_symbol_id.as_str()) || !ids.contains(link.to_symbol_id.as_str())
        {
            diagnostics.push(Diagnostic {
                code: "dangling_link".into(),
                message: "A connection points at something that is not on the canvas.".into(),
                severity: Severity::Error as i32,
                anchor: Some(Anchor {
                    target: Some(Target::LinkId(link.id.clone())),
                    symbol_id_for_setting: String::new(),
                }),
                remedy: "Remove the connection and draw it again.".into(),
            });
        }
    }

    let fed: BTreeSet<&str> = composition
        .links
        .iter()
        .map(|link| link.to_symbol_id.as_str())
        .collect();

    for symbol in &composition.symbols {
        let Some(item) = catalog::find(&symbol.catalog_ref) else {
            diagnostics.push(Diagnostic {
                code: "unfilled_symbol".into(),
                message: format!("“{}” has no source chosen.", symbol.label),
                severity: Severity::Error as i32,
                anchor: Some(symbol_anchor(&symbol.id)),
                remedy: "Pick what this symbol runs in the inspector.".into(),
            });
            continue;
        };

        for port in item.consumes {
            if port.required && !fed.contains(symbol.id.as_str()) {
                diagnostics.push(Diagnostic {
                    code: "unfed_input".into(),
                    message: format!("“{}” has nothing feeding it.", symbol.label),
                    severity: Severity::Error as i32,
                    anchor: Some(symbol_anchor(&symbol.id)),
                    remedy: format!("Connect something that produces {}.", port.carries),
                });
            }
        }

        for field in item.settings {
            let value = symbol
                .settings
                .as_ref()
                .and_then(|settings| settings.fields.get(field.name));

            if let Err(error) = validate_setting_value(field, value) {
                let missing_or_blank = value.map(is_blank).unwrap_or(true);

                diagnostics.push(Diagnostic {
                    code: if missing_or_blank {
                        "missing_setting".into()
                    } else {
                        "invalid_setting".into()
                    },
                    message: if missing_or_blank {
                        format!(
                            "“{}” needs {}.",
                            symbol.label,
                            field.label.to_ascii_lowercase()
                        )
                    } else {
                        format!(
                            "“{}” has an invalid value for {}.",
                            symbol.label,
                            field.label.to_ascii_lowercase()
                        )
                    },
                    severity: Severity::Error as i32,
                    anchor: Some(Anchor {
                        target: Some(Target::SettingName(field.name.into())),
                        symbol_id_for_setting: symbol.id.clone(),
                    }),
                    remedy: if missing_or_blank {
                        field.help.into()
                    } else {
                        format!("{} ({error})", field.help)
                    },
                });
            }
        }
    }

    diagnostics
}
