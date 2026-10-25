//! Local HTTPS origin for the page-capture demo (`scripts/e2e.sh`).
//! Serves the same routes as the integration tests, signed by a throwaway CA.
//!
//! cargo run -p vproxy --example origin -- 127.0.0.1:8443 /tmp/demo/origin-ca.pem
#[path = "../tests/support/upstream.rs"]
mod upstream;

#[tokio::main]
async fn main() {
    let mut args = std::env::args().skip(1);
    let bind = args.next().unwrap_or_else(|| "127.0.0.1:8443".into());
    let ca_path = args.next().expect("usage: origin BIND CA_PEM_PATH");
    let origin = upstream::start_on(&bind, &[upstream::HOST, "cdn.upstream.test"]).await;
    std::fs::write(&ca_path, &origin.ca_pem).expect("write CA");
    eprintln!(
        "origin listening on {} (names {} / cdn.upstream.test); CA at {ca_path}",
        origin.addr,
        upstream::HOST
    );
    tokio::signal::ctrl_c().await.ok();
}
