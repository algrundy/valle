

use bytes::{Bytes, BytesMut};
use futures_util::StreamExt;


pub struct ClickhouseReadClient {
    http: reqwest::Client,
    endpoint: String,
    database: String,
    credentials: Option<(String, String)>,
}

impl ClickhouseReadClient {
    pub fn new(
        endpoint: impl Into<String>,
        database: impl Into<String>,
        user: Option<String>,
        password: Option<String>,
    ) -> anyhow::Result<Self> {
        let endpoint = endpoint.into();
        let url = reqwest::Url::parse(&endpoint)?;
        anyhow::ensure!(
            matches!(url.scheme(), "https" | "http"),
            "ClickHouse endpoint must use HTTP or HTTPS"
        );
        let credentials = match (user, password) {
            (None, None) => None,
            (Some(user), Some(password)) if !user.is_empty() => Some((user, password)),
            _ => anyhow::bail!("ClickHouse user and password must be configured together"),
        };
        Ok(Self {
            http: reqwest::Client::builder()
                .connect_timeout(std::time::Duration::from_secs(5))
                .timeout(std::time::Duration::from_secs(30))
                .build()?,
            endpoint,
            database: database.into(),
            credentials,
        })
    }

    pub async fn query(&self, sql: &str, maximum_bytes: usize) -> anyhow::Result<Bytes> {
        anyhow::ensure!(
            maximum_bytes > 0,
            "ClickHouse response limit must be positive"
        );
        anyhow::ensure!(!sql.trim().is_empty(), "ClickHouse query is empty");
        let maximum_bytes_parameter = maximum_bytes.to_string();
        let mut request = self.http.post(&self.endpoint).query(&[
            ("database", self.database.as_str()),
            ("readonly", "2"),
            ("max_result_bytes", maximum_bytes_parameter.as_str()),
        ]);
        if let Some((user, password)) = &self.credentials {
            request = request.basic_auth(user, Some(password));
        }
        let response = request
            .body(sql.to_owned())
            .send()
            .await?
            .error_for_status()?;
        if let Some(length) = response.content_length() {
            anyhow::ensure!(
                length <= maximum_bytes as u64,
                "ClickHouse response is too large"
            );
        }
        let mut body = BytesMut::new();
        let mut stream = response.bytes_stream();
        while let Some(chunk) = stream.next().await {
            let chunk = chunk?;
            anyhow::ensure!(
                body.len().saturating_add(chunk.len()) <= maximum_bytes,
                "ClickHouse response is too large"
            );
            body.extend_from_slice(&chunk);
        }
        Ok(body.freeze())
    }
}
