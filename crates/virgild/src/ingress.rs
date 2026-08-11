#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerIdentity {
    /// Identity established by the transport (for example, an mTLS URI SAN).
    pub authenticated_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IngressPolicy {
    /// Conspicuously insecure escape hatch for local open-TCP development only.
    InsecureDevelopmentOpenTcp,
    /// Production boundary: transport middleware must authenticate VGate.
    TrustedVgate { identity: String },
}

impl IngressPolicy {
    pub fn from_environment() -> anyhow::Result<Self> {
        match std::env::var("VIRGILD_INGRESS_MODE").as_deref() {
            Ok("insecure-development-open-tcp") => Ok(Self::InsecureDevelopmentOpenTcp),
            Ok("trusted-vgate") => Ok(Self::TrustedVgate {
                identity: std::env::var("VIRGILD_VGATE_IDENTITY").map_err(|_| {
                    anyhow::anyhow!("VIRGILD_VGATE_IDENTITY is required in trusted-vgate mode")
                })?,
            }),
            Ok(value) => anyhow::bail!("unknown VIRGILD_INGRESS_MODE `{value}`"),
            Err(_) => anyhow::bail!(
                "VIRGILD_INGRESS_MODE must be explicit; use `trusted-vgate` in production or `insecure-development-open-tcp` locally"
            ),
        }
    }

    pub fn authorize(&self, peer: &PeerIdentity) -> anyhow::Result<()> {
        match self {
            Self::InsecureDevelopmentOpenTcp => Ok(()),
            Self::TrustedVgate { identity }
                if peer.authenticated_name.as_deref() == Some(identity) =>
            {
                Ok(())
            }
            Self::TrustedVgate { .. } => {
                anyhow::bail!("control request was not authenticated as trusted vgate")
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn production_policy_only_accepts_authenticated_vgate() {
        let policy = IngressPolicy::TrustedVgate {
            identity: "spiffe://virgil/vgate".into(),
        };
        assert!(
            policy
                .authorize(&PeerIdentity {
                    authenticated_name: Some("spiffe://virgil/vgate".into())
                })
                .is_ok()
        );
        assert!(
            policy
                .authorize(&PeerIdentity {
                    authenticated_name: None
                })
                .is_err()
        );
        assert!(
            policy
                .authorize(&PeerIdentity {
                    authenticated_name: Some("spiffe://virgil/other".into())
                })
                .is_err()
        );
    }
}
