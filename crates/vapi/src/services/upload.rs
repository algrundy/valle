//! Verified ingress for bounded originals accepted by deployed pipelines.
use std::{env, sync::Arc};

use object_store::{
    ObjectStore, ObjectStoreExt as _, PutMode, PutOptions, PutPayload, aws::AmazonS3Builder,
    path::Path,
};
use sha2::{Digest as _, Sha256};
use tonic::{Request, Response, Status};
use valle_core::objects::{ContentDigest, ObjectRef};

use crate::proto::{
    BeginUploadRequest, BeginUploadResponse, CompleteUploadRequest, CompleteUploadResponse,
    ImmutableObjectReference, TypedObjectReference, UploadDocumentRequest, UploadDocumentResponse,
    upload_service_server::UploadService,
};

pub const MAX_PDF_BYTES: usize = 16 * 1024 * 1024;
pub const MAX_FEC_ARCHIVE_BYTES: usize = 32 * 1024 * 1024;
pub(crate) const FEC_ARCHIVE_CONTRACT: &str = "fec-committee-transactions.zip";
/// Generic bound for a CSV source. Consumers apply their own tighter rules
/// (for example the FEC writer's 8 KiB header limit).
pub const MAX_CSV_BYTES: usize = 1024 * 1024;

pub(crate) fn upload_format(media_type: &str) -> Option<(&'static str, &'static str, usize, &'static [u8])> {
    match media_type {
        "application/pdf" => Some(("document.pdf", "pdf", MAX_PDF_BYTES, b"%PDF-")),
        "application/zip" => Some((FEC_ARCHIVE_CONTRACT, "zip", MAX_FEC_ARCHIVE_BYTES, b"PK\x03\x04")),
        "text/csv" => Some(("document.csv", "csv", MAX_CSV_BYTES, b"")),
        _ => None,
    }
}

/// Content rules beyond the signature: a CSV must be UTF-8 text with no
/// control characters other than tab, carriage return and line feed.
pub(crate) fn content_allowed(media_type: &str, content: &[u8]) -> bool {
    match media_type {
        "text/csv" => std::str::from_utf8(content)
            .is_ok_and(|text| !text.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\r' | '\n'))),
        _ => true,
    }
}

#[derive(Clone)]
pub struct UploadApi {
    store: Option<Arc<dyn ObjectStore>>,
    bucket: String,
    store_id: String,
}

impl UploadApi {
    pub fn enabled(&self) -> bool {
        self.store.is_some()
    }

    pub fn from_env() -> anyhow::Result<Self> {
        let bucket = env::var("VAPI_UPLOAD_BUCKET").unwrap_or_else(|_| "valle-evidence".into());
        let store_id = env::var("VAPI_UPLOAD_STORE_ID").unwrap_or_else(|_| "primary".into());
        let Ok(endpoint) = env::var("MINIO_ENDPOINT") else {
            tracing::warn!("MINIO_ENDPOINT is unset; VAPI source ingress is disabled");
            return Ok(Self {
                store: None,
                bucket,
                store_id,
            });
        };
        let region = env::var("MINIO_REGION").unwrap_or_else(|_| "us-east-1".into());
        let access = env::var("MINIO_ACCESS_KEY")?;
        let secret = env::var("MINIO_SECRET_KEY")?;
        let allow_http =
            env::var("MINIO_ALLOW_HTTP").is_ok_and(|value| value.eq_ignore_ascii_case("true"));
        let store = AmazonS3Builder::new()
            .with_endpoint(endpoint)
            .with_bucket_name(&bucket)
            .with_region(region)
            .with_access_key_id(access)
            .with_secret_access_key(secret)
            .with_allow_http(allow_http)
            .with_virtual_hosted_style_request(false)
            .build()?;
        Ok(Self {
            store: Some(Arc::new(store)),
            bucket,
            store_id,
        })
    }

    #[cfg(test)]
    fn with_store(store: Arc<dyn ObjectStore>) -> Self {
        Self {
            store: Some(store),
            bucket: "valle-evidence".into(),
            store_id: "primary".into(),
        }
    }
}

#[tonic::async_trait]
impl UploadService for UploadApi {
    async fn begin_upload(
        &self,
        _request: Request<BeginUploadRequest>,
    ) -> Result<Response<BeginUploadResponse>, Status> {
        Err(Status::unimplemented(
            "Use UploadDocument; multipart upload is not available",
        ))
    }

    async fn complete_upload(
        &self,
        _request: Request<CompleteUploadRequest>,
    ) -> Result<Response<CompleteUploadResponse>, Status> {
        Err(Status::unimplemented(
            "Use UploadDocument; multipart upload is not available",
        ))
    }

    async fn upload_document(
        &self,
        request: Request<UploadDocumentRequest>,
    ) -> Result<Response<UploadDocumentResponse>, Status> {
        let store = self.store.as_ref().ok_or_else(|| {
            Status::failed_precondition("Valle object storage is not configured for uploads")
        })?;
        let input = request.into_inner();
        let (contract, extension, maximum_bytes, signature) = upload_format(&input.declared_content_type)
            .ok_or_else(|| Status::invalid_argument("Choose a PDF, FEC ZIP archive or CSV file"))?;
        if input.filename.trim().is_empty()
            || input.filename.len() > 240
            || input.content.is_empty()
            || input.content.len() > maximum_bytes
            || input.byte_length != input.content.len() as u64
            || !input.content.starts_with(signature)
            || !content_allowed(&input.declared_content_type, &input.content)
        {
            return Err(Status::invalid_argument(
                "Upload a PDF up to 16 MiB, an FEC ZIP up to 32 MiB or a UTF-8 CSV up to 1 MiB with its exact byte length",
            ));
        }
        let expected = input.client_sha256.to_ascii_lowercase();
        if expected.len() != 64 || !expected.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(Status::invalid_argument(
                "client_sha256 must be 64 hexadecimal characters",
            ));
        }
        let sha256 = format!("{:x}", Sha256::digest(&input.content));
        if sha256 != expected {
            return Err(Status::invalid_argument(
                "Source bytes do not match client_sha256",
            ));
        }
        let blake3 = blake3::hash(&input.content).to_hex().to_string();
        let key = format!("sources/blake3/{blake3}.{extension}");
        let object = ObjectRef::immutable(
            &self.store_id,
            &self.bucket,
            &key,
            ContentDigest::blake3(&blake3).map_err(|_| Status::internal("Invalid digest"))?,
            input.byte_length,
            &input.declared_content_type,
        )
        .map_err(|_| Status::internal("Invalid object store configuration"))?;
        let path = Path::parse(&key).map_err(|_| Status::internal("Invalid object key"))?;
        let uploaded = match store
            .put_opts(
                &path,
                PutPayload::from(input.content.clone()),
                PutOptions {
                    mode: PutMode::Create,
                    ..Default::default()
                },
            )
            .await
        {
            Ok(_) => true,
            Err(object_store::Error::AlreadyExists { .. }) => false,
            Err(error) => {
                tracing::error!(error = ?error, "source ingress write failed");
                return Err(Status::unavailable("Valle could not store the source"));
            }
        };
        let metadata = store.head(&path).await.map_err(|error| {
            tracing::error!(error = ?error, "source ingress read-back failed");
            Status::unavailable("Valle could not verify the stored source")
        })?;
        if metadata.size as u64 != object.size_bytes() {
            return Err(Status::data_loss(
                "Stored source size does not match the upload",
            ));
        }
        let stored = store
            .get(&path)
            .await
            .map_err(|error| {
                tracing::error!(error = ?error, "source ingress read-back failed");
                Status::unavailable("Valle could not verify the stored source")
            })?
            .bytes()
            .await
            .map_err(|error| {
                tracing::error!(error = ?error, "source ingress read-back failed");
                Status::unavailable("Valle could not verify the stored source")
            })?;
        if stored.as_ref() != input.content.as_slice() {
            return Err(Status::data_loss(
                "Stored source bytes do not match the upload",
            ));
        }
        Ok(Response::new(UploadDocumentResponse {
            document_id: format!("document:sha256:{sha256}"),
            sha256,
            already_present: !uploaded,
            input: Some(TypedObjectReference {
                contract: contract.into(),
                object: Some(ImmutableObjectReference {
                    store_id: object.store_id().into(),
                    bucket: object.bucket().into(),
                    object_key: object.object_key().into(),
                    digest_algorithm: "blake3".into(),
                    digest_hex: object.digest().hex().into(),
                    size_bytes: object.size_bytes(),
                    media_type: object.media_type().into(),
                }),
            }),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use object_store::memory::InMemory;

    fn request(bytes: &[u8]) -> UploadDocumentRequest {
        UploadDocumentRequest {
            filename: "complaint.pdf".into(),
            declared_content_type: "application/pdf".into(),
            byte_length: bytes.len() as u64,
            client_sha256: format!("{:x}", Sha256::digest(bytes)),
            content: bytes.into(),
        }
    }

    #[tokio::test]
    async fn verified_pdf_upload_is_content_addressed_and_idempotent() {
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let api = UploadApi::with_store(store.clone());
        let bytes = b"%PDF-1.7\nsource";
        let first = api
            .upload_document(Request::new(request(bytes)))
            .await
            .unwrap()
            .into_inner();
        assert!(!first.already_present);
        assert_eq!(
            first.document_id,
            format!("document:sha256:{}", request(bytes).client_sha256)
        );
        let input = first.input.unwrap();
        assert_eq!(input.contract, "document.pdf");
        let object = input.object.unwrap();
        assert_eq!(object.store_id, "primary");
        assert_eq!(object.bucket, "valle-evidence");
        assert_eq!(
            object.object_key,
            format!("sources/blake3/{}.pdf", object.digest_hex)
        );
        assert_eq!(
            store
                .get(&Path::parse(&object.object_key).unwrap())
                .await
                .unwrap()
                .bytes()
                .await
                .unwrap()
                .as_ref(),
            bytes
        );
        let second = api
            .upload_document(Request::new(request(bytes)))
            .await
            .unwrap()
            .into_inner();
        assert!(second.already_present);
        assert_eq!(second.input.unwrap().object.unwrap(), object);
    }

    #[tokio::test]
    async fn fec_upload_requires_the_zip_signature_and_returns_its_contract() {
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let api = UploadApi::with_store(store);
        let zip_request = |bytes: &[u8]| UploadDocumentRequest {
            filename: "pas224.zip".into(),
            declared_content_type: "application/zip".into(),
            ..request(bytes)
        };
        let output = api.upload_document(Request::new(zip_request(b"PK\x03\x04fixture")))
            .await.unwrap().into_inner().input.unwrap();
        assert_eq!(output.contract, FEC_ARCHIVE_CONTRACT);
        let object = output.object.unwrap();
        assert_eq!(object.media_type, "application/zip");
        assert_eq!(object.object_key, format!("sources/blake3/{}.zip", object.digest_hex));
        let error = api.upload_document(Request::new(zip_request(b"%PDF-1.7")))
            .await.unwrap_err();
        assert_eq!(error.code(), tonic::Code::InvalidArgument);
    }

    #[tokio::test]
    async fn csv_upload_is_a_bounded_text_document() {
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let api = UploadApi::with_store(store);
        let csv = |bytes: &[u8]| UploadDocumentRequest {
            filename: "companies.csv".into(),
            declared_content_type: "text/csv".into(),
            ..request(bytes)
        };
        let output = api.upload_document(Request::new(csv(b"name,city\r\n\"Acme, Inc.\",Z\xc3\xbcrich\n")))
            .await.unwrap().into_inner().input.unwrap();
        assert_eq!(output.contract, "document.csv");
        let object = output.object.unwrap();
        assert_eq!(object.media_type, "text/csv");
        assert_eq!(object.object_key, format!("sources/blake3/{}.csv", object.digest_hex));
        for bad in [&b"a,b\x00\n"[..], b"a,\xff\n", b"a\x1bb\n", &vec![b'a'; MAX_CSV_BYTES + 1]] {
            let error = api.upload_document(Request::new(csv(bad))).await.unwrap_err();
            assert_eq!(error.code(), tonic::Code::InvalidArgument);
        }
    }

    #[tokio::test]
    async fn wrong_hash_or_existing_corrupt_object_is_never_accepted() {
        let store: Arc<dyn ObjectStore> = Arc::new(InMemory::new());
        let api = UploadApi::with_store(store.clone());
        let bytes = b"%PDF-1.7\nsource";
        let mut wrong = request(bytes);
        wrong.client_sha256 = "a".repeat(64);
        assert_eq!(
            api.upload_document(Request::new(wrong))
                .await
                .unwrap_err()
                .code(),
            tonic::Code::InvalidArgument
        );
        let key = format!("sources/blake3/{}.pdf", blake3::hash(bytes).to_hex());
        store
            .put(
                &Path::parse(&key).unwrap(),
                PutPayload::from(b"different".to_vec()),
            )
            .await
            .unwrap();
        assert_eq!(
            api.upload_document(Request::new(request(bytes)))
                .await
                .unwrap_err()
                .code(),
            tonic::Code::DataLoss
        );
    }
}
