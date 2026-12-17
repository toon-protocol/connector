//! The client's Candid types held to the vendored interface
//! (`vendor/claim-store/claim-store.did`, ADR 0091): each type it encodes or
//! decodes is equal to the file's, and values written against the file's
//! types read back as the client's, and the other way round. The file is
//! parsed here, not copied, so a new vendored interface that changes a type
//! fails these tests.
//!
//! And the caller: the principal the connector calls as is the one an IC
//! agent derives for the same key's even-y secret, and the one a store
//! derives from the key's x alone.

use candid::types::subtype::{equal, Gamma};
use candid::types::{Type, TypeEnv};
use candid::{CandidType, Decode, Encode, IDLArgs, Principal};
use candid_parser::utils::CandidSource;
use connector_claim_store_ic::{
    caller_principal, CallerIdentity, Claim, ClaimRefusal, SaveReply, SavedClaim,
};
use connector_signer::IcCallerKey;
use ic_agent::identity::{Identity, Secp256k1Identity};
use k256::elliptic_curve::sec1::ToEncodedPoint;
use serde_bytes::ByteBuf;

const DID: &str = include_str!("../../../vendor/claim-store/claim-store.did");

fn interface() -> (TypeEnv, Type) {
    let (env, actor) = CandidSource::Text(DID)
        .load()
        .expect("the vendored .did parses");
    (env, actor.expect("the .did has a service"))
}

/// `method`'s argument and result types, as the file declares them.
fn method(name: &str) -> (TypeEnv, Vec<Type>, Vec<Type>) {
    let (env, actor) = interface();
    let function = env.get_method(&actor, name).expect("the method").clone();
    (env, function.args, function.rets)
}

fn assert_equal<T: CandidType>(env: &TypeEnv, theirs: &Type, what: &str) {
    equal(&mut Gamma::new(), env, &T::ty(), theirs)
        .unwrap_or_else(|error| panic!("{what} differs from the vendored .did: {error}"));
}

#[test]
fn the_service_has_the_two_methods_and_save_is_an_update() {
    let (env, actor) = interface();
    let save = env.get_method(&actor, "save_claim").expect("save_claim");
    assert!(save.modes.is_empty(), "save_claim is an update call");
    let claims = env.get_method(&actor, "claims").expect("claims");
    assert!(claims.is_query(), "claims is a query");
}

#[test]
fn every_type_the_client_uses_is_the_vendored_one() {
    let (env, args, rets) = method("save_claim");
    assert_eq!((args.len(), rets.len()), (1, 1));
    assert_equal::<Claim>(&env, &args[0], "save_claim's argument");
    assert_equal::<SaveReply>(&env, &rets[0], "save_claim's answer");

    let (env, args, rets) = method("claims");
    assert_eq!((args.len(), rets.len()), (0, 1));
    assert_equal::<Vec<SavedClaim>>(&env, &rets[0], "claims's answer");
}

/// A claim the client encodes is read by the file's `Claim` field for field
/// (printed in Candid's field-hash order); the amount is a `nat` above `u64`.
#[test]
fn a_claim_the_client_sends_reads_as_the_vendored_claim() {
    let (env, args, _) = method("save_claim");
    let claim = Claim {
        channel: "evm:0xabcd".to_string(),
        cumulative: u128::from(u64::MAX) + 1,
        claim: ByteBuf::from(vec![0x00, 0x7f, 0xff]),
    };
    let bytes = Encode!(&claim).expect("encodes");
    let read = IDLArgs::from_bytes_with_types(&bytes, &env, &args).expect("decodes as the .did's");
    assert_eq!(
        read.to_string(),
        r#"(
  record {
    claim = blob "\00\7f\ff";
    cumulative = 18_446_744_073_709_551_616 : nat;
    channel = "evm:0xabcd";
  },
)"#
    );
}

/// Answers written against the file's types read back as the client's.
#[test]
fn answers_the_store_sends_read_as_the_clients_types() {
    let (env, _, rets) = method("claims");
    let saved = candid_parser::parse_idl_args(
        r#"(vec { record { channel = "evm:0x01"; cumulative = 300 : nat; claim = blob "\01\02"; saved_at = 1_700_000_000_000_000_000 : nat64; vm = 3 : nat64 } })"#,
    )
    .expect("parses")
    .to_bytes_with_types(&env, &rets)
    .expect("encodes as the .did's");
    assert_eq!(
        Decode!(&saved, Vec<SavedClaim>).expect("decodes"),
        vec![SavedClaim {
            channel: "evm:0x01".to_string(),
            cumulative: 300,
            claim: ByteBuf::from(vec![0x01, 0x02]),
            saved_at: 1_700_000_000_000_000_000,
            vm: 3,
        }]
    );

    let (env, _, rets) = method("save_claim");
    for (text, expected) in [
        ("(variant { Ok })", Ok(())),
        (
            "(variant { Err = variant { NotTrusted } })",
            Err(ClaimRefusal::NotTrusted),
        ),
        (
            "(variant { Err = variant { NotHigher = record { held = 250 : nat } } })",
            Err(ClaimRefusal::NotHigher { held: 250 }),
        ),
        (
            "(variant { Err = variant { TooLarge } })",
            Err(ClaimRefusal::TooLarge),
        ),
        (
            "(variant { Err = variant { TooMany } })",
            Err(ClaimRefusal::TooMany),
        ),
    ] {
        let bytes = candid_parser::parse_idl_args(text)
            .expect("parses")
            .to_bytes_with_types(&env, &rets)
            .expect("encodes as the .did's");
        assert_eq!(
            Decode!(&bytes, SaveReply).expect("decodes"),
            expected,
            "{text}"
        );
    }
}

/// The SPKI DER prefix of a secp256k1 key with an uncompressed point.
const SPKI_PREFIX: [u8; 23] = [
    0x30, 0x56, 0x30, 0x10, 0x06, 0x07, 0x2a, 0x86, 0x48, 0xce, 0x3d, 0x02, 0x01, 0x06, 0x05, 0x2b,
    0x81, 0x04, 0x00, 0x0a, 0x03, 0x42, 0x00,
];

/// The principal a store derives from a machine key's x alone: the point
/// with that x and even y, as an uncompressed SPKI.
fn principal_from_x(x: [u8; 32]) -> Principal {
    let mut sec1 = vec![0x02];
    sec1.extend(x);
    let point = k256::PublicKey::from_sec1_bytes(&sec1).expect("a point");
    let mut der = SPKI_PREFIX.to_vec();
    der.extend_from_slice(point.to_encoded_point(false).as_bytes());
    Principal::self_authenticating(der)
}

/// For a secret of either parity, the connector calls as the principal the
/// store derives from the key's x, which is also the one ic-agent's own
/// secp256k1 identity has for the even-y secret.
#[test]
fn the_connector_calls_as_the_principal_of_its_keys_x() {
    let mut parities = std::collections::BTreeSet::new();
    for byte in 1u8..=8 {
        let secret = [byte; 32];
        let key = k256::SecretKey::from_slice(&secret).expect("a scalar");
        let odd = key.public_key().to_encoded_point(true).as_bytes()[0] == 0x03;
        parities.insert(odd);
        let even_secret = if odd {
            k256::SecretKey::from(
                k256::NonZeroScalar::new(-*key.to_nonzero_scalar()).expect("non-zero"),
            )
        } else {
            key
        };

        let caller = IcCallerKey::from_secret_bytes(secret).expect("a key");
        let principal = caller_principal(&caller);
        assert_eq!(principal, principal_from_x(caller.x_only()));
        assert_eq!(
            Ok(principal),
            Secp256k1Identity::from_private_key(even_secret).sender()
        );
        assert_eq!(CallerIdentity(caller).sender(), Ok(principal));
    }
    assert_eq!(parities.len(), 2, "both parities were exercised");
}

/// A request the identity signs verifies the way the IC checks it: ECDSA
/// over SHA-256 of the signable bytes, under the DER key it sends.
#[test]
fn the_identity_signs_what_the_ic_verifies() {
    use k256::ecdsa::signature::Verifier as _;
    let identity = CallerIdentity(IcCallerKey::from_secret_bytes([0x03; 32]).expect("a key"));
    let signature = identity.sign_arbitrary(b"request id").expect("signs");
    let public_key = signature.public_key.expect("the DER key");
    let verifying = k256::ecdsa::VerifyingKey::from_sec1_bytes(&public_key[23..]).expect("a point");
    let ecdsa = k256::ecdsa::Signature::from_slice(&signature.signature.expect("a signature"))
        .expect("r || s");
    verifying.verify(b"request id", &ecdsa).expect("verifies");
}
