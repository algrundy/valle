fn main() -> Result<(), Box<dyn std::error::Error>> {
    // Generate from VAPI's canonical schema; do not copy contracts or link its
    // server/runtime dependencies into this adapter.
    let root = "../vapi/proto";
    let composer = "../vapi/proto/valle/v1/composer.proto";
    let facts = "../vapi/proto/valle/v1/facts.proto";
    tonic_prost_build::configure().compile_protos(&[composer, facts], &[root])?;
    println!("cargo:rerun-if-changed={composer}");
    println!("cargo:rerun-if-changed={facts}");
    Ok(())
}
