use serde::Deserialize;

/// Shape reserved for the future VGate/Vault provider configuration. Keeping
/// it here prevents ad-hoc environment-variable secret loading from becoming
/// the accidental production contract.
#[derive(Debug, Clone, Deserialize)]
#[allow(dead_code)]
struct ExternalSecretProviderStub {
    endpoint: String,
    audience: String,
}

#[cfg(test)]
mod tests {
    use std::{
        collections::{BTreeMap, BTreeSet},
        sync::Arc,
    };

    use super::*;
    use async_trait::async_trait;
    use uuid::Uuid;
    use valang::{CompileOptions, LanguageProfile};
    use valle_core::services::ServiceResourceKind;

    use crate::{
        deploy::{
            planner,
            security::{
                aux::service_security_from_environment,
                proto::{
                    AgeX25519Encryptor, AsyncEnvelopeEncryptor, EncryptedPayload, RecipientKey,
                    SecretPlaintext, ServiceIdentity, ServiceResourceProvider,
                    ServiceResourceSecret, StaticRecipientKeyProvider,
                },
                service::{mounted::MountedServiceResourceProvider, provider::ServiceSecurity},
            },
        },
        proto::deploy::DeploymentConfig,
    };

    struct OneResource;

    #[async_trait]
    impl ServiceResourceProvider for OneResource {
        async fn resources_for(
            &self,
            _service: &ServiceIdentity,
        ) -> anyhow::Result<Vec<ServiceResourceSecret>> {
            Ok(vec![ServiceResourceSecret::new(
                "database",
                "facts-primary",
                ServiceResourceKind::Postgres,
                7,
                None,
                br#"{"url":"postgres://secret"}"#.to_vec(),
            )])
        }
    }

    fn deployment_config() -> DeploymentConfig {
        DeploymentConfig {
            worker_image: "valle/vworker:test".into(),
            plan_bucket: "valle-plans".into(),
            minio_endpoint: "http://unused".into(),
            minio_region: "us-east-1".into(),
            minio_access_key: "development".into(),
            minio_secret_key: "development".into(),
            minio_allow_http: true,
        }
    }

    const RESOURCES_FILE: &str = "VALLED_SERVICE_RESOURCES_FILE";
    const KEY_ID: &str = "VALLED_SERVICE_RECIPIENT_KEY_ID";
    const KEYS_JSON: &str = "VALLED_SERVICE_RECIPIENT_KEYS_JSON";

    fn resource_document() -> String {
        r#"{
          "schema_version": 1,
          "components": {
            "valle:fact-store": [
              {
                "resource_alias": "minio-primary",
                "resource_id": "minio-primary",
                "credential_version": 1,
                "expires_unix_ms": null,
                "resource": {
                  "schema_version": 1,
                  "resource_id": "minio-primary",
                  "kind": "minio",
                  "endpoint": "http://minio.valle.svc.cluster.local:9000",
                  "region": "us-east-1",
                  "access_key_id": "minioadmin",
                  "secret_access_key": "hunter2",
                  "allow_http": true
                }
              }
            ]
          }
        }"#
        .to_owned()
    }

    fn service_identity(component_id: &str, version: Option<&str>) -> ServiceIdentity {
        ServiceIdentity {
            deployment_id: Uuid::now_v7(),
            world_id: "demo".into(),
            runner_id: "fact-store".into(),
            service_id: "fact-store".into(),
            component_id: component_id.into(),
            component_version: version.map(str::to_owned),
        }
    }

    #[tokio::test]
    async fn the_mounted_provider_seals_the_whole_sact_resource_file() -> anyhow::Result<()> {
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;

        let resources = provider
            .resources_for(&service_identity("valle:fact-store", None))
            .await?;

        assert_eq!(resources.len(), 1);
        let resource = &resources[0];
        assert_eq!(resource.resource_alias, "minio-primary");
        assert_eq!(resource.resource_id, "minio-primary");
        assert_eq!(resource.kind, ServiceResourceKind::Minio);
        assert_eq!(resource.credential_version, 1);

        // The plaintext is a complete resource file, so the init container can
        // write exactly what it decrypted rather than assembling a document it
        // never authenticated.
        let document: serde_json::Value = serde_json::from_slice(&resource.secret)?;
        assert_eq!(document["schema_version"], 1);
        assert_eq!(document["resource_id"], "minio-primary");
        assert_eq!(document["kind"], "minio");
        assert_eq!(document["secret_access_key"], "hunter2");
        Ok(())
    }

    #[tokio::test]
    async fn a_component_the_document_does_not_mention_gets_nothing() -> anyhow::Result<()> {
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;

        assert!(
            provider
                .resources_for(&service_identity("some-other-service", None))
                .await?
                .is_empty()
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_versioned_entry_wins_over_the_bare_component_default() -> anyhow::Result<()> {
        let document = resource_document().replace(
            r#""valle:fact-store": ["#,
            r#""valle:fact-store@1.1.0": [
              {
                "resource_alias": "minio-primary",
                "resource_id": "minio-next",
                "resource": {
                  "schema_version": 1,
                  "resource_id": "minio-next",
                  "kind": "minio",
                  "endpoint": "http://minio.valle.svc.cluster.local:9000",
                  "region": "us-east-1",
                  "access_key_id": "rotated",
                  "secret_access_key": "rotated",
                  "allow_http": true
                }
              }
            ],
            "valle:fact-store": ["#,
        );
        let provider = MountedServiceResourceProvider::from_slice(document.as_bytes())?;

        let pinned = provider
            .resources_for(&service_identity("valle:fact-store", Some("1.1.0")))
            .await?;
        let default = provider
            .resources_for(&service_identity("valle:fact-store", Some("1.0.0")))
            .await?;

        assert_eq!(pinned[0].resource_id, "minio-next");
        assert_eq!(default[0].resource_id, "minio-primary");
        Ok(())
    }

    #[test]
    fn a_resource_document_that_contradicts_itself_is_refused() {
        let cases = [
            (
                resource_document().replace(
                    r#""schema_version": 1,
          "components""#,
                    r#""schema_version": 2,
          "components""#,
                ),
                "schema version",
            ),
            (
                // The filed id and the document's own id must agree: they
                // become the envelope route and the filename.
                resource_document().replace(
                    r#""resource_id": "minio-primary",
                "credential_version""#,
                    r#""resource_id": "minio-elsewhere",
                "credential_version""#,
                ),
                "but its document says",
            ),
            (
                resource_document()
                    .replace(r#""credential_version": 1"#, r#""credential_version": 0"#),
                "must be positive",
            ),
            (
                resource_document().replace(r#""kind": "minio""#, r#""kind": "cassandra""#),
                "not a Sact resource file",
            ),
            (
                resource_document().replace(
                    r#""components": {"#,
                    r#""components": {
              "../escape": [],"#,
                ),
                "unsupported character",
            ),
        ];
        for (document, expected) in cases {
            let error = MountedServiceResourceProvider::from_slice(document.as_bytes())
                .expect_err("the document must be refused")
                .to_string();
            assert!(error.contains(expected), "expected {expected}: {error}");
        }
    }

    #[test]
    fn two_aliases_cannot_resolve_to_one_filename() {
        let document = resource_document().replace(
            r#""valle:fact-store": ["#,
            r#""valle:fact-store": [
              {
                "resource_alias": "minio-secondary",
                "resource_id": "minio-primary",
                "resource": {
                  "schema_version": 1,
                  "resource_id": "minio-primary",
                  "kind": "minio",
                  "endpoint": "http://minio:9000",
                  "region": "us-east-1",
                  "access_key_id": "a",
                  "secret_access_key": "b",
                  "allow_http": true
                }
              },"#,
        );
        let error = MountedServiceResourceProvider::from_slice(document.as_bytes())
            .expect_err("a duplicate resource id must be refused")
            .to_string();
        assert!(error.contains("twice"), "{error}");
    }

    /// Serializing a provider-supplied secret must never round-trip a
    /// credential into somewhere it can be logged.
    #[tokio::test]
    async fn the_plaintext_only_ever_lives_in_a_zeroizing_buffer() -> anyhow::Result<()> {
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;
        let resources = provider
            .resources_for(&service_identity("valle:fact-store", None))
            .await?;

        let debug = format!("{provider:?}");
        assert!(!debug.contains("hunter2"), "{debug}");
        assert!(debug.contains("valle:fact-store"));
        // `ServiceResourceSecret` is deliberately neither Debug nor
        // Serialize; the only way to the bytes is the private field, which
        // this module can reach and nothing outside it can.
        assert!(resources[0].secret.ends_with(b"}"));
        Ok(())
    }

    #[tokio::test]
    async fn a_descriptor_requiring_a_credential_no_provider_supplies_fails_configuration()
    -> anyhow::Result<()> {
        struct NothingUseful;

        #[async_trait]
        impl ServiceResourceProvider for NothingUseful {
            async fn resources_for(
                &self,
                _service: &ServiceIdentity,
            ) -> anyhow::Result<Vec<ServiceResourceSecret>> {
                // A MinIO-requiring service handed only a Postgres credential
                // is exactly the "healthy candidate with an empty resource
                // directory" this check exists to prevent.
                Ok(vec![ServiceResourceSecret::new(
                    "database",
                    "facts-primary",
                    ServiceResourceKind::Postgres,
                    1,
                    None,
                    br#"{"schema_version":1,"resource_id":"facts-primary","kind":"postgres"}"#
                        .to_vec(),
                )])
            }
        }

        let mut deployments = service_deployment()?;
        let security = ServiceSecurity::new(
            Arc::new(NothingUseful),
            Arc::new(recipient_keys()?.1),
            Arc::new(AgeX25519Encryptor),
        );

        let error = security
            .configure(&mut deployments)
            .await
            .expect_err("a service whose credentials are missing must not deploy")
            .to_string();

        assert!(error.contains("minio"), "{error}");
        assert!(error.contains("no provider supplied"), "{error}");
        Ok(())
    }

    #[tokio::test]
    async fn a_configured_service_gets_an_envelope_no_two_deployments_share() -> anyhow::Result<()>
    {
        let (identity, keys) = recipient_keys()?;
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;
        let security = ServiceSecurity::new(
            Arc::new(provider),
            Arc::new(keys),
            Arc::new(AgeX25519Encryptor),
        );

        let mut first = service_deployment()?;
        let mut second = service_deployment()?;
        security.configure(&mut first).await?;
        security.configure(&mut second).await?;

        let first = sealed(&first);
        let second = sealed(&second);
        assert_ne!(
            first.context.deployment_id, second.context.deployment_id,
            "each deployment is its own revision"
        );
        // Same plaintext, different deployment: the ciphertexts must not be
        // interchangeable, or a leaked envelope would be replayable.
        assert_ne!(first.ciphertext_base64, second.ciphertext_base64);
        assert_ne!(first.context.envelope_id, second.context.envelope_id);

        // Nothing in the published plan is plaintext.
        let plan = serde_json::to_string(&first)?;
        for secret in ["hunter2", "minioadmin", "minio.valle.svc"] {
            assert!(!plan.contains(secret), "{secret} leaked: {plan}");
        }

        let plaintext = age::decrypt(&identity, &first.ciphertext()?)?;
        assert!(plaintext.ends_with(b"}"));
        assert!(
            String::from_utf8_lossy(&plaintext).contains("hunter2"),
            "the sealed body must be the whole resource file"
        );
        Ok(())
    }

    /// Hands back the store and two HTTP origins, the way a component with
    /// several sealed targets is configured.
    struct SeveralOrigins;

    #[async_trait]
    impl ServiceResourceProvider for SeveralOrigins {
        async fn resources_for(
            &self,
            _service: &ServiceIdentity,
        ) -> anyhow::Result<Vec<ServiceResourceSecret>> {
            let resource = |alias: &str, kind: ServiceResourceKind, kind_name: &str| {
                ServiceResourceSecret::new(
                    alias,
                    alias,
                    kind,
                    1,
                    None,
                    format!(r#"{{"schema_version":1,"resource_id":"{alias}","kind":"{kind_name}"}}"#)
                        .into_bytes(),
                )
            };
            Ok(vec![
                resource("origin-b", ServiceResourceKind::HttpTarget, "http_target"),
                resource("minio-primary", ServiceResourceKind::Minio, "minio"),
                resource("origin-a", ServiceResourceKind::HttpTarget, "http_target"),
            ])
        }
    }

    fn name_connections(
        deployments: &mut [crate::proto::deploy::DeploymentPlan],
        connections: serde_json::Value,
    ) {
        let native = deployments[0]
            .runners
            .iter_mut()
            .find_map(|runner| runner.service.as_mut())
            .and_then(|service| service.native.as_mut())
            .expect("the world contains a native service runner");
        native.configuration["bindings"] = serde_json::json!({ "fetch": connections });
    }

    #[tokio::test]
    async fn a_service_is_sealed_only_the_connections_its_configuration_names()
    -> anyhow::Result<()> {
        let mut deployments = service_deployment()?;
        name_connections(
            &mut deployments,
            serde_json::json!({"store_connection_id": "minio-primary",
                               "target_connection_id": "origin-a"}),
        );
        let security = ServiceSecurity::new(
            Arc::new(SeveralOrigins),
            Arc::new(recipient_keys()?.1),
            Arc::new(AgeX25519Encryptor),
        );

        security.configure(&mut deployments).await?;

        let aliases: Vec<_> = deployments[0]
            .runners
            .iter()
            .find_map(|runner| runner.service.as_ref())
            .unwrap()
            .sealed_resources
            .iter()
            .map(|envelope| envelope.context.resource_alias.clone())
            .collect();
        assert_eq!(aliases, ["minio-primary", "origin-a"]);
        Ok(())
    }

    #[tokio::test]
    async fn a_named_connection_without_a_resource_is_refused() -> anyhow::Result<()> {
        let mut deployments = service_deployment()?;
        name_connections(
            &mut deployments,
            serde_json::json!({"store_connection_id": "minio-primary",
                               "target_connection_id": "origin-c"}),
        );
        let security = ServiceSecurity::new(
            Arc::new(SeveralOrigins),
            Arc::new(recipient_keys()?.1),
            Arc::new(AgeX25519Encryptor),
        );

        let error = security
            .configure(&mut deployments)
            .await
            .expect_err("an unresolvable connection must not deploy")
            .to_string();
        assert!(error.contains("origin-c"), "{error}");
        Ok(())
    }

    #[tokio::test]
    async fn a_provider_failure_aborts_before_anything_is_sealed() -> anyhow::Result<()> {
        struct Broken;

        #[async_trait]
        impl ServiceResourceProvider for Broken {
            async fn resources_for(
                &self,
                _service: &ServiceIdentity,
            ) -> anyhow::Result<Vec<ServiceResourceSecret>> {
                anyhow::bail!("the secret broker is unreachable")
            }
        }

        let mut deployments = service_deployment()?;
        let security = ServiceSecurity::new(
            Arc::new(Broken),
            Arc::new(recipient_keys()?.1),
            Arc::new(AgeX25519Encryptor),
        );

        let error = security
            .configure(&mut deployments)
            .await
            .expect_err("a broker outage must not produce a deployable plan")
            .to_string();

        assert!(error.contains("secret broker"), "{error}");
        assert!(
            deployments[0]
                .runners
                .iter()
                .filter_map(|runner| runner.service.as_ref())
                .all(|service| service.sealed_resources.is_empty())
        );
        Ok(())
    }

    #[tokio::test]
    async fn an_encryption_failure_aborts_before_anything_is_sealed() -> anyhow::Result<()> {
        struct Broken;

        #[async_trait]
        impl AsyncEnvelopeEncryptor for Broken {
            async fn encrypt(
                &self,
                _recipient: RecipientKey,
                _plaintext: SecretPlaintext,
            ) -> anyhow::Result<EncryptedPayload> {
                anyhow::bail!("the cipher is unavailable")
            }
        }

        let mut deployments = service_deployment()?;
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;
        let security = ServiceSecurity::new(
            Arc::new(provider),
            Arc::new(recipient_keys()?.1),
            Arc::new(Broken),
        );

        assert!(security.configure(&mut deployments).await.is_err());
        assert!(
            deployments[0]
                .runners
                .iter()
                .filter_map(|runner| runner.service.as_ref())
                .all(|service| service.sealed_resources.is_empty())
        );
        Ok(())
    }

    fn fact_store_schema() -> anyhow::Result<(valle_core::objects::ObjectRef, Vec<u8>)> {
        crate::deploy::schemas::object_schema_fixture(
            "valle-services",
            "schemas/fact-store/1.0.0/config.schema.json",
        )
    }

    fn fact_store_schemas() -> anyhow::Result<Arc<crate::deploy::schemas::MemorySchemas>> {
        let (reference, bytes) = fact_store_schema()?;
        Ok(Arc::new(
            crate::deploy::schemas::MemorySchemas::default().with(&reference, bytes),
        ))
    }

    #[tokio::test]
    async fn a_credentialed_service_never_reaches_plan_publication_without_security()
    -> anyhow::Result<()> {
        let plans = Arc::new(object_store::memory::InMemory::new());
        let manifest = service_manifest()?;
        let deployer =
            crate::deploy::actuate::Deployer::with_store(deployment_config(), plans.clone())
                .with_native_services(vec![minio_descriptor()?])
                .with_schema_source(fact_store_schemas()?);

        let error = deployer
            .deploy("manifest", &manifest)
            .await
            .expect_err("a service requiring MinIO must not deploy uncredentialed")
            .to_string();

        assert!(
            error.contains("no service security is configured"),
            "{error}"
        );
        assert!(error.contains("minio"), "{error}");
        // Nothing was published: not the runner plan, not the deployment plan.
        use futures_util::StreamExt as _;
        let published = object_store::ObjectStore::list(plans.as_ref(), None)
            .collect::<Vec<_>>()
            .await;
        assert!(
            published.is_empty(),
            "{} objects were published",
            published.len()
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_resource_free_service_deploys_with_no_security_at_all() -> anyhow::Result<()> {
        let plans = Arc::new(object_store::memory::InMemory::new());
        let mut descriptor = minio_descriptor()?;
        descriptor.required_resources.clear();
        let deployer =
            crate::deploy::actuate::Deployer::with_store(deployment_config(), plans.clone())
                .with_native_services(vec![descriptor])
                .with_schema_source(fact_store_schemas()?);

        let deployments = deployer.deploy("manifest", &service_manifest()?).await?;

        assert_eq!(deployments.len(), 1);
        assert!(
            deployments[0]
                .runners
                .iter()
                .filter_map(|runner| runner.service.as_ref())
                .all(|service| service.sealed_resources.is_empty())
        );
        Ok(())
    }

    #[tokio::test]
    async fn a_component_only_world_deploys_with_no_security_at_all() -> anyhow::Result<()> {
        let manifest = valang::compile(
            r#"
system normalize {
 version: 1.0.0
 uses: valle:normalize@1.0.0
 match: { all: [raw] }
 reads: [raw]
 writes: [normalized]
}
world demo { version: 1.0.0
 systems: [normalize@1.0.0] }
"#,
            CompileOptions::system(LanguageProfile::Valle),
        )?;
        let deployer = crate::deploy::actuate::Deployer::with_store(
            deployment_config(),
            Arc::new(object_store::memory::InMemory::new()),
        );

        let deployments = deployer.deploy("manifest", &manifest).await?;

        assert_eq!(deployments.len(), 1);
        assert!(
            deployments[0]
                .runners
                .iter()
                .all(|runner| runner.service.is_none())
        );
        Ok(())
    }

    /// The environment builder mutates process state, so its cases run in one
    /// test under one lock rather than racing each other across threads.
    #[test]
    fn the_startup_builder_is_all_or_nothing() {
        static GUARD: std::sync::Mutex<()> = std::sync::Mutex::new(());
        let _guard = GUARD.lock().unwrap_or_else(|error| error.into_inner());

        let scratch = std::env::temp_dir().join(format!(
            "valled-service-resources-{}.json",
            std::process::id()
        ));
        std::fs::write(&scratch, resource_document()).unwrap();
        let keys = format!(
            r#"{{"service-key-v1":"{}"}}"#,
            age::x25519::Identity::generate().to_public()
        );

        let set = |values: &[(&str, Option<&str>)]| {
            for name in [RESOURCES_FILE, KEY_ID, KEYS_JSON] {
                unsafe { std::env::remove_var(name) };
            }
            for (name, value) in values {
                if let Some(value) = value {
                    unsafe { std::env::set_var(name, value) };
                }
            }
        };

        // A component-only installation needs none of this and must start.
        set(&[]);
        assert!(
            service_security_from_environment()
                .expect("an unconfigured installation must start")
                .is_none()
        );

        let complete: [(&str, Option<&str>); 3] = [
            (RESOURCES_FILE, Some(scratch.to_str().unwrap())),
            (KEY_ID, Some("service-key-v1")),
            (KEYS_JSON, Some(&keys)),
        ];

        // Every proper subset is a misconfiguration, not a partial feature: it
        // reads as "configured" to an operator and seals nothing.
        for omitted in 0..complete.len() {
            let mut partial = complete;
            partial[omitted].1 = None;
            set(&partial);
            let error = match service_security_from_environment() {
                Err(error) => error.to_string(),
                Ok(_) => panic!("a partial configuration must fail startup"),
            };
            assert!(error.contains("partially configured"), "{error}");
            assert!(error.contains(complete[omitted].0), "{error}");
        }

        set(&complete);
        assert!(
            service_security_from_environment()
                .expect("a complete configuration must build")
                .is_some()
        );

        // A named file that is not there is a startup failure, not a silent
        // "no credentials".
        set(&[
            (RESOURCES_FILE, Some("/nonexistent/service-resources.json")),
            (KEY_ID, Some("service-key-v1")),
            (KEYS_JSON, Some(&keys)),
        ]);
        assert!(service_security_from_environment().is_err());

        // So is a key map that does not contain the active key.
        set(&[
            (RESOURCES_FILE, Some(scratch.to_str().unwrap())),
            (KEY_ID, Some("service-key-v9")),
            (KEYS_JSON, Some(&keys)),
        ]);
        assert!(service_security_from_environment().is_err());

        set(&[]);
        let _ = std::fs::remove_file(&scratch);
    }

    fn service_manifest() -> anyhow::Result<valang::ValangManifest> {
        Ok(valang::compile(
            r#"
system fact-store {
 version: 1.0.0
 uses: valle:fact-store@1.0.0
 lane: service
 reads: [facts]
}
world demo { version: 1.0.0
 systems: [fact-store@1.0.0] }
"#,
            CompileOptions::system(LanguageProfile::Valle),
        )?)
    }

    /// One world with one credential-requiring resident service.
    fn service_deployment() -> anyhow::Result<Vec<crate::proto::deploy::DeploymentPlan>> {
        let manifest = service_manifest()?;
        let mut deployments = planner::compile("manifest", &manifest, &deployment_config())?;
        planner::attach_native_services(&manifest, &mut deployments, &[minio_descriptor()?])?;
        Ok(deployments)
    }

    fn sealed(
        deployments: &[crate::proto::deploy::DeploymentPlan],
    ) -> &valle_core::security::SealedResourceEnvelope {
        &deployments[0]
            .runners
            .iter()
            .find_map(|runner| runner.service.as_ref())
            .expect("the world contains a service runner")
            .sealed_resources[0]
    }

    fn recipient_keys() -> anyhow::Result<(age::x25519::Identity, StaticRecipientKeyProvider)> {
        let identity = age::x25519::Identity::generate();
        let keys = StaticRecipientKeyProvider::new(
            "service-key-v1",
            BTreeMap::from([("service-key-v1".into(), identity.to_public().to_string())]),
        )?;
        Ok((identity, keys))
    }

    /// A native descriptor that declares it needs MinIO, so the coverage check
    /// above has something to check.
    fn minio_descriptor() -> anyhow::Result<valle_core::services::NativeServiceDescriptor> {
        use valle_core::{
            components::{
                ComponentCatalog, ComponentCatalogKind, ComponentExecutionMode, ComponentId,
                ComponentVersion, ContractId,
            },
            objects::ContentDigest,
            services::{
                NativeServiceDescriptor, OciImageReference, ServiceHttpEndpoint, ServiceStartup,
            },
        };

        let accepts = BTreeSet::from([ContractId::declared("facts")?]);
        let emits = BTreeSet::new();
        Ok(NativeServiceDescriptor {
            runtime_service_id: None,
            service_id: ComponentId::declared("valle:fact-store")?,
            version: ComponentVersion::declared("1.0.0")?,
            image: OciImageReference::pinned(
                "registry.local/valle/fact-store",
                ContentDigest::sha256("b".repeat(64))?,
            )?,
            startup: ServiceStartup {
                executable: "fact-store".into(),
                arguments: vec!["serve".into()],
            },
            http: ServiceHttpEndpoint {
                port: 8080,
                liveness_path: "/health/live".into(),
                readiness_path: "/health/ready".into(),
            },
            configuration_schema: fact_store_schema()?.0,
            required_resources: BTreeSet::from([ServiceResourceKind::Minio]),
            accepts: accepts.clone(),
            emits: emits.clone(),
            catalog: ComponentCatalog::minimal(
                "catalog/fact-store",
                "Fact store",
                "Stores facts through pinned destination bindings.",
                ComponentCatalogKind::Service,
                ComponentExecutionMode::Resident,
                "store",
                "facts",
                &accepts,
                &emits,
            ),
        })
    }

    #[tokio::test]
    async fn seals_resources_only_for_resident_service_runners() -> anyhow::Result<()> {
        let manifest = valang::compile(
            r#"
system normalize {
 version: 1.0.0
 uses: valle:normalize@1.0.0
 match: { all: [raw] }
 reads: [raw]
 writes: [normalized]
}
system fact-store {
 version: 1.0.0
 uses: valle:fact-store@1.0.0
 lane: service
 reads: [normalized]
}
world demo { version: 1.0.0
 systems: [normalize@1.0.0, fact-store@1.0.0] }
"#,
            CompileOptions::system(LanguageProfile::Valle),
        )?;
        let mut deployments = planner::compile("manifest", &manifest, &deployment_config())?;
        let identity = age::x25519::Identity::generate();
        let public_key = identity.to_public().to_string();
        let keys = StaticRecipientKeyProvider::new(
            "service-key-v1",
            BTreeMap::from([("service-key-v1".into(), public_key)]),
        )?;
        let security = ServiceSecurity::new(
            Arc::new(OneResource),
            Arc::new(keys),
            Arc::new(AgeX25519Encryptor),
        );

        security.configure(&mut deployments).await?;

        let runners = &deployments[0].runners;
        assert!(runners.iter().any(|runner| runner.service.is_none()));
        let service = runners
            .iter()
            .find(|runner| runner.plan.tram_id == "fact-store")
            .unwrap()
            .service
            .as_ref()
            .unwrap();
        let envelope = &service.sealed_resources[0];
        assert_eq!(envelope.context.resource_alias, "database");
        assert_eq!(envelope.context.credential_version, 7);
        assert!(!envelope.ciphertext_base64.contains("postgres"));

        let ciphertext = envelope.ciphertext()?;
        let plaintext = age::decrypt(&identity, &ciphertext)?;
        assert!(plaintext.starts_with(valle_core::security::SEALED_PAYLOAD_MAGIC));
        assert!(plaintext.ends_with(br#"{"url":"postgres://secret"}"#));
        Ok(())
    }

    fn http_target(resource: serde_json::Value) -> serde_json::Value {
        serde_json::json!({
          "schema_version": 1,
          "components": {
            "valle:fact-store": [
              {
                "resource_alias": "minio-primary",
                "resource_id": "minio-primary",
                "resource": {
                  "schema_version": 1,
                  "resource_id": "minio-primary",
                  "kind": "minio",
                  "endpoint": "http://minio:9000",
                  "region": "us-east-1",
                  "access_key_id": "a",
                  "secret_access_key": "b",
                  "allow_http": true
                }
              },
              {
                "resource_alias": "target",
                "resource_id": "records-api",
                "resource": resource
              }
            ]
          }
        })
    }

    fn records_api() -> serde_json::Value {
        serde_json::json!({
          "schema_version": 1,
          "resource_id": "records-api",
          "kind": "http_target",
          "base_url": "https://records.example.org",
          "headers": { "x-api-key": "target-secret-value" },
          "proxy_url": "https://egress-proxy.valle.svc:3128",
          "allow_http": false
        })
    }

    fn http_target_deployment() -> anyhow::Result<Vec<crate::proto::deploy::DeploymentPlan>> {
        let manifest = service_manifest()?;
        let mut descriptor = minio_descriptor()?;
        descriptor.required_resources =
            BTreeSet::from([ServiceResourceKind::Minio, ServiceResourceKind::HttpTarget]);
        let mut deployments = planner::compile("manifest", &manifest, &deployment_config())?;
        planner::attach_native_services(&manifest, &mut deployments, &[descriptor])?;
        Ok(deployments)
    }

    #[tokio::test]
    async fn an_http_target_is_sealed_only_for_its_component() -> anyhow::Result<()> {
        let document = serde_json::to_vec(&http_target(records_api()))?;
        let provider = MountedServiceResourceProvider::from_slice(&document)?;

        let resources = provider
            .resources_for(&service_identity("valle:fact-store", None))
            .await?;
        let target = resources
            .iter()
            .find(|resource| resource.resource_alias == "target")
            .expect("the target resource is supplied");
        assert_eq!(target.kind, ServiceResourceKind::HttpTarget);
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&target.secret)?,
            records_api()
        );
        assert!(
            provider
                .resources_for(&service_identity("valle:other", None))
                .await?
                .is_empty()
        );

        let (identity, keys) = recipient_keys()?;
        let mut deployments = http_target_deployment()?;
        ServiceSecurity::new(
            Arc::new(provider),
            Arc::new(keys),
            Arc::new(AgeX25519Encryptor),
        )
        .configure(&mut deployments)
        .await?;
        let service = deployments[0]
            .runners
            .iter()
            .find_map(|runner| runner.service.as_ref())
            .expect("the world contains a service runner");
        assert_eq!(service.sealed_resources.len(), 2);
        let envelope = service
            .sealed_resources
            .iter()
            .find(|envelope| envelope.context.resource_alias == "target")
            .expect("the target is sealed");
        assert_eq!(envelope.context.resource_id, "records-api");
        assert!(!envelope.ciphertext_base64.contains("records.example.org"));
        let plaintext = age::decrypt(&identity, &envelope.ciphertext()?)?;
        assert!(plaintext.ends_with(&serde_json::to_vec(&records_api())?));
        Ok(())
    }

    #[tokio::test]
    async fn a_service_requiring_an_http_target_does_not_deploy_without_one() -> anyhow::Result<()>
    {
        let mut deployments = http_target_deployment()?;
        let provider = MountedServiceResourceProvider::from_slice(resource_document().as_bytes())?;
        let error = ServiceSecurity::new(
            Arc::new(provider),
            Arc::new(recipient_keys()?.1),
            Arc::new(AgeX25519Encryptor),
        )
        .configure(&mut deployments)
        .await
        .expect_err("a missing http_target must stop deployment")
        .to_string();
        assert!(error.contains("http_target"), "{error}");
        assert!(!error.contains("minio,"), "{error}");
        Ok(())
    }

    #[test]
    fn an_invalid_http_target_is_refused_without_quoting_it() {
        let accepted = [
            serde_json::json!({}),
            serde_json::json!({ "headers": {}, "proxy_url": null }),
            serde_json::json!({ "base_url": "http://127.0.0.1:8080", "allow_http": true }),
            serde_json::json!({
                "proxy_token": "runner-egress-token-0123456789",
                "proxy_ca_pem": "-----BEGIN CERTIFICATE-----\nMIIB\n-----END CERTIFICATE-----\n"
            }),
        ];
        for (index, change) in accepted.into_iter().enumerate() {
            let mut resource = records_api();
            for (key, value) in change.as_object().unwrap() {
                if value.is_null() {
                    resource.as_object_mut().unwrap().remove(key);
                } else {
                    resource[key] = value.clone();
                }
            }
            let document = serde_json::to_vec(&http_target(resource)).unwrap();
            MountedServiceResourceProvider::from_slice(&document)
                .unwrap_or_else(|error| panic!("case {index} must be accepted: {error}"));
        }

        let refused = [
            (
                serde_json::json!({ "base_url": "http://records.example.org" }),
                "base_url",
            ),
            (
                serde_json::json!({ "base_url": "https://records.example.org/api" }),
                "not an origin",
            ),
            (
                serde_json::json!({ "base_url": "https://records.example.org/?a=1" }),
                "base_url",
            ),
            (
                serde_json::json!({ "base_url": "https://u:p@records.example.org" }),
                "base_url",
            ),
            (
                serde_json::json!({ "base_url": "ftp://records.example.org" }),
                "base_url",
            ),
            (serde_json::json!({ "base_url": null }), "no base_url"),
            (serde_json::json!({ "allow_http": "yes" }), "allow_http"),
            (
                serde_json::json!({ "proxy_url": "http://egress:3128" }),
                "proxy_url",
            ),
            (
                serde_json::json!({ "proxy_url": "https://u:p@egress:3128" }),
                "proxy_url",
            ),
            (
                serde_json::json!({ "headers": { "Host": "evil" } }),
                "header",
            ),
            (
                serde_json::json!({ "headers": { "Proxy-Authorization": "x" } }),
                "header",
            ),
            (
                serde_json::json!({ "headers": { "x-api-key": "target-secret-value\r\nX: y" } }),
                "header",
            ),
            (
                serde_json::json!({ "headers": { "bad name": "target-secret-value" } }),
                "header",
            ),
            (
                serde_json::json!({ "headers": { "x-api-key": 7 } }),
                "header",
            ),
            (serde_json::json!({ "headers": [] }), "headers"),
            (
                serde_json::json!({ "proxy_token": "target-secret-value" , "proxy_url": null }),
                "proxy_token",
            ),
            (
                serde_json::json!({ "proxy_token": "short" }),
                "proxy_token",
            ),
            (
                serde_json::json!({ "proxy_token": "target-secret-value has spaces" }),
                "proxy_token",
            ),
            (
                serde_json::json!({ "proxy_ca_pem": "not a certificate" }),
                "proxy_ca_pem",
            ),
            (
                serde_json::json!({ "endpoint": "https://minio" }),
                "unknown field `endpoint`",
            ),
        ];
        for (change, expected) in refused {
            let mut resource = records_api();
            for (key, value) in change.as_object().unwrap() {
                if value.is_null() {
                    resource.as_object_mut().unwrap().remove(key);
                } else {
                    resource[key] = value.clone();
                }
            }
            let document = serde_json::to_vec(&http_target(resource)).unwrap();
            let error = MountedServiceResourceProvider::from_slice(&document)
                .expect_err("the http_target must be refused")
                .to_string();
            assert!(error.contains(expected), "expected {expected}: {error}");
            assert!(!error.contains("target-secret-value"), "{error}");
            assert!(!error.contains("records.example.org"), "{error}");
        }

        let many: serde_json::Map<String, serde_json::Value> = (0..17)
            .map(|index| (format!("x-h{index}"), serde_json::json!("v")))
            .collect();
        let mut resource = records_api();
        resource["headers"] = serde_json::Value::Object(many);
        let document = serde_json::to_vec(&http_target(resource)).unwrap();
        let error = MountedServiceResourceProvider::from_slice(&document)
            .expect_err("too many headers must be refused")
            .to_string();
        assert!(error.contains("more than 16"), "{error}");
    }
}
