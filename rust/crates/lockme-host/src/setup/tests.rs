//! Synthetic values only. Never call launch(), execute(), run(), paired
//! enumeration, CredUI, installation, registry access, or account lookups.
use super::*;
use sha2::{Digest, Sha256};

fn local_user() -> Identity {
    Identity {
        account: Account {
            sid: "S-1-5-21-111-222-333-1001".into(),
            kind: 2,
        },
        session: 7,
    }
}

fn device() -> Device {
    let addresses = vec![0x010203040506u64, 0x010203040507];
    Device {
        id: format!("{:X}", Sha256::digest(addresses[0].to_le_bytes())),
        name: "Synthetic Device".into(),
        classic: Some(addresses[0]),
        connected: None,
        addresses,
    }
}

fn args(cmd: Command) -> Vec<String> {
    Request::build(
        cmd,
        &local_user(),
        &device(),
        Policy::default(),
        "5C".repeat(16),
    )
    .unwrap()
    .arguments()
    .split_whitespace()
    .skip(1)
    .map(String::from)
    .collect()
}

#[test]
fn elevation_does_not_expose_identifiers_or_accept_unknown_parameters() {
    let mut args = args(Command::Enroll);
    let text = args.join(" ");
    for private in [
        local_user().account.sid,
        device().name,
        device().id,
        device().addresses[0].to_string(),
    ] {
        assert!(!text.contains(&private));
    }
    for (field, value) in [
        (0, "bogus"),
        (1, "not-a-nonce"),
        (2, "4"),
        (3, "-77"),
        (4, "0"),
        (5, "6"),
        (6, "8"),
        (7, "--other"),
        (8, "0"),
    ] {
        let mut bad = args.clone();
        bad[field] = value.into();
        assert!(Request::parse(&bad).is_err());
    }
    args.push("--extra".into());
    assert!(Request::parse(&args).is_err());
}

#[test]
fn account_session_exact_paired_set_and_rules_must_match() {
    let args = args(Command::Boot);
    let request = Request::parse(&args).unwrap();
    let user = local_user();
    assert!(request.select(&user, vec![device()]).is_ok());
    assert!(request.select(&user, vec![device(), device()]).is_err());
    assert!(request.select(&user, vec![]).is_err());
    let mut changed = device();
    changed.addresses[1] += 9;
    assert!(!request.matches(&user, Some(&changed)));
    let mut other = local_user();
    other.session = 42;
    assert!(!request.matches(&other, Some(&device())));
    other = local_user();
    other.account.sid.push('1');
    assert!(!request.matches(&other, Some(&device())));
    let mut args = args;
    args[3] = "-64".into();
    assert!(
        !Request::parse(&args)
            .unwrap()
            .matches(&user, Some(&device()))
    );
}

#[test]
fn cleanup_does_not_depend_on_the_phone_remaining_paired() {
    for cmd in [Command::Revoke, Command::BootRemove] {
        let request = Request::parse(&args(cmd)).unwrap();
        let mut user = local_user();
        assert!(request.matches(&user, None));
        user.account.sid.push('7');
        assert!(!request.matches(&user, None));
    }
}

#[test]
fn boot_target_only_contains_service_fields_and_hashed_endpoints() {
    let rules = Policy {
        hits: 1,
        ..Policy::default()
    };
    let mut d = device();
    let id = [0xaa; 16];
    let bytes = approval::target(&d, rules, &id).unwrap();
    let v: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(v.as_object().unwrap().len(), 3);
    assert_eq!(v["Enrollment"], "AA".repeat(16));
    assert_eq!(
        v["Rules"],
        serde_json::json!({"Hits":2,"LeaveSeconds":15,"Threshold":-65,
        "WeakThreshold":-80,"WindowSeconds":10,"UnlockSeconds":3})
    );
    assert_eq!(v["Ids"][0], d.id);
    assert_eq!(
        v["Ids"][1],
        format!("{:X}", Sha256::digest([7, 5, 4, 3, 2, 1, 0, 0]))
    );
    assert!(approval::target(&d, rules, &[0; 16]).is_err());
    d.addresses.push(d.addresses[0]);
    assert!(approval::target(&d, rules, &id).is_err());
    for addresses in [vec![], vec![0], vec![0xffff_ffff_ffff], vec![1; 9]] {
        d.addresses = addresses;
        assert!(approval::target(&d, rules, &id).is_err());
    }
}
