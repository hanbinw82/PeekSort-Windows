use crate::models::PersistedSettings;
use crate::platform;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

static SETTINGS_WRITE_LOCK: OnceLock<Mutex<()>> = OnceLock::new();

fn settings_file_path() -> PathBuf {
    platform::app_data_dir().join("settings.v2.json")
}

pub fn load_settings() -> PersistedSettings {
    let path = settings_file_path();
    let loaded = std::fs::read_to_string(&path)
        .ok()
        .and_then(|s| serde_json::from_str::<PersistedSettings>(&s).ok())
        .unwrap_or_default();
    sanitize_settings(loaded)
}

fn sanitize_settings(mut s: PersistedSettings) -> PersistedSettings {
    let defaults = PersistedSettings::default();
    if !s.left_sidebar_width.is_finite() {
        s.left_sidebar_width = defaults.left_sidebar_width;
    } else {
        s.left_sidebar_width = s.left_sidebar_width.clamp(180.0, 520.0);
    }
    if !s.right_list_width.is_finite() {
        s.right_list_width = defaults.right_list_width;
    } else {
        s.right_list_width = s.right_list_width.clamp(220.0, 640.0);
    }
    s.dormant_threshold_days = s.dormant_threshold_days.clamp(1, 3650);
    if !matches!(s.appearance_mode.as_str(), "light" | "system" | "dark") {
        s.appearance_mode = defaults.appearance_mode;
    }
    for (k, v) in defaults.key_bindings.map {
        s.key_bindings
            .map
            .entry(k)
            .and_modify(|existing| {
                if existing.trim().is_empty() {
                    *existing = v.clone();
                }
            })
            .or_insert(v);
    }
    s
}

pub fn save_settings(settings: &PersistedSettings) -> Result<(), String> {
    let lock = SETTINGS_WRITE_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    let path = settings_file_path();
    let dir = path.parent().unwrap_or_else(|| std::path::Path::new("."));
    let tmp = dir.join(format!(
        "settings.v2.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let json = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Failed serializing settings: {e}"))?;
    {
        let mut f = std::fs::File::create(&tmp)
            .map_err(|e| format!("Failed creating temp settings: {e}"))?;
        if let Err(e) = f.write_all(json.as_bytes()).and_then(|_| f.sync_all()) {
            drop(f);
            let _ = std::fs::remove_file(&tmp);
            return Err(format!("Failed writing temp settings: {e}"));
        }
    }
    if let Err(e) = atomic_replace_file(&tmp, &path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

#[cfg(windows)]
fn atomic_replace_file(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::{
        MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
    };
    let src_w: Vec<u16> = platform::to_windows_fs_path(src)
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let dst_w: Vec<u16> = platform::to_windows_fs_path(dst)
        .to_string_lossy()
        .encode_utf16()
        .chain(std::iter::once(0))
        .collect();
    let mut last_err = String::new();
    for attempt in 0..3 {
        let res = unsafe {
            MoveFileExW(
                PCWSTR(src_w.as_ptr()),
                PCWSTR(dst_w.as_ptr()),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        match res {
            Ok(()) => return Ok(()),
            Err(e) => {
                last_err = format!("Failed committing settings: {e}");
                if attempt < 2 {
                    std::thread::sleep(std::time::Duration::from_millis(25));
                }
            }
        }
    }
    Err(last_err)
}

#[cfg(not(windows))]
fn atomic_replace_file(src: &std::path::Path, dst: &std::path::Path) -> Result<(), String> {
    std::fs::rename(src, dst).map_err(|e| format!("Failed committing settings: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_deserialize_supports_missing_fields_via_defaults() {
        let partial = r#"{"appearanceMode":"dark","languageCode":"ja"}"#;
        let parsed: PersistedSettings = serde_json::from_str(partial).unwrap();
        assert_eq!(parsed.appearance_mode, "dark");
        assert_eq!(parsed.language_code, "ja");
        assert_eq!(parsed.left_sidebar_width, 276.0);
        assert_eq!(parsed.right_list_width, 340.0);
        assert!(parsed.warn_before_trashing_cloud_files);
    }

    #[test]
    fn atomic_replace_overwrites_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let dst = dir.path().join("settings.v2.json");
        let tmp = dir.path().join("settings.v2.json.tmp");
        std::fs::write(&dst, b"old").unwrap();
        std::fs::write(&tmp, b"new").unwrap();
        atomic_replace_file(&tmp, &dst).unwrap();
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "new");
        assert!(!tmp.exists());
    }

    #[test]
    fn sanitize_clamps_extreme_values_and_restores_missing_keybindings() {
        let mut s = PersistedSettings::default();
        s.left_sidebar_width = f64::NAN;
        s.right_list_width = 9999.0;
        s.dormant_threshold_days = 0;
        s.appearance_mode = "broken".into();
        s.key_bindings.map.remove("trashCurrent");
        s.key_bindings.map.insert("undoAtomic".into(), " ".into());

        let clean = sanitize_settings(s);
        assert_eq!(clean.left_sidebar_width, 276.0);
        assert_eq!(clean.right_list_width, 640.0);
        assert_eq!(clean.dormant_threshold_days, 1);
        assert_eq!(clean.appearance_mode, "light");
        assert_eq!(
            clean.key_bindings.map.get("trashCurrent").map(String::as_str),
            Some("d")
        );
        assert_eq!(
            clean.key_bindings.map.get("undoAtomic").map(String::as_str),
            Some("z")
        );
    }
}
