//! Query the exact ClickHouse snapshot identified by a completed FEC run.
use std::{net::IpAddr, path::Path, time::Duration};

use anyhow::{Context, ensure};
use reqwest::{Client, Url, header::HeaderValue};
use serde::{Deserialize, de::DeserializeOwned};
use tonic::Status;
use uuid::Uuid;
use valle_core::{components::ContractId, objects::ObjectRef};

use super::{ExecutionApi, JobOutcome, Wanted, check_label, jetstream, pipeline_entry};
use crate::{
    proto::{FecCommittee, FecTransaction, QueryFecImportRequest, QueryFecImportResponse},
    services::upload::FEC_ARCHIVE_CONTRACT,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Config {
    endpoint: String,
    resource_id: String,
    database: String,
    username: String,
    password_file: String,
}

#[derive(Clone)]
pub(super) struct Reader {
    client: Client,
    endpoint: Url,
    resource_id: String,
    database: String,
    username: HeaderValue,
    password: HeaderValue,
}

impl Reader {
    fn from_file(path: &Path) -> anyhow::Result<Self> {
        ensure!(
            std::fs::metadata(path)?.len() <= 8192,
            "FEC reader configuration is too large"
        );
        let cfg: Config = serde_json::from_slice(&std::fs::read(path)?)
            .context("invalid FEC reader configuration")?;
        let endpoint = Url::parse(&cfg.endpoint).context("invalid FEC reader endpoint")?;
        let host = endpoint
            .host_str()
            .unwrap_or_default()
            .trim_matches(['[', ']']);
        ensure!(
            endpoint.scheme() == "http"
                && (host == "localhost" || host.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback()))
                && endpoint.path() == "/"
                && endpoint.query().is_none()
                && endpoint.fragment().is_none()
                && endpoint.username().is_empty()
                && endpoint.password().is_none(),
            "FEC reader endpoint must be loopback HTTP"
        );
        ensure!(
            !cfg.username.is_empty()
                && !cfg.resource_id.is_empty()
                && !cfg.database.is_empty()
                && std::fs::metadata(&cfg.password_file)?.len() <= 4096,
            "invalid FEC reader configuration field"
        );
        let password = std::fs::read_to_string(&cfg.password_file)?;
        let mut password = HeaderValue::from_str(password.trim_end())?;
        ensure!(!password.is_empty(), "FEC reader password is empty");
        password.set_sensitive(true);
        Ok(Self {
            client: Client::builder()
                .timeout(Duration::from_secs(5))
                .no_proxy()
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            endpoint,
            database: cfg.database,
            resource_id: cfg.resource_id,
            username: HeaderValue::from_str(&cfg.username)?,
            password,
        })
    }

    async fn read<T: DeserializeOwned>(
        &self,
        statement: &str,
        parameters: &[(&str, &str)],
        maximum: usize,
    ) -> Result<Vec<T>, Status> {
        let unavailable = || Status::unavailable("The FEC warehouse is unavailable");
        let mut response = self
            .client
            .post(self.endpoint.clone())
            .header("X-ClickHouse-User", self.username.clone())
            .header("X-ClickHouse-Key", self.password.clone())
            .query(&[
                ("database", self.database.as_str()),
                ("wait_end_of_query", "1"),
                ("output_format_json_quote_64bit_integers", "0"),
            ])
            .query(parameters)
            .body(statement.to_owned())
            .send()
            .await
            .map_err(|_| unavailable())?;
        if !response.status().is_success() {
            tracing::warn!(status = %response.status(), "FEC warehouse query refused");
            return Err(unavailable());
        }
        let mut bytes = Vec::new();
        while let Some(chunk) = response.chunk().await.map_err(|_| unavailable())? {
            if bytes.len().saturating_add(chunk.len()) > 64 * 1024 {
                return Err(Status::resource_exhausted(
                    "The FEC query response was too large",
                ));
            }
            bytes.extend_from_slice(&chunk);
        }
        let rows = bytes
            .split(|byte| *byte == b'\n')
            .filter(|line| !line.is_empty())
            .map(serde_json::from_slice)
            .collect::<Result<Vec<T>, _>>()
            .map_err(|_| Status::data_loss("The FEC warehouse returned an invalid response"))?;
        if rows.len() > maximum {
            return Err(Status::data_loss(
                "The FEC warehouse returned too many rows",
            ));
        }
        Ok(rows)
    }
}

#[derive(Deserialize)]
struct Snapshot {
    snapshot_sha256: String,
    row_count: u64,
}

#[derive(Deserialize)]
struct Row {
    source_line: u64,
    record_id: String,
    committee_id: String,
    candidate_id: Option<String>,
    transaction_date: Option<String>,
    amount_cents: i64,
    transaction_type: String,
    amendment: String,
    memo_code: String,
    image_number: Option<String>,
}

#[derive(Deserialize)]
struct Committee {
    committee_id: String,
    name: String,
    type_code: String,
    designation_code: String,
    source_line: u64,
}

fn pinned_digest<'a>(value: &'a serde_json::Value, field: &str) -> Result<&'a str, Status> {
    value
        .pointer(field)
        .and_then(|value| value.as_str())
        .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| Status::data_loss("The FEC writer has an invalid pinned reference"))
}

impl From<Row> for FecTransaction {
    fn from(row: Row) -> Self {
        Self {
            source_line: row.source_line,
            record_id: row.record_id,
            committee_id: row.committee_id,
            candidate_id: row.candidate_id,
            transaction_date: row.transaction_date,
            amount_cents: row.amount_cents,
            transaction_type: row.transaction_type,
            amendment: row.amendment,
            memo_code: row.memo_code,
            image_number: row.image_number,
            reporting_committee: None,
        }
    }
}

impl ExecutionApi {
    pub(crate) fn with_fec_reader_from_env(mut self) -> anyhow::Result<Self> {
        if let Some(path) = std::env::var_os("VAPI_FEC_READER_CONFIG") {
            self.fec = Some(Reader::from_file(Path::new(&path))?);
        }
        Ok(self)
    }

    pub(super) async fn read_fec_import(
        &self,
        query: QueryFecImportRequest,
    ) -> Result<QueryFecImportResponse, Status> {
        check_label(&query.space_id, "A workspace ID is required")?;
        if !query.job_id.is_empty() && Uuid::parse_str(&query.job_id).is_err() {
            return Err(Status::invalid_argument("Invalid FEC job ID"));
        }
        if query.limit > 25
            || (!query.record_id.is_empty()
                && (query.record_id.len() > 19
                    || !query.record_id.bytes().all(|b| b.is_ascii_digit())))
            || (!query.committee_id.is_empty()
                && (query.committee_id.len() != 9
                    || !query.committee_id.starts_with('C')
                    || !query.committee_id[1..].bytes().all(|b| b.is_ascii_digit())))
        {
            return Err(Status::invalid_argument(
                "Use an exact FEC record ID or committee ID and a limit up to 25",
            ));
        }
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| Status::unavailable("Pipeline admission history is unavailable"))?;
        let rows = sqlx::query_as::<_, (Uuid, String, String, String, sqlx::types::Json<ObjectRef>)>(
            r#"SELECT d.id, d.system_id, j.payload->>'id',
                      j.payload #>> '{execution,execution_id}', j.payload #> '{inputs,0,object}'
               FROM system_deployments d JOIN dispatch_outbox o
                 ON o.subject COLLATE "C" >= 'valle.deployments.' || replace(d.id::text, '-', '') || '.runners.'
                AND o.subject COLLATE "C" < 'valle.deployments.' || replace(d.id::text, '-', '') || '.runners/'
               JOIN jobs j ON j.id = o.job_id
               WHERE d.tenant_id = $1 AND ($2 = '' OR j.payload->>'id' = $2)
                 AND j.payload #>> '{inputs,0,contract}' = $3
                 AND (j.payload #> '{workflow,trail}' IS NULL OR j.payload #> '{workflow,trail}' = '[]'::jsonb)
                 AND EXISTS (SELECT 1 FROM composition_submissions cs JOIN virlang_submissions s ON s.id = cs.submission_id
                     WHERE s.manifest_digest = d.manifest_digest AND cs.space_id = $1 AND cs.world_id = d.system_id)
               ORDER BY j.created_at DESC, j.id DESC LIMIT 1"#,
        ).bind(&query.space_id).bind(&query.job_id).bind(FEC_ARCHIVE_CONTRACT)
            .fetch_optional(pool).await
            .map_err(|error| { tracing::warn!(%error, "could not resolve FEC run"); Status::unavailable("Could not resolve FEC run") })?;
        let (deployment_id, world_id, job_id, execution_id, sqlx::types::Json(source)) =
            rows.ok_or_else(|| Status::not_found("No FEC archive run matches in this workspace"))?;
        let repo = valled::data::pgsql::postgres::PostgresRepository::new(pool.clone());
        let contract = ContractId::declared(FEC_ARCHIVE_CONTRACT)
            .map_err(|_| Status::internal("Invalid FEC contract"))?;
        let entry = pipeline_entry(
            &repo,
            &query.space_id,
            &world_id,
            deployment_id,
            Some(&contract),
            false,
        )
        .await?;
        let bus = jetstream().await?;
        match super::find_outcome(&bus, deployment_id, &entry.runner_id, Wanted::Job(&job_id))
            .await?
        {
            Some(JobOutcome::Completed(result)) if result.execution_id == execution_id => {}
            Some(JobOutcome::Failed(_)) => {
                return Err(Status::failed_precondition(
                    "The FEC run failed. See its worker result in Runs.",
                ));
            }
            _ => {
                return Err(Status::failed_precondition(
                    "The FEC run has no retained completion receipt",
                ));
            }
        }
        let reader = self
            .fec
            .as_ref()
            .ok_or_else(|| Status::unavailable("FEC warehouse read access is not configured"))?;
        let binding = entry
            .plan
            .runners
            .iter()
            .find(|runner| runner.plan.tram_id == entry.runner_id)
            .and_then(|runner| runner.service.as_ref())
            .and_then(|service| service.native.as_ref())
            .filter(|native| native.descriptor.service_id.as_str() == "sact.vwriter")
            .and_then(|native| native.configuration.get("bindings"))
            .and_then(|bindings| bindings.get(&entry.system_id))
            .and_then(|binding| binding.get("backend"))
            .ok_or_else(|| Status::data_loss("The run has no pinned FEC writer binding"))?;
        if binding["kind"].as_str() != Some("fec_clickhouse")
            || binding["connection_id"].as_str() != Some(reader.resource_id.as_str())
            || binding["database"].as_str() != Some(reader.database.as_str())
        {
            return Err(Status::failed_precondition(
                "This run's FEC warehouse has no configured read access",
            ));
        }
        let header = pinned_digest(binding, "/header/digest/hex")?;
        let source_digest = source.digest().hex();
        let snapshot = reader.read::<Snapshot>(
            "SELECT snapshot_sha256, row_count FROM fec_import_receipts FINAL WHERE source_blake3 = {source:String} AND header_digest = {header:String} LIMIT 1 FORMAT JSONEachRow",
            &[("param_source", source_digest), ("param_header", header)], 1).await?
            .pop().ok_or_else(|| Status::data_loss("The completed run has no FEC warehouse receipt"))?;
        let limit = query.limit.max(1);
        let fetch_limit = (limit + 1).to_string();
        let mut records = if query.summary_only {
            Vec::new()
        } else {
            reader.read::<Row>(r#"SELECT source_line, record_id, committee_id, candidate_id,
           transaction_date, amount_cents, transaction_type, amendment, memo_code, image_number
           FROM fec_committed_transactions WHERE snapshot_sha256 = {snapshot:String} AND header_digest = {header:String}
             AND ({record:String} = '' OR record_id = {record:String})
             AND ({committee:String} = '' OR committee_id = {committee:String})
           ORDER BY source_line, record_id LIMIT {max:UInt32} FORMAT JSONEachRow"#,
            &[("param_snapshot", &snapshot.snapshot_sha256), ("param_header", header),
              ("param_record", &query.record_id), ("param_committee", &query.committee_id),
              ("param_max", &fetch_limit)], (limit + 1) as usize).await?
        };
        let truncated = records.len() > limit as usize;
        records.truncate(limit as usize);
        let mut records: Vec<FecTransaction> = records.into_iter().map(Into::into).collect();
        if let Some(master) = binding
            .get("committee_master")
            .filter(|master| !master.is_null())
            && !records.is_empty()
        {
            let archive = pinned_digest(master, "/archive/digest/hex")?;
            let header = pinned_digest(master, "/header/digest/hex")?;
            let ids = records
                .iter()
                .map(|record| record.committee_id.as_str())
                .collect::<Vec<_>>()
                .join(",");
            let committees: std::collections::BTreeMap<_, _> = reader.read::<Committee>(
                "SELECT committee_id, name, type_code, designation_code, source_line FROM fec_committed_committee_master WHERE archive_blake3 = {archive:String} AND header_blake3 = {header:String} AND has(splitByChar(',', {ids:String}), committee_id) LIMIT 25 FORMAT JSONEachRow",
                &[("param_archive", archive), ("param_header", header), ("param_ids", &ids)], records.len()
            ).await?.into_iter().map(|committee| (committee.committee_id.clone(), committee)).collect();
            for record in &mut records {
                record.reporting_committee =
                    committees
                        .get(&record.committee_id)
                        .map(|committee| FecCommittee {
                            name: committee.name.clone(),
                            type_code: committee.type_code.clone(),
                            designation_code: committee.designation_code.clone(),
                            source_line: committee.source_line,
                            archive_blake3: archive.to_owned(),
                            header_blake3: header.to_owned(),
                        });
            }
        }
        Ok(QueryFecImportResponse {
            job_id,
            deployment_id: deployment_id.to_string(),
            world_id,
            execution_id,
            archive_sha256: snapshot.snapshot_sha256,
            header_blake3: header.to_owned(),
            committed_rows: snapshot.row_count,
            archive_member: "itpas2.txt".into(),
            records,
            truncated,
        })
    }
}
