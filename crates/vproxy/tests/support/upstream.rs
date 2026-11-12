//! Scriptable HTTPS origin for vproxy tests and the local e2e example.
//! Signed by a throwaway CA so vproxy's real certificate verification runs.
#![allow(dead_code)]
use std::{
    collections::HashMap,
    net::SocketAddr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub const HOST: &str = "upstream.test";
pub const BIG_BYTES: usize = 3 * 1024 * 1024;
/// Deterministic minimal PDF served at `/pages/filing.pdf`; includes CR/LF and
/// a NUL so byte-exact archive checks catch any newline or text mangling.
pub const FIXTURE_PDF: &[u8] = b"%PDF-1.4\n%\xe2\xe3\xcf\xd3\r\n1 0 obj<</Type/Catalog/Pages 2 0 R>>endobj\n2 0 obj<</Type/Pages/Kids[3 0 R]/Count 1>>endobj\n3 0 obj<</Type/Page/Parent 2 0 R/MediaBox[0 0 200 200]>>endobj\n\x00\r\ntrailer<</Root 1 0 R>>\n%%EOF\n";

/// Last request headers seen per path.
pub type HeaderLog = HashMap<String, Vec<(String, String)>>;

#[derive(Clone, Default)]
pub struct Recorder {
    pub hits: Arc<Mutex<HashMap<String, u64>>>,
    pub headers: Arc<Mutex<HeaderLog>>,
    pub connections: Arc<AtomicU64>,
    pub requests: Arc<AtomicU64>,
}

impl Recorder {
    pub fn hits(&self, path: &str) -> u64 {
        self.hits.lock().unwrap().get(path).copied().unwrap_or(0)
    }
    pub fn last_headers(&self, path: &str) -> Vec<(String, String)> {
        self.headers
            .lock()
            .unwrap()
            .get(path)
            .cloned()
            .unwrap_or_default()
    }
}

pub struct Upstream {
    pub addr: SocketAddr,
    pub ca_pem: String,
    pub recorder: Recorder,
}

pub async fn start(names: &[&str]) -> Upstream {
    start_on("127.0.0.1:0", names).await
}

pub async fn start_on(bind: &str, names: &[&str]) -> Upstream {
    use rcgen::{BasicConstraints, CertificateParams, DnType, IsCa, Issuer, KeyPair};
    let ca_key = KeyPair::generate().unwrap();
    let mut ca_params = CertificateParams::new(Vec::<String>::new()).unwrap();
    ca_params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
    ca_params
        .distinguished_name
        .push(DnType::CommonName, "vproxy test CA");
    let ca_cert = ca_params.self_signed(&ca_key).unwrap();
    let issuer = Issuer::new(ca_params, ca_key);
    let leaf_key = KeyPair::generate().unwrap();
    let leaf_params =
        CertificateParams::new(names.iter().map(|n| n.to_string()).collect::<Vec<_>>()).unwrap();
    let leaf = leaf_params.signed_by(&leaf_key, &issuer).unwrap();

    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_no_client_auth()
        .with_single_cert(
            vec![leaf.der().clone(), ca_cert.der().clone()],
            rustls::pki_types::PrivateKeyDer::Pkcs8(leaf_key.serialize_der().into()),
        )
        .unwrap();
    config.alpn_protocols = vec![b"http/1.1".to_vec()];
    let acceptor = tokio_rustls::TlsAcceptor::from(Arc::new(config));
    let listener = tokio::net::TcpListener::bind(bind).await.unwrap();
    let addr = listener.local_addr().unwrap();
    let recorder = Recorder::default();
    let serve_recorder = recorder.clone();
    tokio::spawn(async move {
        loop {
            let Ok((tcp, _)) = listener.accept().await else {
                continue;
            };
            let acceptor = acceptor.clone();
            let recorder = serve_recorder.clone();
            recorder.connections.fetch_add(1, Ordering::Relaxed);
            tokio::spawn(async move {
                if let Ok(tls) = acceptor.accept(tcp).await {
                    let _ = serve(tls, recorder).await;
                }
            });
        }
    });
    Upstream {
        addr,
        ca_pem: ca_cert.pem(),
        recorder,
    }
}

type Tls = tokio_rustls::server::TlsStream<tokio::net::TcpStream>;

async fn read_head(stream: &mut Tls, buffer: &mut Vec<u8>) -> Option<Vec<u8>> {
    loop {
        if let Some(end) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = buffer[..end].to_vec();
            buffer.drain(..end + 4);
            return Some(head);
        }
        let mut chunk = [0u8; 4096];
        let n = tokio::time::timeout(Duration::from_secs(120), stream.read(&mut chunk))
            .await
            .ok()?
            .ok()?;
        if n == 0 || buffer.len() > 64 * 1024 {
            return None;
        }
        buffer.extend_from_slice(&chunk[..n]);
    }
}

fn response(status: &str, headers: &[(&str, String)], body: &[u8]) -> Vec<u8> {
    let mut out = format!("HTTP/1.1 {status}\r\n").into_bytes();
    for (name, value) in headers {
        out.extend_from_slice(format!("{name}: {value}\r\n").as_bytes());
    }
    out.extend_from_slice(format!("content-length: {}\r\n\r\n", body.len()).as_bytes());
    out.extend_from_slice(body);
    out
}

fn html(body: &str) -> Vec<u8> {
    response(
        "200 OK",
        &[("content-type", "text/html; charset=utf-8".into())],
        body.as_bytes(),
    )
}

async fn serve(mut stream: Tls, recorder: Recorder) -> std::io::Result<()> {
    let mut buffer = Vec::new();
    while let Some(head) = read_head(&mut stream, &mut buffer).await {
        let text = String::from_utf8_lossy(&head).to_string();
        let mut lines = text.split("\r\n");
        let request_line = lines.next().unwrap_or_default().to_owned();
        let mut parts = request_line.split(' ');
        let method = parts.next().unwrap_or_default().to_owned();
        let target = parts.next().unwrap_or_default().to_owned();
        let path = target.split('?').next().unwrap_or_default().to_owned();
        let headers: Vec<(String, String)> = lines
            .filter_map(|l| l.split_once(':'))
            .map(|(n, v)| (n.trim().to_ascii_lowercase(), v.trim().to_owned()))
            .collect();
        let hit = {
            let mut hits = recorder.hits.lock().unwrap();
            let count = hits.entry(path.clone()).or_default();
            *count += 1;
            *count
        };
        recorder.requests.fetch_add(1, Ordering::Relaxed);
        recorder
            .headers
            .lock()
            .unwrap()
            .insert(path.clone(), headers.clone());
        let header = |name: &str| {
            headers
                .iter()
                .find(|(n, _)| n == name)
                .map(|(_, v)| v.clone())
        };
        let port = header("host")
            .and_then(|h| h.rsplit_once(':').map(|(_, p)| format!(":{p}")))
            .unwrap_or_default();

        let bytes = match path.as_str() {
            // Outside vproxy's allowed prefix: only reachable directly (demo script).
            "/__hits" => {
                let hits = serde_json::to_vec(&*recorder.hits.lock().unwrap()).unwrap();
                response(
                    "200 OK",
                    &[("content-type", "application/json".into())],
                    &hits,
                )
            }
            "/pages/ok" | "/pages/other" => html(&format!("<html>{target} hit {hit}</html>")),
            "/pages/filing" => html(
                "<html><main><a id=\"get-pdf\" href=\"/pages/filing.pdf\">Download filing</a></main></html>",
            ),
            "/pages/filing.pdf" => response(
                "200 OK",
                &[
                    ("content-type", "application/pdf".into()),
                    ("content-disposition", "attachment; filename=\"filing.pdf\"".into()),
                    ("set-cookie", "session=origin-session-cookie".into()),
                ],
                FIXTURE_PDF,
            ),
            "/pages/load" => html(&format!("<html>{}</html>", "x".repeat(8 * 1024))),
            "/pages/head" if method == "HEAD" => {
                let mut out =
                    b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 1234\r\n\r\n"
                        .to_vec();
                stream.write_all(&out).await?;
                out.clear();
                continue;
            }
            "/pages/echo" => response(
                "200 OK",
                &[
                    ("content-type", "text/html".into()),
                    ("set-cookie", "session=server-issued; HttpOnly".into()),
                    ("x-echo-auth", header("authorization").unwrap_or_default()),
                    // Just the token, without the `Bearer ` prefix.
                    (
                        "x-echo-token",
                        header("authorization")
                            .and_then(|v| v.strip_prefix("Bearer ").map(str::to_owned))
                            .unwrap_or_default(),
                    ),
                ],
                b"<html>echo</html>",
            ),
            "/pages/redirect-ok" => response(
                "302 Found",
                &[("location", "/pages/ok?via=redirect".into())],
                b"",
            ),
            "/pages/redirect-cdn" => response(
                "301 Moved",
                &[(
                    "location",
                    format!("https://cdn.upstream.test{port}/pages/other"),
                )],
                b"",
            ),
            "/pages/redirect-evil" => response(
                "302 Found",
                &[("location", format!("https://evil.test{port}/pages/ok"))],
                b"",
            ),
            "/pages/redirect-downgrade" => response(
                "302 Found",
                &[("location", "http://upstream.test/pages/ok".into())],
                b"",
            ),
            "/pages/redirect-metadata" => response(
                "302 Found",
                &[(
                    "location",
                    "https://169.254.169.254/latest/meta-data/".into(),
                )],
                b"",
            ),
            "/pages/redirect-rebind" => response(
                "302 Found",
                &[(
                    "location",
                    format!("https://rebind.upstream.test{port}/pages/ok"),
                )],
                b"",
            ),
            "/pages/redirect-outside" => {
                response("302 Found", &[("location", "/admin/secret".into())], b"")
            }
            "/pages/loop" => response("302 Found", &[("location", "/pages/loop".into())], b""),
            "/pages/big" => {
                let body = vec![b'a'; BIG_BYTES];
                response("200 OK", &[("content-type", "text/html".into())], &body)
            }
            "/pages/big-chunked" => {
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ntransfer-encoding: chunked\r\n\r\n")
                    .await?;
                let chunk = vec![b'b'; 64 * 1024];
                for _ in 0..(BIG_BYTES / chunk.len() + 2) {
                    stream
                        .write_all(format!("{:x}\r\n", chunk.len()).as_bytes())
                        .await?;
                    if stream.write_all(&chunk).await.is_err()
                        || stream.write_all(b"\r\n").await.is_err()
                    {
                        return Ok(());
                    }
                }
                stream.write_all(b"0\r\n\r\n").await?;
                continue;
            }
            "/pages/chunked" => {
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ntransfer-encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n")
                    .await?;
                continue;
            }
            "/pages/gzip" => {
                // A real gzip member of "hello gzip"; vproxy must keep it encoded.
                let body = [
                    0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0xcb, 0x48, 0xcd,
                    0xc9, 0xc9, 0x57, 0x48, 0xaf, 0xca, 0x2c, 0x00, 0x00, 0x8b, 0x6e, 0x2e, 0x3a,
                    0x0a, 0x00, 0x00, 0x00,
                ];
                response(
                    "200 OK",
                    &[
                        ("content-type", "text/plain".into()),
                        ("content-encoding", "gzip".into()),
                    ],
                    &body,
                )
            }
            "/pages/image" => response(
                "200 OK",
                &[("content-type", "image/png".into())],
                b"\x89PNG",
            ),
            "/pages/missing" => response(
                "404 Not Found",
                &[("content-type", "text/html".into())],
                b"<html>gone</html>",
            ),
            "/pages/error" => response(
                "500 Internal Server Error",
                &[("content-type", "text/html".into())],
                b"oops",
            ),
            "/pages/throttle" if hit <= 2 => response(
                "429 Too Many Requests",
                &[
                    ("retry-after", "1".into()),
                    ("content-type", "text/plain".into()),
                ],
                b"slow down",
            ),
            "/pages/throttle" => html("<html>finally</html>"),
            "/pages/slow-header" => {
                tokio::time::sleep(Duration::from_secs(5)).await;
                html("<html>late</html>")
            }
            "/pages/stall" => {
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 100\r\n\r\npartial")
                    .await?;
                tokio::time::sleep(Duration::from_secs(10)).await;
                return Ok(());
            }
            "/pages/truncated" => {
                stream
                    .write_all(b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 1000\r\n\r\nonly-a-few-bytes")
                    .await?;
                stream.shutdown().await?;
                return Ok(());
            }
            "/pages/slow-body" => {
                stream
                    .write_all(
                        b"HTTP/1.1 200 OK\r\ncontent-type: text/html\r\ncontent-length: 40\r\n\r\n",
                    )
                    .await?;
                for _ in 0..4 {
                    tokio::time::sleep(Duration::from_millis(500)).await;
                    stream.write_all(b"0123456789").await?;
                }
                continue;
            }
            _ => response(
                "404 Not Found",
                &[("content-type", "text/plain".into())],
                b"no route",
            ),
        };
        let bytes = if method == "HEAD" {
            let end = bytes
                .windows(4)
                .position(|w| w == b"\r\n\r\n")
                .map_or(bytes.len(), |p| p + 4);
            bytes[..end].to_vec()
        } else {
            bytes
        };
        stream.write_all(&bytes).await?;
    }
    Ok(())
}
