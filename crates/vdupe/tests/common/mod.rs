#![allow(dead_code)]
use valle_core::{
    components::ContractId,
    context::{DataScope, ExecutionContext},
    jobs::{Job, TypedObjectRef},
    objects::{ContentDigest, ObjectRef, SignedObjectRef},
    transport::{PublishedOutput, ResultEnvelope, WorkEnvelope},
};
use vdupe::fetch::{
    Authority, FetchBatch, FetchCandidate, FetchOperation, FetchRequest, TransactionEncoding,
};

pub fn object(digest: ContentDigest, size: u64) -> ObjectRef {
    ObjectRef::immutable(
        "local",
        "vdupe-test",
        format!("inputs/{}.json", digest.hex()),
        digest,
        size,
        "application/json",
    )
    .unwrap()
}
pub fn authority() -> Authority {
    Authority {
        namespace: "yzy-investigation".into(),
        dataset_revision: "raw-v1".into(),
        cluster: "solana-mainnet-beta".into(),
        system_id: "solana".into(),
        tram_id: "fetch".into(),
        binding_id: "fetch-transaction".into(),
        descriptor_ref: SignedObjectRef {
            payload_kind: "component-descriptor".into(),
            schema_version: 1,
            object: object(ContentDigest::blake3("a".repeat(64)).unwrap(), 1),
            signing_key_id: "dev-test".into(),
            signature: vec![1; 64],
        },
        input_contract: ContractId::declared("solana-fetch-v1").unwrap(),
        output_contract: ContractId::declared("solana-raw-v1").unwrap(),
        scope: DataScope::Public,
        input_subject: "test.vdupe.fetch".into(),
        work_subject: "test.vdupe.work".into(),
        result_subject: "test.vdupe.result".into(),
        dead_letter_subject: "test.vdupe.dlq".into(),
        consumer_name: "vdupe-test".into(),
    }
}
pub fn request(signature: char) -> FetchRequest {
    FetchRequest {
        cluster: "solana-mainnet-beta".into(),
        operation: FetchOperation::GetTransaction {
            signature: signature.to_string().repeat(88),
            encoding: TransactionEncoding::Json,
            max_supported_transaction_version: 0,
        },
    }
}
pub fn candidate(a: &Authority, signature: char) -> FetchCandidate {
    let request = request(signature);
    let input = TypedObjectRef {
        contract: a.input_contract.clone(),
        object: object(
            request.digest().unwrap(),
            request.canonical_bytes().unwrap().len() as u64,
        ),
    };
    FetchCandidate {
        request,
        work: WorkEnvelope {
            schema_version: 1,
            system_id: a.system_id.clone(),
            tram_id: a.tram_id.clone(),
            job: Job {
                schema_version: 1,
                id: "producer-job".into(),
                idempotency_key: "producer-id".into(),
                execution: ExecutionContext::public("exec-1", "trace-1"),
                binding_id: a.binding_id.clone(),
                descriptor_ref: Some(a.descriptor_ref.clone()),
                native_service: None,
                inputs: vec![input],
                attempt: 0,
                workflow: None,
            },
        },
    }
}
pub fn batch(a: &Authority, signatures: &[char]) -> FetchBatch {
    FetchBatch {
        schema_version: 1,
        candidates: signatures.iter().map(|c| candidate(a, *c)).collect(),
    }
}
pub fn result(a: &Authority, job: &str) -> ResultEnvelope {
    ResultEnvelope {
        schema_version: 1,
        system_id: a.system_id.clone(),
        tram_id: a.tram_id.clone(),
        job_id: job.into(),
        execution_id: "exec-1".into(),
        trace_id: "trace-1".into(),
        binding_id: a.binding_id.clone(),
        outputs: vec![PublishedOutput {
            contract: a.output_contract.clone(),
            object: object(ContentDigest::blake3("b".repeat(64)).unwrap(), 10),
            emitted_records: 1,
        }],
        execution: None,
        workflow: None,
    }
}
