use anyhow::{Context, bail, ensure};

use valle_core::components::ConfigurationKind;

use crate::catalog;

pub fn validate_setting_value(
    field: &catalog::SettingField,
    value: Option<&prost_types::Value>,
) -> anyhow::Result<()> {
    use prost_types::value::Kind;

    let Some(value) = value else {
        ensure!(
            !field.required,
            "required setting `{}` is missing",
            field.name
        );
        return Ok(());
    };

    let kind = value
        .kind
        .as_ref()
        .with_context(|| format!("setting `{}` has no protobuf value kind", field.name))?;

    match (field.kind, kind) {
        (ConfigurationKind::Text, Kind::StringValue(text)) => {
            ensure!(
                !field.required || !text.trim().is_empty(),
                "required text setting `{}` is blank",
                field.name
            );
        }

        (ConfigurationKind::Choice, Kind::StringValue(choice)) => {
            let choice = choice.trim();

            ensure!(
                !field.required || !choice.is_empty(),
                "required choice setting `{}` is blank",
                field.name
            );

            if !choice.is_empty() && !field.choices.is_empty() {
                ensure!(
                    field.choices.iter().any(|candidate| candidate == choice),
                    "setting `{}` contains unsupported choice `{choice}`",
                    field.name
                );
            }
        }

        (ConfigurationKind::Number, Kind::NumberValue(number)) => {
            ensure!(
                number.is_finite(),
                "setting `{}` must contain a finite number",
                field.name
            );
        }

        // Structure is the release schema's to judge; representability is
        // checked for every setting by `aux::render_setting`.
        (ConfigurationKind::Object, Kind::StructValue(_)) => {}

        (ConfigurationKind::List, Kind::ListValue(list)) => {
            ensure!(
                !field.required || !list.values.is_empty(),
                "required list setting `{}` is empty",
                field.name
            );
        }

        (ConfigurationKind::Toggle, Kind::BoolValue(_)) => {
            // Both true and false are meaningful values.
        }

        (ConfigurationKind::TextList, Kind::ListValue(list)) => {
            ensure!(
                !field.required || !list.values.is_empty(),
                "required list setting `{}` is empty",
                field.name
            );

            for (index, item) in list.values.iter().enumerate() {
                let item_kind = item.kind.as_ref().with_context(|| {
                    format!(
                        "setting `{}` item {index} has no protobuf value kind",
                        field.name
                    )
                })?;

                match item_kind {
                    Kind::StringValue(text) => {
                        ensure!(
                            !text.trim().is_empty(),
                            "setting `{}` item {index} is blank",
                            field.name
                        );
                    }
                    Kind::NullValue(_) => {
                        bail!("setting `{}` item {index} is null", field.name);
                    }
                    _ => {
                        bail!("setting `{}` item {index} must be text", field.name);
                    }
                }
            }
        }

        (_, Kind::NullValue(_)) => {
            bail!("setting `{}` is null", field.name);
        }

        _ => {
            bail!("setting `{}` has the wrong protobuf value type", field.name);
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use prost_types::{ListValue, Value, value::Kind};

    use super::validate_setting_value;
    use crate::catalog::{self, SettingField};

    fn field(catalog_ref: &str, name: &str) -> SettingField {
        let components = catalog::test_component_map();
        catalog::find(catalog_ref, &components)
            .expect("catalog entry exists")
            .catalog()
            .configuration
            .iter()
            .find(|field| field.name == name)
            .expect("setting exists")
            .clone()
    }

    fn value(kind: Kind) -> Value {
        Value { kind: Some(kind) }
    }

    fn text(text: &str) -> Value {
        value(Kind::StringValue(text.into()))
    }

    fn text_list(items: &[&str]) -> Value {
        value(Kind::ListValue(ListValue {
            values: items.iter().map(|item| text(item)).collect(),
        }))
    }

    fn concept() -> SettingField {
        field("catalog/fact-compiler", "concept")
    }

    fn forms() -> SettingField {
        field("catalog/sec-edgar-target", "forms")
    }

    #[test]
    fn missing_kind_is_invalid() {
        let value = Value { kind: None };

        let error =
            validate_setting_value(&concept(), Some(&value)).expect_err("missing kind must fail");

        assert!(
            error.to_string().contains("no protobuf value kind"),
            "{error:#}"
        );
    }

    #[test]
    fn protobuf_null_is_invalid() {
        let value = value(Kind::NullValue(0));

        let error = validate_setting_value(&concept(), Some(&value)).expect_err("null must fail");

        assert!(error.to_string().contains("null"), "{error:#}");
    }

    #[test]
    fn empty_required_string_is_invalid() {
        let value = text("");

        assert!(validate_setting_value(&concept(), Some(&value)).is_err());
    }

    #[test]
    fn whitespace_required_string_is_invalid() {
        let value = text("   \n\t");

        assert!(validate_setting_value(&concept(), Some(&value)).is_err());
    }

    #[test]
    fn useful_string_is_valid() {
        let value = text("RevenueFromContractWithCustomer");

        validate_setting_value(&concept(), Some(&value)).expect("useful text should pass");
    }

    #[test]
    fn empty_required_list_is_invalid() {
        let value = text_list(&[]);

        assert!(validate_setting_value(&forms(), Some(&value)).is_err());
    }

    #[test]
    fn list_of_blank_strings_is_invalid() {
        let value = text_list(&["", "   "]);

        assert!(validate_setting_value(&forms(), Some(&value)).is_err());
    }

    #[test]
    fn list_containing_ten_k_is_valid() {
        let value = text_list(&["10-K"]);

        validate_setting_value(&forms(), Some(&value)).expect("forms containing 10-K should pass");
    }

    #[test]
    fn missing_required_setting_is_invalid() {
        assert!(validate_setting_value(&forms(), None).is_err());
    }

    #[test]
    fn wrong_protobuf_type_is_invalid() {
        let value = value(Kind::NumberValue(10.0));

        assert!(validate_setting_value(&forms(), Some(&value)).is_err());
    }
}
