use valled::transport::ingress::{IngressPolicy, PeerIdentity};

#[test]
fn production_policy_only_accepts_authenticated_vgate() {
    let policy = IngressPolicy::TrustedVgate {
        identity: "spiffe://valle/vgate".into(),
    };
    assert!(
        policy
            .authorize(&PeerIdentity {
                authenticated_name: Some("spiffe://valle/vgate".into())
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
                authenticated_name: Some("spiffe://valle/other".into())
            })
            .is_err()
    );
}
