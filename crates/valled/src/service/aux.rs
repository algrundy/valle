use crate::proto::{domain::ComponentRelease, error::ControlPlaneError};

pub fn validate_release(release: &ComponentRelease) -> Result<(), ControlPlaneError> {
    validate_release_label("component ID", &release.component_id)?;
    validate_release_label("version", &release.version)?;
    if release.component_id != release.descriptor.component_id.as_str()
        || release.version != release.descriptor.version.as_str()
    {
        return Err(ControlPlaneError::Invalid(
            "release identity does not match its descriptor".to_owned(),
        ));
    }
    release
        .descriptor_ref
        .validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
    release
        .descriptor
        .validate()
        .map_err(|error| ControlPlaneError::Invalid(error.to_string()))?;
    Ok(())
}

pub fn validate_release_label(label: &str, value: &str) -> Result<(), ControlPlaneError> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_'))
    {
        return Err(ControlPlaneError::Invalid(format!(
            "{label} is unsafe for catalog storage"
        )));
    }
    Ok(())
}

pub fn validate_subject_segment(label: &str, value: &str) -> Result<(), ControlPlaneError> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
    {
        return Err(ControlPlaneError::Invalid(format!(
            "{label} is unsafe for routing"
        )));
    }
    Ok(())
}
