use aws_config::BehaviorVersion;
use aws_credential_types::Credentials;
use aws_sdk_s3::{config::Region, primitives::ByteStream, Client};

pub async fn minio_client() -> Client {
    let creds = Credentials::new(
        "gumshoe",
        "gumshoe-dev-password",
        None,
        None,
        "static",
    );

    let config = aws_config::defaults(BehaviorVersion::latest())
        .region(Region::new("us-east-1"))
        .endpoint_url("http://127.0.0.1:9000")
        .credentials_provider(creds)
        .load()
        .await;

    Client::new(&config)
}

pub async fn put_object(
    client: &Client,
    bucket: &str,
    key: &str,
    bytes: Vec<u8>,
    content_type: Option<&str>,
) -> anyhow::Result<()> {
    let mut req = client
        .put_object()
        .bucket(bucket)
        .key(key)
        .body(ByteStream::from(bytes));

    if let Some(content_type) = content_type {
        req = req.content_type(content_type);
    }

    req.send().await?;

    Ok(())
}