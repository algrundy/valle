//! DEVELOPMENT PROOF: drives Mission Mode and bounded missions through a
//! running VAPI and the deployed stack, printing what each step observed.
//!
//!     cargo run -p vapi --example mission_proof -- --allow-stack-writes VAPI_URL [COMPOSITION_ID]
//!
//! Uses the Sensing Array template with Vrf's paced fixture receiver (no
//! hardware). This writes blueprints, deployments, missions and evidence to
//! the selected stack. Use an isolated stack. Each required outcome is checked;
//! unexpected success, failure or missing evidence exits unsuccessfully.

use std::time::{Duration, Instant};

use prost_types::{Struct, Value, value::Kind};
use serde_json::json;
use vapi::{
    catalog::{json_to_struct, struct_to_json},
    proto::{
        ApplyTemplateRequest, CancelMissionRequest, CommitCompositionRequest, CommitIntent,
        GetCatalogRequest, GetCompositionSubmissionRequest, GetMissionRequest,
        LoadCompositionRequest, Mission, PlanCompositionRequest, ReadMissionEvidenceRequest,
        SaveCompositionRequest, StartMissionRequest,
        composer_service_client::ComposerServiceClient,
        mission_service_client::MissionServiceClient,
    },
};

const SPACE: &str = "sensing-lab";
const PACK: &str = "sensing-array";
const TEMPLATE: &str = "rf-bounded-capture";

type Composer = ComposerServiceClient<tonic::transport::Channel>;
type Missions = MissionServiceClient<tonic::transport::Channel>;

#[tokio::main]
async fn main() -> anyhow::Result<()> {
    let mut args = std::env::args().skip(1);
    anyhow::ensure!(
        args.next().as_deref() == Some("--allow-stack-writes"),
        "this proof writes to its target stack; use --allow-stack-writes with an explicit isolated VAPI URL"
    );
    let url = args.next().ok_or_else(|| anyhow::anyhow!("an explicit isolated VAPI URL is required"))?;
    let composition_id = args.next().unwrap_or_else(|| format!("rf-proof-{}", uuid::Uuid::new_v4().simple()));
    anyhow::ensure!(args.next().is_none(), "unexpected extra argument");
    let channel = tonic::transport::Channel::from_shared(url)?.connect().await?;
    let mut composer = ComposerServiceClient::new(channel.clone());
    let mut missions = MissionServiceClient::new(channel);
    let run = uuid::Uuid::new_v4().simple().to_string()[..8].to_owned();
    let serial = format!("proof-{run}");

    step("1. The pack registered vrf in the builder catalog");
    let catalog = composer
        .get_catalog(GetCatalogRequest { space_id: SPACE.into() })
        .await?
        .into_inner();
    let vrf = catalog
        .entries
        .iter()
        .find(|entry| entry.r#ref == "catalog/vrf")
        .ok_or_else(|| anyhow::anyhow!("catalog/vrf is not in the catalog"))?;
    println!(
        "   {} v{} tags={:?} settings={:?}",
        vrf.label,
        vrf.version,
        vrf.tags,
        vrf.settings.iter().map(|field| (&field.name, field.kind)).collect::<Vec<_>>()
    );

    step("2. Mission Mode saves a blueprint (fractional band edge, two sample rates)");
    let loaded = composer
        .load_composition(LoadCompositionRequest {
            space_id: SPACE.into(),
            composition_id: composition_id.clone(),
            revision: 0,
        })
        .await;
    let base = match loaded {
        Ok(document) => document.into_inner().revision,
        Err(error) if error.code() == tonic::Code::NotFound => 0,
        Err(error) => return Err(error.into()),
    };
    let applied = composer
        .apply_template(ApplyTemplateRequest {
            space_id: SPACE.into(),
            composition_id: composition_id.clone(),
            title: "RF capture (proof)".into(),
            pack_id: PACK.into(),
            template_id: TEMPLATE.into(),
            parameters: Some(object(json!({
                "backend": "fixture",
                "serial": serial,
                "minimum_hz": 88000000.5,
                "maximum_hz": 108000000,
                "sample_rates_hz": [250000, 2048000],
                "bandwidth_hz": 200000,
                "maximum_duration_ms": 30000,
                "maximum_samples": 4194304,
                "maximum_iq_bytes": 33554432
            }))),
            base_revision: base,
        })
        .await?
        .into_inner();
    anyhow::ensure!(!applied.conflict, "the blueprint changed concurrently");
    println!("   saved revision {}", applied.revision);

    step("3. Engineering Mode pins gain stages (an advanced setting the form does not own)");
    let mut document = composer
        .load_composition(LoadCompositionRequest {
            space_id: SPACE.into(),
            composition_id: composition_id.clone(),
            revision: applied.revision,
        })
        .await?
        .into_inner();
    let mut composition = document.composition.take().unwrap();
    let mut settings = struct_to_json(composition.symbols[0].settings.as_ref().unwrap());
    settings["bindings"]["receiver"]["gains_db"] = json!({"LNA": 16.5, "VGA": 20});
    composition.symbols[0].settings = Some(json_to_struct(&settings));
    let saved = composer
        .save_composition(SaveCompositionRequest {
            composition: Some(composition.clone()),
            layout: document.layout,
            base_revision: applied.revision,
        })
        .await?
        .into_inner();
    anyhow::ensure!(!saved.conflict, "Engineering save conflicted with another edit");
    println!("   saved revision {}", saved.revision);

    step("4. Validate and deploy the saved revision through the composer path");
    let plan = composer
        .plan_composition(PlanCompositionRequest { composition: Some(composition) })
        .await?
        .into_inner();
    for diagnostic in &plan.diagnostics {
        println!("   [{}] {}", diagnostic.code, diagnostic.message);
    }
    anyhow::ensure!(plan.deployable, "the blueprint is not deployable");
    let receipt = composer
        .commit_composition(CommitCompositionRequest {
            space_id: SPACE.into(),
            composition_id: composition_id.clone(),
            revision: saved.revision,
            intent: CommitIntent::Deploy as i32,
            request_key: format!("proof-{run}"),
            expected_composition_digest: plan.composition_digest.clone(),
            ..Default::default()
        })
        .await?
        .into_inner();
    anyhow::ensure!(receipt.accepted, "deployment refused: {:?}", receipt.plan);
    let started = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(3)).await;
        let status = composer
            .get_composition_submission(GetCompositionSubmissionRequest {
                space_id: SPACE.into(),
                submission_id: receipt.submission_id.clone(),
            })
            .await?
            .into_inner();
        let deployment = status.deployments.first();
        println!(
            "   {:>4}s submission={} deployment={} {}",
            started.elapsed().as_secs(),
            status.status,
            deployment.map(|d| d.status.as_str()).unwrap_or("-"),
            status.diagnostic
        );
        if status.status == "rejected" {
            anyhow::bail!("deployment rejected: {}", status.diagnostic);
        }
        if deployment.is_some_and(|d| d.status == "active") {
            break;
        }
        anyhow::ensure!(started.elapsed() < Duration::from_secs(420), "deployment did not activate");
    }

    let request = |centers: &[f64], samples: u64| {
        object(json!({
            "schema_version": 1,
            "centers_hz": centers,
            "sample_rate_hz": 250000,
            "samples_per_center": samples
        }))
    };

    step("5. A bounded capture runs to completion with digest-verified evidence");
    let first = start(&mut missions, &composition_id, request(&[100e6], 1048576), 60, &format!("a-{run}")).await?;
    let first = follow(&mut missions, &first.mission_id, None).await?;
    anyhow::ensure!(first.state == "completed", "capture ended {}: {}", first.state, first.detail);
    anyhow::ensure!(!first.outputs.is_empty(), "completed capture has no evidence");
    for (index, output) in first.outputs.iter().enumerate() {
        let object = output.object.as_ref().unwrap();
        println!("   output {index}: {} {} bytes {}", output.contract, object.size_bytes, object.object_key);
    }
    let evidence = missions
        .read_mission_evidence(ReadMissionEvidenceRequest {
            space_id: SPACE.into(),
            mission_id: first.mission_id.clone(),
            output_index: 0,
        })
        .await?
        .into_inner();
    anyhow::ensure!(evidence.verified, "capture evidence was not verified");
    let manifest: serde_json::Value = serde_json::from_slice(&evidence.content)?;
    println!(
        "   capture manifest verified={} center={} rate={} samples={} gains={} job={} execution={}",
        evidence.verified,
        manifest["metadata"]["center_hz"],
        manifest["metadata"]["sample_rate_hz"],
        manifest["metadata"]["sample_count"],
        manifest["metadata"]["gains_db"],
        manifest["job_id"],
        manifest["execution_id"]
    );

    step("6. Exclusive receiver: a second mission on the same receiver is refused");
    let long = start(&mut missions, &composition_id, request(&[90e6, 95e6, 100e6, 105e6], 1048576), 60, &format!("b-{run}")).await?;
    match start(&mut missions, &composition_id, request(&[100e6], 1024), 60, &format!("c-{run}")).await {
        Err(error) if error.code() == tonic::Code::FailedPrecondition => println!("   refused: {error}"),
        Err(error) => return Err(error.into()),
        Ok(mission) => anyhow::bail!("exclusive receiver accepted a second mission: {}", mission.mission_id),
    }

    step("7. Cancelling a running capture stops it and frees the receiver");
    let wait_started = Instant::now();
    loop {
        let mission = get(&mut missions, &long.mission_id).await?;
        if mission.state == "running" {
            break;
        }
        anyhow::ensure!(!mission.terminal, "capture ended {} before cancellation could be tested", mission.state);
        anyhow::ensure!(wait_started.elapsed() < Duration::from_secs(20), "capture never entered running state");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let cancel_at = Instant::now();
    missions
        .cancel_mission(CancelMissionRequest {
            space_id: SPACE.into(),
            mission_id: long.mission_id.clone(),
        })
        .await?;
    let cancelled = follow(&mut missions, &long.mission_id, Some(cancel_at)).await?;
    anyhow::ensure!(cancelled.state == "cancelled", "cancelled capture ended {}", cancelled.state);
    anyhow::ensure!(cancelled.outputs.is_empty(), "cancelled capture committed evidence");
    println!("   outputs committed: {}", cancelled.outputs.len());
    let after = start(&mut missions, &composition_id, request(&[100e6], 262144), 60, &format!("d-{run}")).await?;
    let after = follow(&mut missions, &after.mission_id, None).await?;
    anyhow::ensure!(after.state == "completed", "receiver was not reusable: {}", after.state);

    step("8. A mission whose deadline passes mid-capture expires");
    let late = start(&mut missions, &composition_id, request(&[90e6, 95e6, 100e6, 105e6], 1048576), 6, &format!("e-{run}")).await?;
    let late = follow(&mut missions, &late.mission_id, None).await?;
    anyhow::ensure!(late.state == "expired", "deadline capture ended {}", late.state);

    step("9. Retrying a start with the same key returns the same mission");
    let replay = start(&mut missions, &composition_id, request(&[100e6], 262144), 60, &format!("d-{run}")).await?;
    println!("   replayed {} (original {})", replay.mission_id, after.mission_id);
    anyhow::ensure!(replay.mission_id == after.mission_id, "retry created another measurement");

    step("10. Invalid requests fail clearly");
    match start(&mut missions, &composition_id, object(json!({"schema_version": 1, "centers_hz": [100e6], "sample_rate_hz": 250000})), 60, &format!("f-{run}")).await {
        Err(error) if error.code() == tonic::Code::InvalidArgument => println!("   before acceptance: {error}"),
        Err(error) => return Err(error.into()),
        Ok(mission) => anyhow::bail!("invalid request was accepted: {}", mission.mission_id),
    }
    let outside = start(&mut missions, &composition_id, request(&[150e6], 1024), 60, &format!("g-{run}")).await?;
    let outside = follow(&mut missions, &outside.mission_id, None).await?;
    anyhow::ensure!(outside.state == "failed", "out-of-band capture ended {}", outside.state);
    Ok(())
}

fn step(title: &str) {
    println!("\n{title}");
}

fn object(value: serde_json::Value) -> Struct {
    json_to_struct(value.as_object().expect("an object"))
}

async fn start(
    missions: &mut Missions,
    composition_id: &str,
    request: Struct,
    deadline_seconds: u32,
    key: &str,
) -> Result<Mission, tonic::Status> {
    let mission = missions
        .start_mission(StartMissionRequest {
            space_id: SPACE.into(),
            composition_id: composition_id.into(),
            pack_id: PACK.into(),
            template_id: TEMPLATE.into(),
            binding_id: String::new(),
            request: Some(request),
            deadline_seconds,
            request_key: key.into(),
        })
        .await?
        .into_inner();
    println!("   started {} on {} ({})", mission.mission_id, mission.resource_key, mission.state);
    Ok(mission)
}

async fn get(missions: &mut Missions, id: &str) -> anyhow::Result<Mission> {
    Ok(missions
        .get_mission(GetMissionRequest {
            space_id: SPACE.into(),
            mission_id: id.into(),
        })
        .await?
        .into_inner())
}

/// Polls until terminal, printing each state the mission entered.
async fn follow(missions: &mut Missions, id: &str, since: Option<Instant>) -> anyhow::Result<Mission> {
    let started = Instant::now();
    loop {
        let mission = get(missions, id).await?;
        if mission.terminal {
            for event in &mission.events {
                println!("   · {:<10} {}", event.state, event.detail);
            }
            if let Some(since) = since {
                println!("   terminal {:.1}s after the request", since.elapsed().as_secs_f64());
            }
            return Ok(mission);
        }
        anyhow::ensure!(started.elapsed() < Duration::from_secs(180), "mission {id} did not finish");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }
}

#[allow(dead_code)]
fn number(value: f64) -> Value {
    Value { kind: Some(Kind::NumberValue(value)) }
}
