use anyhow::Context;

use crate::{
    catalog,
    proto::{Anchor, Diagnostic, Severity, Symbol as ProtoSymbol, anchor::Target},
};

pub const COMPOSITION_VERSION: u32 = 1;

pub fn error_diagnostic(
    code: &str,
    message: impl Into<String>,
    remedy: impl Into<String>,
    anchor: Option<Anchor>,
) -> Diagnostic {
    Diagnostic {
        code: code.into(),
        message: message.into(),
        severity: Severity::Error as i32,
        anchor,
        remedy: remedy.into(),
    }
}

pub fn setting_anchor(symbol: &ProtoSymbol, setting_name: &str) -> Anchor {
    Anchor {
        target: Some(Target::SettingName(setting_name.into())),
        symbol_id_for_setting: symbol.id.clone(),
    }
}

pub fn link_anchor(link_id: &str) -> Anchor {
    Anchor {
        target: Some(Target::LinkId(link_id.into())),
        symbol_id_for_setting: String::new(),
    }
}

pub fn resolve_port<'a>(
    ports: &'a [catalog::Port],
    requested: &str,
    side: &str,
) -> anyhow::Result<&'a catalog::Port> {
    if requested.trim().is_empty() {
        anyhow::ensure!(
            ports.len() == 1,
            "{side} port must be specified because this symbol has {} ports",
            ports.len()
        );

        return Ok(&ports[0]);
    }

    ports
        .iter()
        .find(|port| port.name == requested)
        .with_context(|| format!("unknown {side} port `{requested}`"))
}
