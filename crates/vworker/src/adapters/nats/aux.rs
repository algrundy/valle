pub fn validate_exact_subject(subject: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!subject.is_empty(), "NATS subject is empty");
    anyhow::ensure!(
        subject
            .split('.')
            .all(|part| !part.is_empty() && part != "*" && part != ">"),
        "NATS subject must be exact"
    );
    Ok(())
}

pub fn validate_object_prefix(prefix: &str) -> anyhow::Result<()> {
    anyhow::ensure!(!prefix.starts_with('/'), "output prefix must be relative");
    anyhow::ensure!(
        !prefix
            .split('/')
            .any(|part| matches!(part, "" | "." | "..")),
        "output prefix contains an unsafe path segment"
    );
    Ok(())
}
