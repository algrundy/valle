use std::{collections::BTreeSet, sync::Arc};

use valle_core::{
    security::{EnvelopeAlgorithm, EnvelopeContext, seal_payload},
    services::ServiceResourceKind,
};
use zeroize::Zeroizing;

use crate::{
    deploy::security::{
        proto::{
            AgeX25519Encryptor, ConfiguredServiceResource, MAXIMUM_SECRET_BYTES, RecipientKey,
            SACT_RESOURCE_SCHEMA_VERSION, SactResourceEnvelope, SecretPlaintext, ServiceIdentity,
            ServiceResourceEntry, ServiceResourceSecret, StaticRecipientKeyProvider,
        },
        service::{mounted::MountedServiceResourceProvider, provider::ServiceSecurity},
    },
    proto::security::VworkerServiceConfig,
};

/// Builds the resource-sealing pipeline from the environment, if it is
/// configured at all.
///
/// The all-or-nothing rule is deliberate. A half-configured security pipeline
/// is the worst of the three states: it looks configured to an operator
/// reading the environment, and it silently seals nothing. So either none of
/// these variables is set — a component-only installation, which needs no
/// credentials — or all three are, and any gap fails startup.
///
/// Valled receives **public** keys only. The matching private age identity
/// lives in the Kubernetes runtime Secret under `service-identity`, is mounted
/// into one init container, and never reaches this process.
pub fn service_security_from_environment() -> anyhow::Result<Option<Arc<ServiceSecurity>>> {
    const RESOURCES: &str = "VALLED_SERVICE_RESOURCES_FILE";
    const KEY_ID: &str = "VALLED_SERVICE_RECIPIENT_KEY_ID";
    const KEYS: &str = "VALLED_SERVICE_RECIPIENT_KEYS_JSON";

    let settings = [RESOURCES, KEY_ID, KEYS].map(|name| {
        (
            name,
            std::env::var(name)
                .ok()
                .filter(|value| !value.trim().is_empty()),
        )
    });
    if settings.iter().all(|(_, value)| value.is_none()) {
        tracing::info!(
            "no service security is configured; only credential-free services can be deployed"
        );
        return Ok(None);
    }
    let missing: Vec<&str> = settings
        .iter()
        .filter(|(_, value)| value.is_none())
        .map(|(name, _)| *name)
        .collect();
    anyhow::ensure!(
        missing.is_empty(),
        "service security is partially configured; {} {} also required",
        missing.join(", "),
        if missing.len() == 1 { "is" } else { "are" }
    );
    let [(_, resources_file), (_, key_id), (_, keys_json)] = settings;
    let (resources_file, key_id, keys_json) = (
        resources_file.expect("checked above"),
        key_id.expect("checked above"),
        keys_json.expect("checked above"),
    );

    // Reading the document here, synchronously, keeps a credential file that
    // cannot be read or parsed from becoming a deployment-time surprise.
    //
    // The buffer is zeroizing for the same reason the async loader's is: this
    // is the complete plaintext of every credential Valled will ever seal, and
    // an ordinary `Vec` would leave it in freed heap for the life of the
    // process.
    //todo
    let document = Zeroizing::new(std::fs::read(&resources_file).map_err(|error| {
        anyhow::anyhow!("{RESOURCES} ({resources_file}) could not be read: {error}")
    })?);
    let resources = MountedServiceResourceProvider::from_slice(&document)
        .map_err(|error| anyhow::anyhow!("{RESOURCES} ({resources_file}) is invalid: {error}"))?;
    let keys = StaticRecipientKeyProvider::from_json(&key_id, &keys_json)
        .map_err(|error| anyhow::anyhow!("{KEYS} is invalid: {error}"))?;

    tracing::info!(
        recipient_key_id = %key_id,
        components = ?resources.components().collect::<Vec<_>>(),
        "service resource sealing is enabled"
    );
    Ok(Some(Arc::new(ServiceSecurity::new(
        Arc::new(resources),
        Arc::new(keys),
        Arc::new(AgeX25519Encryptor),
    ))))
}

/// Checks that the provider supplied a credential for every connection family
/// the resolved native descriptor declares it needs.
///
/// A runner with no resolved descriptor is not checked here: Valled refuses
/// that separately, when it renders the pod, and duplicating the diagnostic
/// would only make the earlier one harder to find.
pub fn require_resource_coverage(
    service_config: &VworkerServiceConfig,
    identity: &ServiceIdentity,
    resources: &[ServiceResourceSecret],
) -> anyhow::Result<()> {
    let Some(native) = &service_config.native else {
        return Ok(());
    };
    let supplied: BTreeSet<ServiceResourceKind> =
        resources.iter().map(|resource| resource.kind).collect();
    let missing: Vec<String> = native
        .descriptor
        .required_resources
        .difference(&supplied)
        .map(ServiceResourceKind::to_string)
        .collect();
    anyhow::ensure!(
        missing.is_empty(),
        "service `{}` in world `{}` requires {} credentials that no provider supplied",
        identity.service_id,
        identity.world_id,
        missing.join(", ")
    );
    Ok(())
}

/// Frames the resource body with the context that must be found again, byte
/// for byte, inside the ciphertext. The framing lives in Core so the init
/// container that opens this cannot drift from the code that wrote it.
pub fn sealed_plaintext(
    context: &EnvelopeContext,
    secret: Zeroizing<Vec<u8>>,
) -> anyhow::Result<SecretPlaintext> {
    Ok(SecretPlaintext(Zeroizing::new(seal_payload(
        context,
        secret.as_slice(),
    )?)))
}

pub fn validate_resource(resource: &ServiceResourceSecret) -> anyhow::Result<()> {
    validate_token("service resource alias", &resource.resource_alias)?;
    validate_token("service resource id", &resource.resource_id)?;
    anyhow::ensure!(
        resource.credential_version > 0,
        "service resource credential version must be positive"
    );
    anyhow::ensure!(
        !resource.secret.is_empty(),
        "service resource secret is empty"
    );
    anyhow::ensure!(
        resource.secret.len() <= MAXIMUM_SECRET_BYTES,
        "service resource secret is too large"
    );
    Ok(())
}

pub fn validate_key(key: &RecipientKey) -> anyhow::Result<()> {
    validate_token("recipient key id", &key.key_id)?;
    anyhow::ensure!(
        key.algorithm == EnvelopeAlgorithm::AgeX25519,
        "unsupported recipient-key algorithm"
    );
    key.public_key
        .parse::<age::x25519::Recipient>()
        .map_err(|error| anyhow::anyhow!("invalid age/X25519 recipient: {error}"))?;
    Ok(())
}

pub fn validate_token(label: &str, value: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!value.trim().is_empty(), "{label} is empty");
    anyhow::ensure!(value.len() <= 128, "{label} is too long");
    anyhow::ensure!(
        value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b'-' | b':')),
        "{label} contains an unsupported character"
    );
    Ok(())
}

/// Validates a `components` key: a component id, optionally pinned to a
/// version with `@`. It never becomes a path or a log-line field on its own,
/// but it is the selector a credential is filed under, so the grammar stays as
/// tight as an identifier's plus that one separator.
pub fn validate_component_key(value: &str) -> anyhow::Result<()> {
    let (component, version) = match value.split_once('@') {
        Some((component, version)) => (component, Some(version)),
        None => (value, None),
    };
    validate_token("service resource component", component)?;
    if let Some(version) = version {
        validate_token("service resource component version", version)?;
    }
    Ok(())
}

/// Validates one entry and captures its plaintext.
pub fn configured_resource(
    component: &str,
    entry: ServiceResourceEntry,
) -> anyhow::Result<ConfiguredServiceResource> {
    anyhow::ensure!(
        entry.resource.is_object(),
        "service resource `{}` for component `{component}` must be a JSON object",
        entry.resource_alias
    );
    let envelope: SactResourceEnvelope =
        serde_json::from_value(entry.resource.clone()).map_err(|_| {
            anyhow::anyhow!(
                "service resource `{}` for component `{component}` is not a Sact resource file",
                entry.resource_alias
            )
        })?;
    anyhow::ensure!(
        envelope.schema_version == SACT_RESOURCE_SCHEMA_VERSION,
        "service resource `{}` declares an unsupported Sact resource schema version",
        entry.resource_alias
    );
    // The declared id and the document's own id must agree. They become the
    // envelope route and the filename respectively, and a mismatch would mount
    // one credential under another's name.
    anyhow::ensure!(
        envelope.resource_id == entry.resource_id,
        "service resource `{}` declares id `{}` but its document says `{}`",
        entry.resource_alias,
        entry.resource_id,
        envelope.resource_id
    );

    if envelope.kind == ServiceResourceKind::HttpTarget {
        validate_http_target(&entry.resource_alias, &entry.resource)?;
    }

    let document = Zeroizing::new(serde_json::to_vec(&entry.resource)?);
    anyhow::ensure!(
        document.len() <= MAXIMUM_SECRET_BYTES,
        "service resource `{}` is too large to seal",
        entry.resource_alias
    );
    Ok(ConfiguredServiceResource {
        resource_alias: entry.resource_alias,
        resource_id: entry.resource_id,
        kind: envelope.kind,
        credential_version: entry.credential_version,
        expires_unix_ms: entry.expires_unix_ms,
        document,
    })
}

/// Mirrors the Sact target services' own check of an `http_target` file, so a
/// document they would refuse fails deployment instead of pod startup. The
/// origin, headers and proxy are fixed here; a job can only name a path.
/// Messages never quote values: headers routinely carry credentials.
fn validate_http_target(alias: &str, resource: &serde_json::Value) -> anyhow::Result<()> {
    let invalid = |what: &str| anyhow::anyhow!("http_target resource `{alias}` has {what}");
    let fields = resource.as_object().ok_or_else(|| invalid("no fields"))?;
    for key in fields.keys() {
        anyhow::ensure!(
            matches!(
                key.as_str(),
                "schema_version"
                    | "resource_id"
                    | "kind"
                    | "base_url"
                    | "headers"
                    | "proxy_url"
                    | "proxy_token"
                    | "proxy_ca_pem"
                    | "allow_http"
            ),
            "http_target resource `{alias}` has unknown field `{key}`"
        );
    }
    let allow_http = match fields.get("allow_http") {
        None => false,
        Some(serde_json::Value::Bool(value)) => *value,
        Some(_) => return Err(invalid("a non-boolean allow_http")),
    };
    let checked_url = |name: &str| -> anyhow::Result<Option<url::Url>> {
        let Some(value) = fields.get(name) else {
            return Ok(None);
        };
        let url = value
            .as_str()
            .and_then(|text| url::Url::parse(text).ok())
            .ok_or_else(|| invalid(&format!("an invalid {name}")))?;
        anyhow::ensure!(
            (url.scheme() == "https" || (allow_http && url.scheme() == "http"))
                && url.has_host()
                && url.username().is_empty()
                && url.password().is_none()
                && url.query().is_none()
                && url.fragment().is_none(),
            invalid(&format!("an invalid {name}"))
        );
        Ok(Some(url))
    };
    let base = checked_url("base_url")?.ok_or_else(|| invalid("no base_url"))?;
    anyhow::ensure!(
        base.path() == "/",
        invalid("a base_url that is not an origin")
    );
    let proxy = checked_url("proxy_url")?;
    // Vproxy runner-egress credential and the CA for its TLS listener; both
    // only make sense with a proxy.
    if let Some(token) = fields.get("proxy_token") {
        anyhow::ensure!(
            proxy.is_some()
                && token.as_str().is_some_and(|t| {
                    (16..=1024).contains(&t.len()) && t.bytes().all(|b| b.is_ascii_graphic())
                }),
            invalid("an invalid proxy_token")
        );
    }
    if let Some(pem) = fields.get("proxy_ca_pem") {
        anyhow::ensure!(
            proxy.is_some()
                && pem.as_str().is_some_and(|p| {
                    p.len() <= 16384 && p.trim_start().starts_with("-----BEGIN CERTIFICATE-----")
                }),
            invalid("an invalid proxy_ca_pem")
        );
    }
    if let Some(headers) = fields.get("headers") {
        let headers = headers
            .as_object()
            .ok_or_else(|| invalid("headers that are not an object"))?;
        anyhow::ensure!(headers.len() <= 16, invalid("more than 16 headers"));
        for (name, value) in headers {
            let reserved = [
                "host",
                "content-length",
                "connection",
                "proxy-authorization",
                "user-agent",
            ]
            .iter()
            .any(|reserved| name.eq_ignore_ascii_case(reserved));
            let value_ok = value
                .as_str()
                .is_some_and(|text| text.len() <= 4096 && !text.contains(['\r', '\n']));
            anyhow::ensure!(
                !name.is_empty()
                    && name.len() <= 64
                    && name
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
                    && !reserved
                    && value_ok,
                invalid("an invalid header")
            );
        }
    }
    Ok(())
}

/// Connection ids a generated service configuration names: the string value
/// of every `connection_id` or `*_connection_id` field, at any depth.
pub fn referenced_connections(configuration: &serde_json::Value) -> BTreeSet<String> {
    fn walk(value: &serde_json::Value, found: &mut BTreeSet<String>) {
        match value {
            serde_json::Value::Object(fields) => {
                for (key, value) in fields {
                    if (key == "connection_id" || key.ends_with("_connection_id"))
                        && let Some(id) = value.as_str()
                    {
                        found.insert(id.to_owned());
                    }
                    walk(value, found);
                }
            }
            serde_json::Value::Array(items) => items.iter().for_each(|item| walk(item, found)),
            _ => {}
        }
    }
    let mut found = BTreeSet::new();
    walk(configuration, &mut found);
    found
}

/// Keeps only the resources a runner's configuration names. A service is
/// given the credentials it was configured to use, not every credential its
/// component could use: a Vhttp pipeline for one origin must not receive
/// another origin's target (Vhttp refuses unused resources at startup).
///
/// A configuration that names no connection keeps every resource, as before.
/// A named connection with no resource is refused here, before anything is
/// published, rather than failing when the service starts.
pub fn select_referenced_resources(
    mut resources: Vec<ServiceResourceSecret>,
    service_config: &VworkerServiceConfig,
    identity: &ServiceIdentity,
) -> anyhow::Result<Vec<ServiceResourceSecret>> {
    let Some(native) = &service_config.native else {
        return Ok(resources);
    };
    let referenced = referenced_connections(&native.configuration);
    if referenced.is_empty() {
        return Ok(resources);
    }
    for id in &referenced {
        anyhow::ensure!(
            resources.iter().any(|resource| &resource.resource_alias == id),
            "service `{}` in world `{}` names connection `{id}`, but no sealed resource \
             with that alias is configured for it",
            identity.runner_id,
            identity.world_id
        );
    }
    resources.retain(|resource| referenced.contains(&resource.resource_alias));
    Ok(resources)
}
