//! Query the exact ClickHouse snapshot identified by a completed FEC run.
use std::{net::IpAddr, path::Path, time::Duration};

use anyhow::{Context, ensure};
use reqwest::{Client, Url, header::HeaderValue};
use serde::{Deserialize, de::DeserializeOwned};
use tonic::Status;
use uuid::Uuid;
use valled::proto::deploy::DeploymentPlan;
use valle_core::{components::ContractId, objects::ObjectRef};

use super::{
    ExecutionApi, JobOutcome, Wanted, check_label,
    dataset::{self, DatasetSpec, FieldSpec},
    jetstream, pipeline_entry,
};
use crate::{
    proto::{
        DatasetGroup, DatasetKeyCitation, DatasetSnapshot, FecCommittee, FecTransaction, ListDatasetsResponse, QueryDatasetRequest,
        QueryDatasetResponse, QueryFecImportRequest, QueryFecImportResponse,
    },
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

    pub(super) async fn read<T: DeserializeOwned>(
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

impl Resolved {
    fn snapshot_ref(&self) -> DatasetSnapshot {
        DatasetSnapshot {
            snapshot_sha256: self.snapshot.snapshot_sha256.clone(),
            header_digest: self.header.clone(),
            row_count: self.snapshot.row_count,
            job_id: self.job_id.clone(),
            deployment_id: self.deployment_id.to_string(),
            world_id: self.world_id.clone(),
            execution_id: self.execution_id.clone(),
        }
    }
}

/// The completed FEC run, its pinned writer binding and its warehouse receipt.
struct Resolved {
    deployment_id: Uuid,
    world_id: String,
    job_id: String,
    execution_id: String,
    binding: serde_json::Value,
    header: String,
    snapshot: Snapshot,
}

/// The latest (or one exact) FEC archive admission in a workspace whose
/// pipeline was composed in that workspace.
const RUN_QUERY: &str = r#"SELECT d.id, d.system_id, j.payload->>'id',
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
               ORDER BY j.created_at DESC, j.id DESC LIMIT 1"#;

// Only root admissions of workspace-composed pipelines with an INDIV writer
// are candidates. A retained writer result and a matching warehouse receipt
// still have to prove the import before it is offered for querying.
const INDIV_RUNS: &str = r#"SELECT d.id, d.system_id, run.job_id, run.execution_id
    FROM system_deployments d
    CROSS JOIN LATERAL (
        SELECT j.payload->>'id' AS job_id, j.payload #>> '{execution,execution_id}' AS execution_id,
               j.created_at
        FROM dispatch_outbox o JOIN jobs j ON j.id = o.job_id
        WHERE o.subject COLLATE "C" >= 'valle.deployments.' || replace(d.id::text, '-', '') || '.runners.'
          AND o.subject COLLATE "C" < 'valle.deployments.' || replace(d.id::text, '-', '') || '.runners/'
          AND j.payload #>> '{inputs,0,contract}' = 'target-job-v1'
          AND COALESCE(j.payload #> '{workflow,trail}', '[]'::jsonb) = '[]'::jsonb
          AND j.payload->>'id' IS NOT NULL
          AND j.payload #>> '{execution,execution_id}' IS NOT NULL
        ORDER BY j.created_at DESC, j.id DESC LIMIT 8
    ) run
    WHERE d.tenant_id = $1
      AND jsonb_path_exists(d.deployment_plan,
          '$.runners[*].service.native.configuration.bindings.*.backend ? (@.kind == "fec_clickhouse" && @.dataset == "individual_contributions")')
      AND EXISTS (SELECT 1 FROM composition_submissions cs JOIN virlang_submissions s ON s.id = cs.submission_id
          WHERE s.manifest_digest = d.manifest_digest AND cs.space_id = $1 AND cs.world_id = d.system_id)
    ORDER BY run.created_at DESC, run.job_id DESC LIMIT 8"#;

fn digits(value: &str, min: usize, max: usize) -> bool {
    (min..=max).contains(&value.len()) && value.bytes().all(|b| b.is_ascii_digit())
}

/// The PAS2 field whose IDs are labelled from the run's pinned committee master.
const COMMITTEE_FIELD: &str = "reporting_committee_id";
const COMMITTEE_MASTER_MEMBER: &str = "cm.txt";

/// The PAS2 dataset's public interface. Field names are its contract; the
/// warehouse columns behind them stay server-side.
const PAS2: DatasetSpec = DatasetSpec {
    id: "fec.pas2",
    title: "FEC committee-to-candidate transactions (PAS2)",
    description: "Contributions from committees to candidates and independent expenditures, from the FEC bulk itpas2.txt file. It does not include contributions from individuals.",
    row_description: "One line of itpas2.txt as the committee reported it (one FEC SUB_ID). Amendments, memo items and every transaction type are separate rows and are not netted or de-duplicated, so a row count is not a dollar total or a count of unique contributions.",
    relation: "fec_committed_transactions",
    snapshot_predicate: "snapshot_sha256 = {snapshot:String} AND header_digest = {header:String}",
    fields: &[
        FieldSpec {
            name: "record_id",
            kind: "string",
            column: "record_id",
            description: "FEC SUB_ID, the unique transaction identifier. Digits only, kept as text to preserve precision.",
            accepts: |v| digits(v, 1, 19),
        },
        FieldSpec {
            name: "reporting_committee_id",
            kind: "string",
            column: "committee_id",
            description: "ID of the committee that filed the transaction, a C followed by eight digits, for example C00100005.",
            accepts: |v| v.len() == 9 && v.starts_with('C') && digits(&v[1..], 8, 8),
        },
        FieldSpec {
            name: "candidate_id",
            kind: "string",
            column: "candidate_id",
            description: "ID of the candidate the transaction supports or opposes: H, S or P, a digit, then seven letters or digits, for example P00009423. Absent on some rows.",
            accepts: |v| {
                v.len() == 9
                    && matches!(v.as_bytes()[0], b'H' | b'S' | b'P')
                    && v.as_bytes()[1].is_ascii_digit()
                    && v.bytes().all(|b| b.is_ascii_uppercase() || b.is_ascii_digit())
            },
        },
    ],
};

const INDIV: DatasetSpec = DatasetSpec {
    id: "fec.indiv",
    title: "FEC contributions by individuals (INDIV)",
    description: "Reported individual-contribution records from the FEC bulk archive. Use the import snapshot to identify which data was loaded.",
    row_description: "One reported line of itcont.txt with one FEC SUB_ID. Amendments and memo rows remain in the data. A contributor-name group counts rows sharing that reported name. A name alone cannot identify a person or establish the contributor type.",
    relation: "fec_committed_individual_contributions",
    snapshot_predicate: "snapshot_sha256 = {snapshot:String} AND header_digest = {header:String}",
    fields: &[
        FieldSpec {
            name: "contributor_name",
            kind: "string",
            column: "contributor_name",
            description: "Name as reported. Grouping by name can combine different people with the same name.",
            accepts: |v| !v.trim().is_empty() && !v.chars().any(char::is_control),
        },
        FieldSpec {
            name: COMMITTEE_FIELD,
            kind: "string",
            column: "committee_id",
            description: "Receiving committee's FEC ID, a C followed by eight digits.",
            accepts: |v| v.len() == 9 && v.starts_with('C') && digits(&v[1..], 8, 8),
        },
        FieldSpec {
            name: "entity_type",
            kind: "string",
            column: "entity_type",
            description: "Reported contributor type. IND identifies an individual. Some historical files omit this value.",
            accepts: |v| v.len() <= 3 && !v.is_empty() && v.bytes().all(|b| b.is_ascii_uppercase()),
        },
        FieldSpec {
            name: "record_id",
            kind: "string",
            column: "record_id",
            description: "FEC SUB_ID, one reported record. Kept as text.",
            accepts: |v| digits(v, 1, 19),
        },
    ],
};

fn indiv_writer<'a>(
    plan: &'a DeploymentPlan,
    source_binding: &str,
) -> Option<(&'a str, &'a str, &'a serde_json::Value)> {
    let mut matches = plan.runners.iter().flat_map(|runner| &runner.plan.routes)
        .filter(|route| route.source_binding_id == source_binding && route.contract.as_str() == "document.zip")
        .filter_map(|route| {
            let target = plan.runners.iter().find(|runner| runner.plan.tram_id == route.target_tram_id)?;
            let native = target.service.as_ref()?.native.as_ref()?;
            if native.descriptor.service_id.as_str() != "sact.vwriter" {
                return None;
            }
            let backend = native.configuration.get("bindings")?.get(&route.target_binding_id)?.get("backend")?;
            (backend["kind"] == "fec_clickhouse" && backend["dataset"] == "individual_contributions")
                .then_some((target.plan.tram_id.as_str(), route.target_binding_id.as_str(), backend))
        });
    let first = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn pinned_digest<'a>(value: &'a serde_json::Value, field: &str) -> Result<&'a str, Status> {
    value
        .pointer(field)
        .and_then(|value| value.as_str())
        .filter(|value| value.len() == 64 && value.bytes().all(|b| b.is_ascii_hexdigit()))
        .ok_or_else(|| Status::data_loss("The FEC writer has an invalid pinned reference"))
}

/// Committee master rows read only from the master snapshot a run pinned.
struct Master {
    archive: String,
    header: String,
    committees: std::collections::BTreeMap<String, Committee>,
}

/// The pinned master's rows for these committee IDs, or none when the run
/// pinned no master or no IDs were asked for.
async fn committee_master(
    reader: &Reader,
    binding: &serde_json::Value,
    ids: &[&str],
) -> Result<Option<Master>, Status> {
    let Some(master) = binding.get("committee_master").filter(|master| !master.is_null()) else {
        return Ok(None);
    };
    if ids.is_empty() {
        return Ok(None);
    }
    let archive = pinned_digest(master, "/archive/digest/hex")?.to_owned();
    let header = pinned_digest(master, "/header/digest/hex")?.to_owned();
    let committees = reader.read::<Committee>(
        "SELECT committee_id, name, type_code, designation_code, source_line FROM fec_committed_committee_master WHERE archive_blake3 = {archive:String} AND header_blake3 = {header:String} AND has(splitByChar(',', {ids:String}), committee_id) LIMIT 25 FORMAT JSONEachRow",
        &[("param_archive", &archive), ("param_header", &header), ("param_ids", &ids.join(","))], ids.len()
    ).await?.into_iter().map(|committee| (committee.committee_id.clone(), committee)).collect();
    Ok(Some(Master { archive, header, committees }))
}

/// Labels reporting committee keys with their pinned master name and line.
/// Grouping values stay the raw IDs; unmatched IDs keep no label.
async fn label_committees(reader: &Reader, binding: &serde_json::Value, groups: &mut [DatasetGroup]) {
    let mut ids: Vec<&str> = groups
        .iter()
        .flat_map(|group| &group.keys)
        .filter(|key| key.field == COMMITTEE_FIELD)
        .filter_map(|key| key.value.as_deref())
        .collect();
    ids.sort_unstable();
    ids.dedup();
    let master = match committee_master(reader, binding, &ids).await {
        Ok(Some(master)) => master,
        Ok(None) => return,
        Err(status) => {
            tracing::warn!(reason = status.message(), "committee names unavailable; returning raw IDs");
            return;
        }
    };
    apply_committee_labels(&master, groups);
}

fn apply_committee_labels(master: &Master, groups: &mut [DatasetGroup]) {
    for key in groups.iter_mut().flat_map(|group| &mut group.keys) {
        if key.field != COMMITTEE_FIELD {
            continue;
        }
        if let Some(committee) = key.value.as_ref().and_then(|id| master.committees.get(id)) {
            key.label = Some(committee.name.clone());
            key.citation = Some(DatasetKeyCitation {
                source: COMMITTEE_MASTER_MEMBER.into(),
                line: committee.source_line,
                archive_blake3: master.archive.clone(),
                header_blake3: master.header.clone(),
            });
        }
    }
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

    /// The PAS2 descriptor for this workspace's latest completed FEC import,
    /// or none when the workspace has no queryable import.
    pub(super) async fn list_datasets(&self, space_id: &str) -> Result<ListDatasetsResponse, Status> {
        check_label(space_id, "A workspace ID is required")?;
        let (pas2, indiv) = tokio::try_join!(self.listed_pas2(space_id), self.listed_indiv(space_id))?;
        let datasets = [(PAS2, pas2), (INDIV, indiv)].into_iter()
            .filter_map(|(spec, import)| import.map(|(resolved, _)| spec.descriptor(resolved.snapshot_ref())))
            .collect();
        Ok(ListDatasetsResponse { datasets })
    }

    /// Counts rows of a dataset listed in this workspace, in its listed snapshot.
    pub(super) async fn query_dataset(&self, request: QueryDatasetRequest) -> Result<QueryDatasetResponse, Status> {
        check_label(&request.space_id, "A workspace ID is required")?;
        let not_listed = || {
            Status::not_found(format!(
                "Dataset '{}' is not published in this workspace. Use ListDatasets.",
                request.dataset_id.chars().take(64).collect::<String>()
            ))
        };
        let spec = match request.dataset_id.as_str() {
            "fec.pas2" => PAS2,
            "fec.indiv" => INDIV,
            _ => return Err(not_listed()),
        };
        let plan = dataset::plan(&spec, &request)?;
        let (resolved, reader) = if spec.id == INDIV.id {
            self.listed_indiv(&request.space_id).await?
        } else {
            self.listed_pas2(&request.space_id).await?
        }.ok_or_else(not_listed)?;
        if !request.snapshot_sha256.is_empty() && request.snapshot_sha256 != resolved.snapshot.snapshot_sha256 {
            return Err(Status::failed_precondition(
                "The requested snapshot is not the dataset's listed snapshot. Use ListDatasets.",
            ));
        }
        let mut params: Vec<(&str, &str)> = vec![
            ("param_snapshot", &resolved.snapshot.snapshot_sha256),
            ("param_header", &resolved.header),
        ];
        params.extend(plan.params.iter().map(|(name, value)| (name.as_str(), value.as_str())));
        let rows = reader
            .read::<dataset::Row>(&plan.sql, &params, plan.query.limit as usize)
            .await?;
        let (mut groups, matched_rows, group_count) = dataset::groups(&plan.query, rows);
        label_committees(reader, &resolved.binding, &mut groups).await;
        Ok(QueryDatasetResponse {
            snapshot: Some(resolved.snapshot_ref()),
            truncated: group_count > groups.len() as u64,
            groups,
            matched_rows,
            group_count,
            query: Some(plan.query),
            row_description: spec.row_description.into(),
        })
    }

    /// The workspace's latest queryable FEC import, or none if it has none.
    async fn listed_pas2(&self, space_id: &str) -> Result<Option<(Resolved, &Reader)>, Status> {
        match self.resolve_fec(space_id, "").await {
            Ok(found) => Ok(Some(found)),
            Err(status) if matches!(status.code(), tonic::Code::NotFound | tonic::Code::FailedPrecondition) => {
                tracing::info!(%space_id, reason = status.message(), "no queryable FEC dataset");
                Ok(None)
            }
            Err(status) => Err(status),
        }
    }

    async fn listed_indiv(&self, space_id: &str) -> Result<Option<(Resolved, &Reader)>, Status> {
        let (Some(pool), Some(reader)) = (&self.pool, &self.fec) else {
            return Ok(None);
        };
        let candidates = sqlx::query_as::<_, (Uuid, String, String, String)>(INDIV_RUNS)
            .bind(space_id)
            .fetch_all(pool)
            .await
            .map_err(|error| {
                tracing::warn!(%error, "could not resolve individual-contribution runs");
                Status::unavailable("Could not read pipeline admission history")
            })?;
        if candidates.is_empty() {
            return Ok(None);
        }
        let repo = valled::data::pgsql::postgres::PostgresRepository::new(pool.clone());
        let bus = jetstream().await?;
        let target_job = ContractId::declared("target-job-v1")
            .map_err(|_| Status::internal("Invalid target contract"))?;
        for (deployment_id, world_id, job_id, execution_id) in candidates {
            let entry = match pipeline_entry(&repo, space_id, &world_id, deployment_id, Some(&target_job), false).await {
                Ok(entry) => entry,
                Err(status) if status.code() == tonic::Code::FailedPrecondition => continue,
                Err(status) => return Err(status),
            };
            let Some((writer_runner, writer_binding, binding)) = indiv_writer(&entry.plan, &entry.system_id) else {
                continue;
            };
            if binding["connection_id"].as_str() != Some(reader.resource_id.as_str())
                || binding["database"].as_str() != Some(reader.database.as_str())
            {
                continue;
            }
            let (source, writer) = tokio::try_join!(
                super::find_outcome(&bus, deployment_id, &entry.runner_id, Wanted::Job(&job_id)),
                super::find_outcome(&bus, deployment_id, writer_runner, Wanted::Execution(&execution_id)),
            )?;
            let (Some(JobOutcome::Completed(source)), Some(JobOutcome::Completed(writer))) = (source, writer) else {
                continue;
            };
            if source.execution_id != execution_id || source.binding_id != entry.system_id
                || writer.binding_id != writer_binding
            {
                continue;
            }
            let mut archives = source.outputs.iter().filter(|output| output.contract.as_str() == "document.zip");
            let Some(archive) = archives.next() else { continue };
            if archives.next().is_some() {
                continue;
            }
            let header = pinned_digest(binding, "/header/digest/hex")?.to_owned();
            let snapshot = reader.read::<Snapshot>(
                "SELECT snapshot_sha256, row_count FROM fec_individual_import_receipts FINAL WHERE source_blake3 = {source:String} AND header_digest = {header:String} LIMIT 1 FORMAT JSONEachRow",
                &[("param_source", archive.object.digest().hex()), ("param_header", &header)], 1,
            ).await?.pop();
            if let Some(snapshot) = snapshot {
                return Ok(Some((Resolved {
                    deployment_id, world_id, job_id, execution_id, binding: binding.clone(), header, snapshot,
                }, reader)));
            }
        }
        Ok(None)
    }

    pub(super) async fn read_fec_import(
        &self,
        query: QueryFecImportRequest,
    ) -> Result<QueryFecImportResponse, Status> {
        check_label(&query.space_id, "A workspace ID is required")?;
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
        let (resolved, reader) = self.resolve_fec(&query.space_id, &query.job_id).await?;
        let Resolved { deployment_id, world_id, job_id, execution_id, binding, header, snapshot } = resolved;
        let (binding, header) = (&binding, header.as_str());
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
        let ids: Vec<&str> = records.iter().map(|record| record.committee_id.as_str()).collect();
        if let Some(master) = committee_master(reader, binding, &ids).await? {
            for record in &mut records {
                record.reporting_committee =
                    master.committees.get(&record.committee_id).map(|committee| FecCommittee {
                        name: committee.name.clone(),
                        type_code: committee.type_code.clone(),
                        designation_code: committee.designation_code.clone(),
                        source_line: committee.source_line,
                        archive_blake3: master.archive.clone(),
                        header_blake3: master.header.clone(),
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

    /// Resolves the latest (or the given) completed FEC run in a workspace to
    /// its pinned writer binding and committed warehouse snapshot.
    async fn resolve_fec(&self, space_id: &str, job_id: &str) -> Result<(Resolved, &Reader), Status> {
        if !job_id.is_empty() && Uuid::parse_str(job_id).is_err() {
            return Err(Status::invalid_argument("Invalid FEC job ID"));
        }
        let pool = self
            .pool
            .as_ref()
            .ok_or_else(|| Status::unavailable("Pipeline admission history is unavailable"))?;
        let rows = sqlx::query_as::<_, (Uuid, String, String, String, sqlx::types::Json<ObjectRef>)>(
            RUN_QUERY,
        ).bind(space_id).bind(job_id).bind(FEC_ARCHIVE_CONTRACT)
            .fetch_optional(pool).await
            .map_err(|error| { tracing::warn!(%error, "could not resolve FEC run"); Status::unavailable("Could not resolve FEC run") })?;
        let (deployment_id, world_id, job_id, execution_id, sqlx::types::Json(source)) =
            rows.ok_or_else(|| Status::not_found("No FEC archive run matches in this workspace"))?;
        let repo = valled::data::pgsql::postgres::PostgresRepository::new(pool.clone());
        let contract = ContractId::declared(FEC_ARCHIVE_CONTRACT)
            .map_err(|_| Status::internal("Invalid FEC contract"))?;
        let entry = pipeline_entry(
            &repo,
            space_id,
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
        let header = pinned_digest(binding, "/header/digest/hex")?.to_owned();
        let source_digest = source.digest().hex();
        let snapshot = reader.read::<Snapshot>(
            "SELECT snapshot_sha256, row_count FROM fec_import_receipts FINAL WHERE source_blake3 = {source:String} AND header_digest = {header:String} LIMIT 1 FORMAT JSONEachRow",
            &[("param_source", source_digest), ("param_header", &header)], 1).await?
            .pop().ok_or_else(|| Status::data_loss("The completed run has no FEC warehouse receipt"))?;
        Ok((
            Resolved { deployment_id, world_id, job_id, execution_id, binding: binding.clone(), header, snapshot },
            reader,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::DatasetGroupKey;

    fn group(field: &str, value: Option<&str>, rows: u64) -> DatasetGroup {
        DatasetGroup {
            keys: vec![DatasetGroupKey { field: field.into(), value: value.map(Into::into), ..Default::default() }],
            row_count: rows,
        }
    }

    #[test]
    fn labels_matched_committees_and_leaves_other_groups_untouched() {
        let master = Master {
            archive: "a".repeat(64),
            header: "b".repeat(64),
            committees: [(
                "C00694323".to_owned(),
                Committee { committee_id: "C00694323".into(), name: "WINRED".into(), type_code: "V".into(), designation_code: "U".into(), source_line: 6588 },
            )]
            .into(),
        };
        let mut groups = vec![
            group(COMMITTEE_FIELD, Some("C00694323"), 348_042),
            group(COMMITTEE_FIELD, Some("C99999999"), 7),
            group(COMMITTEE_FIELD, None, 3),
            group("candidate_id", Some("C00694323"), 2),
        ];
        let before = groups.clone();
        apply_committee_labels(&master, &mut groups);
        let key = &groups[0].keys[0];
        assert_eq!(key.value.as_deref(), Some("C00694323"));
        assert_eq!(key.label.as_deref(), Some("WINRED"));
        assert_eq!(
            key.citation,
            Some(DatasetKeyCitation { source: "cm.txt".into(), line: 6588, archive_blake3: "a".repeat(64), header_blake3: "b".repeat(64) })
        );
        assert_eq!(groups[1..], before[1..]);
        assert_eq!(groups.iter().map(|g| g.row_count).collect::<Vec<_>>(), [348_042, 7, 3, 2]);
    }

    #[tokio::test]
    async fn a_missing_or_unreadable_master_returns_the_original_groups() {
        // Nothing listens on port 9: any warehouse read fails.
        let reader = Reader {
            client: Client::new(),
            endpoint: Url::parse("http://127.0.0.1:9/").unwrap(),
            resource_id: "r".into(),
            database: "d".into(),
            username: HeaderValue::from_static("u"),
            password: HeaderValue::from_static("p"),
        };
        let pinned = serde_json::json!({ "committee_master": {
            "archive": { "digest": { "hex": "a".repeat(64) } },
            "header": { "digest": { "hex": "b".repeat(64) } },
        }});
        for binding in [serde_json::json!({}), serde_json::json!({ "committee_master": null }), pinned] {
            let mut groups = vec![group(COMMITTEE_FIELD, Some("C00694323"), 348_042), group(COMMITTEE_FIELD, None, 3)];
            let before = groups.clone();
            label_committees(&reader, &binding, &mut groups).await;
            assert_eq!(groups, before, "{binding}");
        }
    }
}
