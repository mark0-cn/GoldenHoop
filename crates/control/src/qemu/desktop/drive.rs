//! A Windows data disk is identified by the registry and checked again by
//! the desktop node. Callers can supply only a validated relative path.
use super::*;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case", deny_unknown_fields)]
pub enum DriveOp {
    List {
        folder: String,
    },
    CreateFolder {
        path: String,
    },
    Rename {
        path: String,
        name: String,
        stamp: String,
    },
    Delete {
        path: String,
        stamp: String,
    },
    Download {
        path: String,
        stamp: String,
    },
}
impl DriveOp {
    pub fn valid(&self) -> bool {
        match self {
            Self::List { folder } => valid_folder(folder),
            Self::CreateFolder { path } => valid_path(path),
            Self::Rename { path, name, stamp } => {
                valid_path(path)
                    && valid_stamp(stamp)
                    && valid_leaf(name)
                    && valid_path(
                        &path
                            .rsplit_once('/')
                            .map_or_else(|| name.clone(), |(parent, _)| format!("{parent}/{name}")),
                    )
            }
            Self::Delete { path, stamp } | Self::Download { path, stamp } => {
                valid_path(path) && valid_stamp(stamp)
            }
        }
    }
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveEntry {
    pub name: String,
    pub directory: bool,
    pub bytes: u64,
    pub stamp: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DriveListing {
    pub drive: String,
    pub capacity: u64,
    pub free: u64,
    pub entries: Vec<DriveEntry>,
    pub omitted: u64,
}
pub fn valid_leaf(s: &str) -> bool {
    export_name(s)
        && !s.to_ascii_lowercase().starts_with(".gh-")
        && !matches!(
            s.to_ascii_lowercase().as_str(),
            "system volume information" | "$recycle.bin" | "recycler" | "recycled"
        )
}
pub fn valid_path(path: &str) -> bool {
    !path.is_empty() && path.encode_utf16().count() <= 230 && path.split('/').all(valid_leaf)
}
pub fn valid_folder(folder: &str) -> bool {
    folder.is_empty() || valid_path(folder)
}
pub fn valid_stamp(value: &str) -> bool {
    let mut parts = value.split('-');
    (0..3).all(|_| {
        parts.next().is_some_and(|part| {
            !part.is_empty()
                && part.bytes().all(|c| c.is_ascii_digit())
                && part.parse::<u64>().is_ok()
        })
    }) && parts.next().is_none()
}
pub fn valid_drive(drive: &str) -> bool {
    drive.len() == 2 && drive.ends_with(':') && drive.as_bytes()[0].is_ascii_uppercase()
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_relative_paths_and_matching_file_versions() {
        for good in [
            "测试/报告 (1).txt",
            "x y/50% & 100$.zip",
            "a/b/c",
            ".gitignore",
        ] {
            assert!(valid_path(good))
        }
        for bad in [
            "",
            "x/",
            "a//b",
            "a/../b",
            "a/./b",
            "/C:/",
            r"\path",
            "x:bad",
            "AUX.txt",
            "a/CoM¹.bat",
            " .",
            "Desktop.ini",
            ".GH-staging",
            "$RECYCLE.BIN/foo",
            "System Volume Information/x",
        ] {
            assert!(!valid_path(bad), "{bad}")
        }
        assert!(valid_stamp("123-456-0"));
        for bad in ["", "1-2", "1-2-3-4", "-1-2", "1-2-x"] {
            assert!(!valid_stamp(bad))
        }
        assert!(
            !DriveOp::Rename {
                path: "test/a.txt".into(),
                name: "../x".into(),
                stamp: "1-2-3".into()
            }
            .valid()
        );
        assert!(
            serde_json::from_value::<DriveOp>(
                serde_json::json!({"action":"list","folder":"","drive":"D:"})
            )
            .is_err()
        );
    }
}
