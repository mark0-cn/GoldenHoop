use super::*;
use goldenhoop_image_builder::Content;
use goldenhoop_runtime::volumes::ManagedVolumeSpec;
use std::{fs::OpenOptions, os::unix::fs::PermissionsExt};

fn intent() -> FormatIntent {
    let tool = Content {
        sha256: "a".repeat(64),
        size_bytes: 512,
    };
    FormatIntent {
        volume: ManagedVolumeRequest {
            installation: Uuid::new_v4(),
            volume: Uuid::new_v4(),
            generation: Uuid::new_v4(),
            creation: Uuid::new_v4(),
            spec: ManagedVolumeSpec {
                profile: "local-firecracker".into(),
                capacity_bytes: 4 * 1024 * 1024,
            },
        },
        image: format!("sha256:{}", "b".repeat(64)),
        runtime: BuilderRuntime::Runsc,
        inventory: VolumeFormatInventory {
            format: 1,
            builder_version: goldenhoop_image_builder::BUILDER_VERSION.into(),
            mke2fs: tool.clone(),
            e2fsck: tool.clone(),
            debugfs: tool,
        },
    }
}
fn fixture(formatter: bool) -> (FormatIntent, ContainerInspectResponse) {
    let intent = intent();
    let body = intent.container(formatter).unwrap();
    let mut config = serde_json::to_value(&body).unwrap();
    config.as_object_mut().unwrap().remove("HostConfig");
    if !formatter {
        config["Cmd"] = serde_json::Value::Null;
    }
    let mut host = serde_json::to_value(&body.host_config).unwrap();
    for mount in host["Mounts"].as_array_mut().unwrap() {
        if mount["ReadOnly"] == false {
            mount.as_object_mut().unwrap().remove("ReadOnly");
        }
    }
    let mounts=intent.mounts(formatter).into_iter().map(|m|serde_json::json!({"Type":"volume","Name":m.source,"Destination":m.target,"RW":m.read_only!=Some(true)})).collect::<Vec<_>>();
    let part = if formatter {
        Part::Formatter
    } else {
        Part::Seeder
    };
    let actual=serde_json::from_value(serde_json::json!({"Id":"c".repeat(64),"Image":intent.image,"Name":format!("/{}",intent.resource(part)),"RestartCount":0,"Config":config,"HostConfig":host,"Mounts":mounts})).unwrap();
    (intent, actual)
}
#[test]
fn complete_managed_volume_profile_identity_and_tools_bind_the_formatter() {
    let original = intent();
    let request = original.request().unwrap();
    assert_eq!(
        request.source_request_sha256,
        original.volume.fingerprint().unwrap()
    );
    assert_eq!(request.creation, original.volume.creation);
    let mut changed = original.clone();
    changed.volume.spec.profile = "other-native-profile".into();
    assert_ne!(
        request.fingerprint().unwrap(),
        changed.request().unwrap().fingerprint().unwrap()
    );
    changed = original.clone();
    changed.inventory.debugfs.sha256 = "d".repeat(64);
    assert_ne!(
        original.fingerprint().unwrap(),
        changed.fingerprint().unwrap()
    );
    changed = original.clone();
    changed.image = "builder:latest".into();
    assert!(changed.request().is_err());
    let mut json = serde_json::to_value(original).unwrap();
    json["host_path"] = "/etc".into();
    assert!(serde_json::from_value::<FormatIntent>(json).is_err());
}
#[test]
fn original_placement_accepts_only_moby_false_and_empty_command_defaults() {
    for formatter in [false, true] {
        let (intent, actual) = fixture(formatter);
        intent
            .validate_container(&actual, formatter, Some(&"c".repeat(64)))
            .unwrap();
        let mut bad = actual.clone();
        bad.config.as_mut().unwrap().cmd = Some(vec!["arbitrary".into()]);
        assert!(intent.validate_container(&bad, formatter, None).is_err());
        assert!(
            intent
                .validate_container(&actual, formatter, Some(&"e".repeat(64)))
                .is_err()
        );
        let mut bad = actual;
        bad.host_config
            .as_mut()
            .unwrap()
            .restart_policy
            .as_mut()
            .unwrap()
            .name = Some(RestartPolicyNameEnum::ALWAYS);
        assert!(intent.validate_container(&bad, formatter, None).is_err());
    }
}
#[test]
fn volume_formatter_refuses_ambient_host_authority_and_weaker_placement() {
    let (intent, actual) = fixture(true);
    for field in [
        "runtime",
        "input_requested",
        "input_observed",
        "privileged",
        "pid_namespace",
        "caps",
        "bind",
        "socket",
        "limits",
        "name",
        "owner",
    ] {
        let mut bad = actual.clone();
        match field {
            "runtime" => bad.host_config.as_mut().unwrap().runtime = Some("runc".into()),
            "input_requested" => {
                bad.host_config.as_mut().unwrap().mounts.as_mut().unwrap()[0].read_only = None
            }
            "input_observed" => bad.mounts.as_mut().unwrap()[0].rw = Some(true),
            "privileged" => bad.host_config.as_mut().unwrap().privileged = Some(true),
            "pid_namespace" => bad.host_config.as_mut().unwrap().pid_mode = Some("host".into()),
            "caps" => bad
                .host_config
                .as_mut()
                .unwrap()
                .cap_add
                .as_mut()
                .unwrap()
                .push("SYS_ADMIN".into()),
            "bind" => bad.host_config.as_mut().unwrap().binds = Some(vec!["/:/host".into()]),
            "socket" => {
                bad.host_config.as_mut().unwrap().volumes_from = Some(vec!["daemon".into()])
            }
            "limits" => bad.host_config.as_mut().unwrap().memory_swap = Some(-1),
            "name" => bad.name = Some("/replacement".into()),
            _ => {
                bad.config
                    .as_mut()
                    .unwrap()
                    .labels
                    .as_mut()
                    .unwrap()
                    .insert("dev.goldenhoop.creation".into(), Uuid::new_v4().to_string());
            }
        }
        assert!(
            intent.validate_container(&bad, true, None).is_err(),
            "{field}"
        );
    }
}
#[test]
fn original_output_requires_an_empty_private_root_inode_and_readwrite_descriptor() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    output::OutputIdentity::empty(file.as_file()).unwrap();
    let read_only = OpenOptions::new().read(true).open(file.path()).unwrap();
    assert!(output::OutputIdentity::empty(&read_only).is_err());
    drop(read_only);
    let directory = tempfile::tempdir().unwrap();
    let alias = directory.path().join("alias");
    std::fs::hard_link(file.path(), &alias).unwrap();
    assert!(output::OutputIdentity::empty(file.as_file()).is_err());
    std::fs::remove_file(alias).unwrap();
    file.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o644))
        .unwrap();
    assert!(output::OutputIdentity::empty(file.as_file()).is_err());
    file.as_file()
        .set_permissions(std::fs::Permissions::from_mode(0o600))
        .unwrap();
    file.as_file().set_len(1).unwrap();
    assert!(output::OutputIdentity::empty(file.as_file()).is_err());
}
#[test]
fn serialized_recovery_retains_original_actor_output_and_spent_dispatches() {
    if unsafe { libc::geteuid() } != 0 {
        return;
    }
    let file = tempfile::NamedTempFile::new().unwrap();
    let mut state =
        FormatState::reserve(intent(), "engine".into(), Uuid::new_v4(), file.as_file()).unwrap();
    assert!(state.require_original_actor_absent().is_err());
    state.require_original_actor().unwrap();
    assert!(state.ready_result().is_err());
    state.formatter_id = Some("c".repeat(64));
    state.start_dispatched = true;
    state.pending = Some(FormatEffect::StartFormatter);
    state.phase = FormatPhase::StartDispatched;
    let json = serde_json::to_value(&state).unwrap();
    let reopened: FormatState = serde_json::from_value(json.clone()).unwrap();
    reopened.same_operation(&state).unwrap();
    reopened
        .validate(&state.intent, &state.engine_id, state.host_boot_id)
        .unwrap();
    assert!(reopened.ready_result().is_err());
    for field in ["nonce", "output", "actor", "start_dispatched", "intent"] {
        let mut changed = json.clone();
        match field {
            "nonce" => changed[field] = serde_json::json!(Uuid::new_v4()),
            "output" => changed[field]["inode"] = serde_json::json!(123456789),
            "actor" => changed[field]["pid"] = serde_json::json!(1),
            "start_dispatched" => changed[field] = false.into(),
            _ => {
                changed[field]["volume"]["spec"]["capacity_bytes"] =
                    serde_json::json!(8 * 1024 * 1024)
            }
        }
        let changed: FormatState = serde_json::from_value(changed).unwrap();
        assert!(changed.same_operation(&state).is_err(), "{field}");
    }
    let mut falsely_closed = json;
    falsely_closed["phase"] = "collected".into();
    let falsely_closed: FormatState = serde_json::from_value(falsely_closed).unwrap();
    assert!(
        falsely_closed
            .validate(&state.intent, &state.engine_id, state.host_boot_id)
            .is_err()
    );
    assert!(falsely_closed.ready_result().is_err());
}
#[tokio::test]
async fn fixed_input_archive_contains_only_the_original_typed_request() {
    let request = intent().request().unwrap();
    let mut bytes = Vec::new();
    crate::transfer::volume_format_input(&mut bytes, &request)
        .await
        .unwrap();
    let mut archive = tar::Archive::new(std::io::Cursor::new(bytes));
    let mut entries = archive.entries().unwrap();
    let entry = entries.next().unwrap().unwrap();
    assert_eq!(
        entry.path().unwrap().as_ref(),
        std::path::Path::new("format-volume.json")
    );
    assert_eq!(entry.header().uid().unwrap(), 0);
    assert_eq!(entry.header().gid().unwrap(), 0);
    assert_eq!(entry.header().mode().unwrap(), 0o400);
    let observed: VolumeFormatRequest = serde_json::from_reader(entry).unwrap();
    assert_eq!(observed, request);
    assert!(entries.next().is_none());
}
