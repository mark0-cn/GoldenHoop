//! Local inspection never authenticates or transmits disk bytes. Upload,
//! verification and publication require separate intentional actions.
use super::*;
use goldenhoop_client::qemu::{Bus, Firmware, Format, Guest, Import, MAX_DISK, PART, Phase};
use sha2::{Digest, Sha256};
use std::{
    fs::File,
    io::{Seek, SeekFrom},
    path::Path,
};

#[derive(Subcommand)]
pub(super) enum Action {
    /// Read a local disk header and SHA-256 only. No API calls or upload.
    Inspect {
        file: PathBuf,
    },
    /// Print a minimal namespace, ServiceAccount and RBAC plan. No cluster calls.
    Plan {
        #[arg(long)]
        installation: Uuid,
        #[arg(long, default_value = "goldenhoop-qemu")]
        namespace: String,
    },
    List,
    Status {
        id: Uuid,
    },
    /// Start a new upload, or resume with the original UUID and options.
    /// Publishes nothing. The operator must review the trial result first.
    Import {
        file: PathBuf,
        #[arg(long)]
        name: String,
        /// Release label such as v4.0.1. Repeat it unchanged when resuming.
        #[arg(long)]
        image_version: Option<String>,
        #[arg(long,value_parser=["linux","windows"])]
        os: String,
        #[arg(long,value_parser=["bios","uefi"])]
        firmware: String,
        #[arg(long,value_parser=["sata","virtio"],default_value="sata")]
        bus: String,
        #[arg(long)]
        managed: bool,
        #[arg(long)]
        id: Option<Uuid>,
    },
    /// Fill an existing disk's missing release label once, without publishing.
    LabelVersion {
        id: Uuid,
        #[arg(long)]
        sha256: String,
        #[arg(long)]
        image_version: String,
    },
    Verify {
        id: Uuid,
    },
    Publish {
        id: Uuid,
        #[arg(long)]
        sha256: String,
    },
    Retire {
        id: Uuid,
        #[arg(long)]
        sha256: String,
    },
    Cancel {
        id: Uuid,
        #[arg(long)]
        confirm: Uuid,
    },
}
fn disk(file: &Path, limits: Option<&serde_json::Value>) -> CliResult<(File, Import, u64)> {
    if !file.symlink_metadata()?.is_file() {
        return Err("Select one regular disk image".into());
    }
    let mut reader = File::open(file)?;
    let len = reader.metadata()?.len();
    let mut h = [0u8; 512];
    reader.read_exact(&mut h)?;
    let format = if h.starts_with(b"QFI\xfb") {
        Format::Qcow2
    } else {
        Format::Raw
    };
    if format == Format::Raw
        && file
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case("qcow2"))
    {
        return Err("File does not contain a qcow2 header".into());
    }
    let mut spec = Import {
        name: "disk".into(),
        format,
        os: Guest::Linux,
        firmware: Firmware::Bios,
        bus: Bus::Sata,
        bytes: len,
        managed: false,
        sha256: None,
    };
    let capacity = spec.capacity(&h, MAX_DISK)?;
    if let Some(limits) = limits {
        let maximum = limits["max_bytes"]
            .as_u64()
            .ok_or("Missing QEMU upload limit")?;
        let expanded = limits["max_disk_bytes"].as_u64().unwrap_or(maximum);
        if spec.bytes > maximum {
            return Err(format!(
                "File size {} bytes exceeds upload limit {maximum} bytes",
                spec.bytes
            )
            .into());
        }
        if capacity > expanded {
            return Err(format!(
                "Virtual disk capacity {capacity} bytes exceeds limit {expanded} bytes"
            )
            .into());
        }
    }
    reader.seek(SeekFrom::Start(0))?;
    let mut hash = Sha256::new();
    let mut data = vec![0u8; PART];
    loop {
        let n = reader.read(&mut data)?;
        if n == 0 {
            break;
        }
        hash.update(&data[..n]);
    }
    spec.sha256 = Some(format!("{:x}", hash.finalize()));
    reader.seek(SeekFrom::Start(0))?;
    Ok((reader, spec, capacity))
}
pub(super) fn inspect(file: &Path) -> CliResult<u8> {
    let (_, spec, capacity) = disk(file, None)?;
    print_json(
        &serde_json::json!({"format":spec.format,"bytes":spec.bytes,"virtual_bytes":capacity,"sha256":spec.sha256,"uploaded":false,"boot_verified":false}),
    )?;
    Ok(0)
}
pub(super) async fn run(c: &Client, action: Action) -> CliResult<u8> {
    match action {
        Action::Inspect { file } => return inspect(&file),
        Action::Plan {
            installation,
            namespace,
        } => return plan(installation, &namespace),
        Action::List => print_json(&c.qemu_images().await?)?,
        Action::Status { id } => print_json(&c.qemu_image(id).await?)?,
        Action::LabelVersion {
            id,
            sha256,
            image_version,
        } => print_json(&c.qemu_label_version(id, &sha256, &image_version).await?)?,
        Action::Import {
            file,
            name,
            image_version,
            os,
            firmware,
            bus,
            managed,
            id,
        } => {
            let limits = c.qemu_images().await?;
            if image_version
                .as_deref()
                .is_some_and(|label| !goldenhoop_client::qemu::valid_image_version(label))
            {
                return Err("Use an image version such as v4.0.1".into());
            }
            let (mut reader, mut spec, _) = disk(&file, Some(&limits))?;
            spec.name = name;
            spec.managed = managed;
            spec.os = if os == "windows" {
                Guest::Windows
            } else {
                Guest::Linux
            };
            spec.firmware = if firmware == "uefi" {
                Firmware::Uefi
            } else {
                Firmware::Bios
            };
            spec.bus = if bus == "virtio" {
                Bus::Virtio
            } else {
                Bus::Sata
            };
            let id = id.unwrap_or_else(Uuid::new_v4);
            eprintln!("Import {id}. To resume use the same input and --id {id}");
            let mut current = c
                .qemu_begin_versioned(id, &spec, image_version.as_deref())
                .await?;
            if current.phase == Phase::Uploading {
                let mut buf = vec![0; PART];
                reader.seek(SeekFrom::Start(current.received))?;
                while current.received < spec.bytes {
                    let offset = current.received;
                    let n = (spec.bytes - offset).min(PART as u64) as usize;
                    reader.read_exact(&mut buf[..n])?;
                    current = c.qemu_part(id, offset / PART as u64, &buf[..n]).await?;
                    if current.received != offset + n as u64 {
                        return Err("Concurrent upload. Reconcile the same UUID".into());
                    }
                    eprintln!("{} / {} bytes verified", current.received, spec.bytes);
                }
                current = c.qemu_verify(id).await?;
            }
            print_json(&current)?;
        }
        Action::Verify { id } => print_json(&c.qemu_verify(id).await?)?,
        Action::Publish { id, sha256 } => print_json(&c.qemu_publish(id, &sha256, false).await?)?,
        Action::Retire { id, sha256 } => print_json(&c.qemu_publish(id, &sha256, true).await?)?,
        Action::Cancel { id, confirm } => {
            if id != confirm {
                return Err("Confirm the exact pending import ID".into());
            }
            c.qemu_cancel(id).await?;
            print_json(&serde_json::json!({"cancelled":id}))?
        }
    }
    Ok(0)
}

pub(super) fn plan(installation: Uuid, ns: &str) -> CliResult<u8> {
    print_json(&access(installation, ns)?)?;
    Ok(0)
}
fn access(installation: Uuid, ns: &str) -> CliResult<serde_json::Value> {
    use serde_json::json;
    if installation.is_nil()
        || ns.len() > 63
        || !ns.starts_with("goldenhoop-")
        || ns.ends_with('-')
        || !ns
            .bytes()
            .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        || matches!(ns, "goldenhoop-data" | "goldenhoop-desktops")
    {
        return Err("Use the installation UUID and a dedicated goldenhoop- namespace".into());
    }
    let owner = json!({"goldenhoop.io/installation":installation,"app.kubernetes.io/managed-by":"goldenhoop"});
    let name = "goldenhoop-qemu";
    let instance = format!("gh-qemu-{}-{}", installation.simple(), &ns[11..]);
    let service = json!({"kind":"ServiceAccount","name":name,"namespace":ns});
    let role = "rbac.authorization.k8s.io";
    let permissions = "rbac.authorization.k8s.io/v1";
    let meta = json!({"name":name,"namespace":ns,"labels":owner});
    let cluster = json!({"name":instance,"labels":owner});
    Ok(json!({"apiVersion":"v1","kind":"List","items":[
        {"apiVersion":"v1","kind":"Namespace","metadata":{"name":ns,"labels":owner}},
        {"apiVersion":"v1","kind":"ServiceAccount","metadata":meta,"automountServiceAccountToken":false},
        {"apiVersion":permissions,"kind":"Role","metadata":meta,"rules":[
          {"apiGroups":["kubevirt.io"],"resources":["virtualmachineinstances"],"verbs":["get","list","create","delete"]},
          {"apiGroups":["subresources.kubevirt.io"],"resources":["virtualmachineinstances/vnc","virtualmachineinstances/console"],"verbs":["get"]},
          {"apiGroups":["subresources.kubevirt.io"],"resources":["virtualmachineinstances/softreboot"],"verbs":["update"]},
          {"apiGroups":["cdi.kubevirt.io"],"resources":["datavolumes"],"verbs":["get","list","create","delete"]},
          {"apiGroups":["upload.cdi.kubevirt.io"],"resources":["uploadtokenrequests"],"verbs":["create"]},
          {"apiGroups":[""],"resources":["pods"],"verbs":["list"]},
          {"apiGroups":[""],"resources":["persistentvolumeclaims"],"verbs":["get","create","delete"]}
        ]},
        {"apiVersion":permissions,"kind":"RoleBinding","metadata":meta,"subjects":[service],
         "roleRef":{"apiGroup":role,"kind":"Role","name":name}},
        {"apiVersion":permissions,"kind":"ClusterRole","metadata":cluster,"rules":[
          {"apiGroups":[""],"resources":["namespaces"],"verbs":["get"],"resourceNames":[ns]},
          {"apiGroups":[""],"resources":["nodes"],"verbs":["list"]}]},
        {"apiVersion":permissions,"kind":"ClusterRoleBinding","metadata":cluster,"subjects":[service],
         "roleRef":{"apiGroup":role,"kind":"ClusterRole","name":instance}}
    ]}))
}
#[test]
fn plan_is_dedicated_and_has_no_disks() {
    let id = Uuid::new_v4();
    assert!(access(id, "default").is_err());
    let manifest = access(id, "goldenhoop-qemu").unwrap();
    let items = manifest["items"].as_array().unwrap();
    assert_eq!(items.len(), 6);
    assert_eq!(
        items[0]["metadata"]["labels"]["goldenhoop.io/installation"],
        id.to_string()
    );
    assert_eq!(items[1]["automountServiceAccountToken"], false);
    for rule in items[4]["rules"].as_array().unwrap() {
        assert!(
            rule["verbs"]
                .as_array()
                .unwrap()
                .iter()
                .all(|v| v == "list" || v == "get")
        );
    }
    assert!(!items.iter().any(|v| matches!(
        v["kind"].as_str(),
        Some("Secret" | "PersistentVolumeClaim" | "DataVolume" | "VirtualMachineInstance")
    )));
}
