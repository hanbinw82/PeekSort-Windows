pub mod preview_handler;
pub mod worker_sandbox;

use crate::models::{
    CloudSyncStatus, DetectedCloudDrive, DetectedIMApp, DirectoryEntry, EnvironmentSnapshot,
    HotSpotPreset, QuickLocation,
};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

static TAG_STORE: OnceLock<Mutex<HashMap<String, Vec<String>>>> = OnceLock::new();
static TAG_PERSIST_LOCK: OnceLock<Mutex<()>> = OnceLock::new();
static CLOUD_DRIVE_CACHE: OnceLock<Mutex<Option<(Instant, Vec<DetectedCloudDrive>)>>> =
    OnceLock::new();
const CLOUD_CACHE_TTL: Duration = Duration::from_secs(30);

/// Prepare a path for Win32 filesystem APIs (`CreateFileW`, `MoveFileExW`, `std::fs::*`).
/// On Windows, normalizes `/` to `\` and prepends `\\?\` (or `\\?\UNC\`) for paths >= 248 chars
/// so long paths never fail even when the system `LongPathsEnabled` registry policy is 0.
pub fn to_windows_fs_path(path: &Path) -> PathBuf {
    #[cfg(windows)]
    {
        to_extended_windows_path_impl(&path.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        path.to_path_buf()
    }
}

#[cfg(any(windows, test))]
pub(crate) fn to_extended_windows_path_impl(raw: &str) -> PathBuf {
    let norm = raw.replace('/', "\\");
    if norm.starts_with("\\\\?\\") || norm.starts_with("\\\\.\\") || norm.len() < 248 {
        return PathBuf::from(norm);
    }
    if let Some(unc) = norm.strip_prefix("\\\\") {
        PathBuf::from(format!("\\\\?\\UNC\\{unc}"))
    } else if norm.as_bytes().get(1) == Some(&b':')
        && norm.as_bytes().first().map(|b| b.is_ascii_alphabetic()).unwrap_or(false)
    {
        PathBuf::from(format!("\\\\?\\{norm}"))
    } else {
        PathBuf::from(norm)
    }
}

/// Prepare a path string for Windows Shell APIs (`SHCreateItemFromParsingName`, `ShellExecuteW`,
/// `explorer.exe /select,`, `CF_HDROP`) which expect backslashes and reject `\\?\` on short paths.
pub fn to_windows_shell_path_str(path: &Path) -> String {
    normalize_shell_path_impl(&path.to_string_lossy())
}

pub(crate) fn normalize_shell_path_impl(raw: &str) -> String {
    let norm = raw.replace('/', "\\");
    if let Some(unc) = norm.strip_prefix("\\\\?\\UNC\\") {
        let stripped = format!("\\\\{unc}");
        if stripped.len() < 260 {
            return stripped;
        }
    } else if let Some(rest) = norm.strip_prefix("\\\\?\\") {
        if rest.len() < 260 {
            return rest.to_string();
        }
    }
    norm
}

/// Returns `true` on Windows if `path` is an NTFS directory junction (`IO_REPARSE_TAG_MOUNT_POINT`)
/// or NTFS symlink (`IO_REPARSE_TAG_SYMLINK`), while returning `false` for OneDrive/iCloud Cloud
/// Filter reparse points (`IO_REPARSE_TAG_CLOUD*`) so cloud folders remain scannable.
pub fn is_windows_reparse_junction_or_symlink(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{FindClose, FindFirstFileW, WIN32_FIND_DATAW};
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0000_0400;
        const IO_REPARSE_TAG_MOUNT_POINT: u32 = 0xA000_0003;
        const IO_REPARSE_TAG_SYMLINK: u32 = 0xA000_000C;

        let fs_path = to_windows_fs_path(path);
        let Ok(meta) = std::fs::symlink_metadata(&fs_path) else {
            return false;
        };
        if (meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT) == 0 {
            return false;
        }
        let raw_trimmed = fs_path
            .to_string_lossy()
            .trim_end_matches(['\\', '/'])
            .to_string();
        if raw_trimmed.is_empty() {
            return false;
        }
        let wide: Vec<u16> = raw_trimmed
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut find_data = WIN32_FIND_DATAW::default();
        unsafe {
            if let Ok(handle) = FindFirstFileW(PCWSTR(wide.as_ptr()), &mut find_data) {
                let _ = FindClose(handle);
                let tag = find_data.dwReserved0;
                return tag == IO_REPARSE_TAG_MOUNT_POINT || tag == IO_REPARSE_TAG_SYMLINK;
            }
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

/// Fast check for Windows CloudOnly placeholder attributes without triggering cloud hydration.
pub fn is_cloud_only_placeholder(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        let fs_path = to_windows_fs_path(path);
        if let Ok(meta) = std::fs::symlink_metadata(&fs_path) {
            let attrs = meta.file_attributes();
            return (attrs
                & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                    | FILE_ATTRIBUTE_RECALL_ON_OPEN
                    | FILE_ATTRIBUTE_OFFLINE))
                != 0;
        }
        false
    }
    #[cfg(not(windows))]
    {
        let _ = path;
        false
    }
}

pub fn app_data_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(local) = std::env::var("LOCALAPPDATA") {
            let p = PathBuf::from(local).join("PeekSort");
            let _ = std::fs::create_dir_all(&p);
            return p;
        }
    }
    let home = home_dir();
    let p = home.join(".peeksort-windows");
    let _ = std::fs::create_dir_all(&p);
    p
}

pub fn home_dir() -> PathBuf {
    #[cfg(windows)]
    {
        if let Ok(up) = std::env::var("USERPROFILE") {
            return PathBuf::from(up);
        }
    }
    if let Ok(h) = std::env::var("HOME") {
        return PathBuf::from(h);
    }
    PathBuf::from(".")
}

pub fn current_platform_name() -> &'static str {
    #[cfg(windows)]
    {
        "windows"
    }
    #[cfg(target_os = "macos")]
    {
        "macos"
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        "linux"
    }
}

/// Detect physical keyboard layout kind ("ansiQWERTY" | "jis" | "isoQWERTZ" | "isoAZERTY").
pub fn detect_keyboard_layout() -> String {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyboardLayoutNameW;
        // KL_NAMELENGTH == 9 (8 hex chars + NUL terminator)
        let mut buf = [0u16; 9];
        unsafe {
            if GetKeyboardLayoutNameW(&mut buf).is_ok() {
                let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                let klid = String::from_utf16_lossy(&buf[..end]).to_ascii_lowercase();
                // KLID last 4 hex digits identify primary language / layout
                let suffix = klid.get(klid.len().saturating_sub(4)..).unwrap_or(klid.as_str());
                if suffix == "0411" {
                    return "jis".into();
                }
                if matches!(suffix, "0407" | "0807" | "0c07" | "1007" | "1407") {
                    return "isoQWERTZ".into();
                }
                if matches!(suffix, "040c" | "080c" | "140c") {
                    return "isoAZERTY".into();
                }
            }
        }
    }
    "ansiQWERTY".into()
}

/// Resolve Windows Known Folders via SHGetKnownFolderPath (supports OneDrive Known Folder Move & relocated D:\Downloads).
#[cfg(windows)]
fn resolve_known_folder(folder_id: &windows::core::GUID, fallback: PathBuf) -> PathBuf {
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{SHGetKnownFolderPath, KF_FLAG_DEFAULT};
    unsafe {
        if let Ok(pwstr) = SHGetKnownFolderPath(folder_id, KF_FLAG_DEFAULT, None) {
            let s = pwstr.to_string().ok();
            CoTaskMemFree(Some(pwstr.0 as *const _));
            if let Some(path_str) = s {
                if !path_str.is_empty() {
                    return PathBuf::from(path_str);
                }
            }
        }
    }
    fallback
}

fn known_user_folders(home: &Path) -> (PathBuf, PathBuf, PathBuf, PathBuf, PathBuf, PathBuf) {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Documents, FOLDERID_Downloads, FOLDERID_Music,
            FOLDERID_Pictures, FOLDERID_Videos,
        };
        let downloads = resolve_known_folder(&FOLDERID_Downloads, home.join("Downloads"));
        let desktop = resolve_known_folder(&FOLDERID_Desktop, home.join("Desktop"));
        let documents = resolve_known_folder(&FOLDERID_Documents, home.join("Documents"));
        let pictures = resolve_known_folder(&FOLDERID_Pictures, home.join("Pictures"));
        let videos = resolve_known_folder(&FOLDERID_Videos, home.join("Videos"));
        let music = resolve_known_folder(&FOLDERID_Music, home.join("Music"));
        return (downloads, desktop, documents, pictures, videos, music);
    }
    #[cfg(not(windows))]
    {
        let downloads = home.join("Downloads");
        let desktop = home.join("Desktop");
        let documents = home.join("Documents");
        let pictures = home.join("Pictures");
        let videos = if home.join("Videos").exists() {
            home.join("Videos")
        } else {
            home.join("Movies")
        };
        let music = home.join("Music");
        (downloads, desktop, documents, pictures, videos, music)
    }
}

pub fn discover_environment() -> EnvironmentSnapshot {
    let home = home_dir();
    let home_str = home.to_string_lossy().to_string();
    let (downloads, desktop, documents, pictures, videos, music) = known_user_folders(&home);

    let mut presets = Vec::new();
    let push_preset = |list: &mut Vec<HotSpotPreset>,
                       id: &str,
                       title_key: &str,
                       display: &str,
                       icon: &str,
                       p: &Path| {
        if p.exists() {
            list.push(HotSpotPreset {
                id: id.into(),
                title_key: title_key.into(),
                display_name: display.into(),
                icon: icon.into(),
                paths: vec![p.to_string_lossy().to_string()],
                requires_im_warning: false,
            });
        }
    };

    push_preset(
        &mut presets,
        "downloads",
        "folder.downloads",
        "Downloads",
        "download",
        &downloads,
    );
    push_preset(
        &mut presets,
        "desktop",
        "folder.desktop",
        "Desktop",
        "monitor",
        &desktop,
    );
    push_preset(
        &mut presets,
        "documents",
        "folder.documents",
        "Documents",
        "file-text",
        &documents,
    );
    push_preset(
        &mut presets,
        "pictures",
        "folder.pictures_screenshots",
        "Pictures & Screenshots",
        "image",
        &pictures,
    );
    push_preset(
        &mut presets,
        "videos",
        "folder.movies",
        "Videos",
        "film",
        &videos,
    );
    push_preset(&mut presets, "music", "folder.music", "Music", "music", &music);

    let cloud_drives = refresh_cloud_drives_cache(&home);
    if !cloud_drives.is_empty() {
        presets.push(HotSpotPreset {
            id: "cloud_drives".into(),
            title_key: "folder.cloud_drives".into(),
            display_name: "Cloud Drives".into(),
            icon: "cloud".into(),
            paths: cloud_drives.iter().map(|c| c.path.clone()).collect(),
            requires_im_warning: false,
        });
    }

    let im_apps = detect_im_apps(&home);
    if !im_apps.is_empty() {
        presets.push(HotSpotPreset {
            id: "im_attachments".into(),
            title_key: "folder.im_attachments".into(),
            display_name: "Chat & Mail Attachments".into(),
            icon: "message-square".into(),
            paths: im_apps.iter().map(|a| a.path.clone()).collect(),
            requires_im_warning: true,
        });
    }

    let external_volumes = detect_external_volumes();
    let network_volumes = detect_network_volumes();
    let mut quick_locations = Vec::new();
    let mut used_quick = HashSet::new();

    // Section 1: Favorites (1:1 order with macOS FinderLocationResolver)
    for (id, name, title_key, icon, path) in [
        ("documents", "Documents", "folder.documents", "file-text", &documents),
        ("desktop", "Desktop", "folder.desktop", "monitor", &desktop),
        ("downloads", "Downloads", "folder.downloads", "download", &downloads),
        ("pictures", "Pictures", "folder.pictures", "image", &pictures),
        ("videos", "Videos", "folder.movies", "film", &videos),
        ("music", "Music", "folder.music", "music", &music),
    ] {
        if path.exists() {
            let p_str = path.to_string_lossy().to_string();
            if used_quick.insert(p_str.to_lowercase()) {
                quick_locations.push(QuickLocation {
                    id: id.into(),
                    name: name.into(),
                    title_key: Some(title_key.into()),
                    section: "favorites".into(),
                    path: p_str,
                    icon: icon.into(),
                });
            }
        }
    }

    // Section 2: Locations (Cloud Drives + External / Secondary Drives with Volume Labels)
    for drive in &cloud_drives {
        if used_quick.insert(drive.path.to_lowercase()) {
            quick_locations.push(QuickLocation {
                id: format!("cloud:{}", drive.path),
                name: drive.name.clone(),
                title_key: None,
                section: "locations".into(),
                path: drive.path.clone(),
                icon: "cloud".into(),
            });
        }
    }
    for vol in &external_volumes {
        if used_quick.insert(vol.to_lowercase()) {
            let name = friendly_volume_label(vol);
            quick_locations.push(QuickLocation {
                id: format!("vol:{vol}"),
                name,
                title_key: None,
                section: "locations".into(),
                path: vol.clone(),
                icon: "hard-drive".into(),
            });
        }
    }
    for net in &network_volumes {
        if used_quick.insert(net.to_lowercase()) {
            let name = friendly_volume_label(net);
            quick_locations.push(QuickLocation {
                id: format!("net:{net}"),
                name,
                title_key: None,
                section: "locations".into(),
                path: net.clone(),
                icon: "hard-drive".into(),
            });
        }
    }

    // Section 3: Other (Home + other top-level non-hidden user folders)
    if home.exists() && used_quick.insert(home_str.to_lowercase()) {
        quick_locations.push(QuickLocation {
            id: "home".into(),
            name: "Home".into(),
            title_key: Some("folder.home".into()),
            section: "others".into(),
            path: home_str.clone(),
            icon: "home".into(),
        });
    }
    if let Ok(rd) = std::fs::read_dir(&home) {
        let mut extras: Vec<(String, String)> = rd
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if !p.is_dir() {
                    return None;
                }
                let name = e.file_name().to_string_lossy().to_string();
                let lower = name.to_lowercase();
                if name.starts_with('.')
                    || matches!(
                        lower.as_str(),
                        "appdata"
                            | "application data"
                            | "cookies"
                            | "local settings"
                            | "my documents"
                            | "nethood"
                            | "printhood"
                            | "recent"
                            | "sendto"
                            | "start menu"
                            | "templates"
                            | "library"
                            | "applications"
                    )
                {
                    return None;
                }
                let p_str = p.to_string_lossy().to_string();
                if used_quick.contains(&p_str.to_lowercase()) {
                    return None;
                }
                Some((name, p_str))
            })
            .collect();
        extras.sort_by(|a, b| a.0.to_lowercase().cmp(&b.0.to_lowercase()));
        for (name, p_str) in extras.into_iter().take(12) {
            used_quick.insert(p_str.to_lowercase());
            quick_locations.push(QuickLocation {
                id: format!("other:{p_str}"),
                name,
                title_key: None,
                section: "others".into(),
                path: p_str,
                icon: "folder".into(),
            });
        }
    }

    EnvironmentSnapshot {
        platform: current_platform_name().into(),
        home_dir: home_str,
        presets,
        im_apps,
        cloud_drives,
        external_volumes,
        quick_locations,
        keyboard_layout: detect_keyboard_layout(),
    }
}

fn friendly_volume_label(vol: &str) -> String {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::GetVolumeInformationW;
        let root_w: Vec<u16> = vol.encode_utf16().chain(std::iter::once(0)).collect();
        let mut name_buf = [0u16; 261];
        unsafe {
            if GetVolumeInformationW(
                PCWSTR(root_w.as_ptr()),
                Some(name_buf.as_mut_slice()),
                None,
                None,
                None,
                None,
            )
            .is_ok()
            {
                let end = name_buf
                    .iter()
                    .position(|&c| c == 0)
                    .unwrap_or(name_buf.len());
                let label = String::from_utf16_lossy(&name_buf[..end]).trim().to_string();
                let drive = vol.trim_end_matches('\\');
                if !label.is_empty() {
                    return format!("{label} ({drive})");
                }
                return drive.to_string();
            }
        }
    }
    Path::new(vol)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(vol)
        .to_string()
}

pub fn detect_im_apps(home: &Path) -> Vec<DetectedIMApp> {
    let mut candidates: Vec<(&str, &str, PathBuf)> = Vec::new();

    #[cfg(windows)]
    {
        let local = std::env::var("LOCALAPPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join("AppData/Local"));
        let roaming = std::env::var("APPDATA")
            .map(PathBuf::from)
            .unwrap_or_else(|_| home.join("AppData/Roaming"));

        candidates.extend([
            ("kakaotalk", "KakaoTalk", home.join("Documents/KakaoTalk Received Files")),
            ("line", "LINE", local.join("LINE/Data/File")),
            ("line", "LINE", home.join("Documents/LINE")),
            ("outlook", "Outlook", local.join("Microsoft/Windows/INetCache/Content.Outlook")),
            ("outlook", "Outlook", local.join("Microsoft/Olk/Attachments")),
            ("teams", "Microsoft Teams", roaming.join("Microsoft/Teams/Downloads")),
            (
                "teams",
                "Microsoft Teams",
                local.join("Packages/MSTeams_8wekyb3d8bbwe/LocalCache/Microsoft/MSTeams/Downloads"),
            ),
            ("slack", "Slack", roaming.join("Slack/Downloads")),
            (
                "whatsapp",
                "WhatsApp",
                local.join("Packages/5319275A.WhatsAppDesktop_cv1g1gvanyjgm/LocalState/shared/transfers"),
            ),
            ("telegram", "Telegram", home.join("Downloads/Telegram Desktop")),
            ("zoom", "Zoom", home.join("Documents/Zoom")),
            ("discord", "Discord", home.join("Downloads/Discord")),
            ("signal", "Signal", roaming.join("Signal/attachments.noindex")),
            ("thunderbird", "Thunderbird", roaming.join("Thunderbird/Profiles")),
            ("lark", "Lark", roaming.join("LarkShell")),
            ("wechat", "WeChat", home.join("Documents/WeChat Files")),
            ("wechat", "WeChat", home.join("Documents/xwechat_files")),
        ]);
    }

    #[cfg(not(windows))]
    {
        candidates.extend([
            ("messages", "Messages", home.join("Library/Messages/Attachments")),
            ("slack", "Slack", home.join("Library/Application Support/Slack/downloads")),
            ("line", "LINE", home.join("Library/Containers/jp.naver.line.mac/Data/Documents")),
            ("kakaotalk", "KakaoTalk", home.join("Documents/KakaoTalk Downloads")),
            ("telegram", "Telegram", home.join("Downloads/Telegram Desktop")),
            ("zoom", "Zoom", home.join("Documents/Zoom")),
            ("discord", "Discord", home.join("Downloads/Discord")),
            ("signal", "Signal", home.join("Library/Application Support/Signal/attachments.noindex")),
            ("thunderbird", "Thunderbird", home.join("Library/Thunderbird")),
        ]);
    }

    let mut out = Vec::new();
    let mut seen = HashSet::new();
    for (id, name, path) in candidates {
        if path.exists() {
            let p_str = path.to_string_lossy().to_string();
            if seen.insert(p_str.to_lowercase()) {
                out.push(DetectedIMApp {
                    id: format!("{id}::{p_str}"),
                    name: name.into(),
                    path: p_str,
                });
            }
        }
    }
    out
}

#[cfg(windows)]
const GOOGLE_DRIVE_MY_DRIVE_NAMES: &[&str] = &[
    "My Drive",
    "マイドライブ",
    "내 드라이브",
    "我的云端硬盘",
    "我的雲端硬碟",
    "Meine Ablage",
    "Mon Drive",
    "Mi unidad",
    "Il mio Drive",
    "Meu Drive",
];

#[cfg(windows)]
fn find_google_drive_mount(root: &str) -> Option<PathBuf> {
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetVolumeInformationW;

    // Probe GetVolumeInformationW first so unmounted removable card readers return immediately
    // without stalling on 10 localized `exists()` checks.
    let root_w: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    let mut name_buf = [0u16; 261];
    let info_ok = unsafe {
        GetVolumeInformationW(
            PCWSTR(root_w.as_ptr()),
            Some(name_buf.as_mut_slice()),
            None,
            None,
            None,
            None,
        )
        .is_ok()
    };
    if !info_ok {
        return None;
    }

    for sub in GOOGLE_DRIVE_MY_DRIVE_NAMES {
        let candidate = PathBuf::from(format!("{root}{sub}"));
        if candidate.exists() && candidate.is_dir() {
            return Some(candidate);
        }
    }
    let end = name_buf
        .iter()
        .position(|&c| c == 0)
        .unwrap_or(name_buf.len());
    let label = String::from_utf16_lossy(&name_buf[..end])
        .trim()
        .to_lowercase();
    if label.contains("google drive") {
        let root_path = PathBuf::from(root);
        if root_path.exists() {
            return Some(root_path);
        }
    }
    None
}

pub fn cached_cloud_drives() -> Vec<DetectedCloudDrive> {
    let cell = CLOUD_DRIVE_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(guard) = cell.lock() {
        if let Some((ts, ref cached)) = *guard {
            if ts.elapsed() < CLOUD_CACHE_TTL {
                return cached.clone();
            }
        }
    }
    refresh_cloud_drives_cache(&home_dir())
}

pub fn refresh_cloud_drives_cache(home: &Path) -> Vec<DetectedCloudDrive> {
    let drives = detect_cloud_drives(home);
    let cell = CLOUD_DRIVE_CACHE.get_or_init(|| Mutex::new(None));
    if let Ok(mut guard) = cell.lock() {
        *guard = Some((Instant::now(), drives.clone()));
    }
    drives
}

pub fn detect_cloud_drives(home: &Path) -> Vec<DetectedCloudDrive> {
    let mut drives = Vec::new();
    let mut seen = HashSet::new();
    let mut push = |name: &str, p: PathBuf| {
        if p.exists() && p.is_dir() {
            let s = p.to_string_lossy().to_string();
            if seen.insert(s.to_lowercase()) {
                drives.push(DetectedCloudDrive {
                    name: name.into(),
                    path: s,
                });
            }
        }
    };

    if let Ok(od) = std::env::var("OneDriveConsumer") {
        push("OneDrive", PathBuf::from(od));
    }
    if let Ok(od) = std::env::var("OneDrive") {
        push("OneDrive", PathBuf::from(od));
    }
    if let Ok(odc) = std::env::var("OneDriveCommercial") {
        push("OneDrive Business", PathBuf::from(odc));
    }

    // Dropbox info.json (detects relocated personal & business Dropbox folders on Windows)
    #[cfg(windows)]
    {
        for env_key in ["LOCALAPPDATA", "APPDATA"] {
            if let Ok(base) = std::env::var(env_key) {
                let info_path = PathBuf::from(base).join("Dropbox").join("info.json");
                if let Ok(txt) = std::fs::read_to_string(&info_path) {
                    if let Ok(v) = serde_json::from_str::<serde_json::Value>(&txt) {
                        if let Some(p) = v.get("personal").and_then(|o| o.get("path")).and_then(|s| s.as_str()) {
                            push("Dropbox", PathBuf::from(p));
                        }
                        if let Some(p) = v.get("business").and_then(|o| o.get("path")).and_then(|s| s.as_str()) {
                            push("Dropbox Business", PathBuf::from(p));
                        }
                    }
                }
            }
        }
        // Google Drive for Desktop virtual drive letters (localized names + volume label).
        // Use GetLogicalDrives() bitmask so non-existent letters are never probed, and skip
        // DRIVE_REMOTE so disconnected mapped SMB drives never cause multi-second timeouts.
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        const DRIVE_REMOTE: u32 = 4;
        const DRIVE_CDROM: u32 = 5;
        let mask = unsafe { GetLogicalDrives() };
        for bit in 3..26u32 {
            if (mask & (1 << bit)) == 0 {
                continue;
            }
            let letter = (b'A' + bit as u8) as char;
            let root = format!("{letter}:\\");
            let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
            let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
            if dtype == DRIVE_REMOTE || dtype == DRIVE_CDROM {
                continue;
            }
            if let Some(candidate) = find_google_drive_mount(&root) {
                push("Google Drive", candidate);
            }
        }
    }

    push("OneDrive", home.join("OneDrive"));
    push("Dropbox", home.join("Dropbox"));
    push("Google Drive", home.join("Google Drive"));
    push("iCloud Drive", home.join("iCloudDrive"));
    push(
        "iCloud Drive",
        home.join("Library/Mobile Documents/com~apple~CloudDocs"),
    );
    push("Box", home.join("Box"));
    push("Proton Drive", home.join("Proton Drive"));
    push("Nextcloud", home.join("Nextcloud"));

    // macOS ~/Library/CloudStorage/* (useful for dev/test parity)
    let cs_root = home.join("Library/CloudStorage");
    if let Ok(rd) = std::fs::read_dir(&cs_root) {
        for e in rd.flatten() {
            let p = e.path();
            if p.is_dir() {
                let fname = e.file_name().to_string_lossy().to_lowercase();
                let label = if fname.starts_with("googledrive") {
                    "Google Drive"
                } else if fname.starts_with("onedrive") {
                    "OneDrive"
                } else if fname.starts_with("dropbox") {
                    "Dropbox"
                } else if fname.starts_with("box") {
                    "Box"
                } else if fname.starts_with("protondrive") {
                    "Proton Drive"
                } else if fname.starts_with("nextcloud") {
                    "Nextcloud"
                } else {
                    "Cloud Drive"
                };
                push(label, p);
            }
        }
    }

    drives
}

pub fn detect_external_volumes() -> Vec<String> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW,
        };
        const DRIVE_REMOVABLE: u32 = 2;
        const DRIVE_FIXED: u32 = 3;
        const FILE_READ_ONLY_VOLUME: u32 = 0x0008_0000;
        let sys_drive = std::env::var("SystemDrive")
            .unwrap_or_else(|_| "C:".into())
            .to_uppercase();
        let mask = unsafe { GetLogicalDrives() };
        let mut vols = Vec::new();
        for bit in 0..26u32 {
            if (mask & (1 << bit)) != 0 {
                let letter = (b'A' + bit as u8) as char;
                let root = format!("{letter}:\\");
                let drive_prefix = format!("{letter}:");
                if drive_prefix == sys_drive {
                    continue;
                }
                let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
                let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
                if dtype == DRIVE_REMOVABLE || dtype == DRIVE_FIXED {
                    let mut fs_flags: u32 = 0;
                    let info_ok = unsafe {
                        GetVolumeInformationW(
                            PCWSTR(wide.as_ptr()),
                            None,
                            None,
                            None,
                            Some(&mut fs_flags),
                            None,
                        )
                        .is_ok()
                    };
                    // Skip empty card readers / unmounted media (!info_ok) and read-only volumes (ISOs, write-protected media)
                    if !info_ok || (fs_flags & FILE_READ_ONLY_VOLUME) != 0 {
                        continue;
                    }
                    // Skip Google Drive virtual drives already shown in cloud_drives
                    if find_google_drive_mount(&root).is_some() {
                        continue;
                    }
                    vols.push(root);
                }
            }
        }
        return vols;
    }

    #[cfg(not(windows))]
    {
        let mut vols = Vec::new();
        if let Ok(rd) = std::fs::read_dir("/Volumes") {
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir()
                    && p.file_name().and_then(|s| s.to_str()) != Some("Macintosh HD")
                {
                    vols.push(p.to_string_lossy().to_string());
                }
            }
        }
        vols
    }
}

/// Detect mapped network drives (`DRIVE_REMOTE`) for Quick Locations in Archive Miller picker.
pub fn detect_network_volumes() -> Vec<String> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
        const DRIVE_REMOTE: u32 = 4;
        let mask = unsafe { GetLogicalDrives() };
        let mut nets = Vec::new();
        for bit in 0..26u32 {
            if (mask & (1 << bit)) != 0 {
                let letter = (b'A' + bit as u8) as char;
                let root = format!("{letter}:\\");
                let wide: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
                let dtype = unsafe { GetDriveTypeW(PCWSTR(wide.as_ptr())) };
                if dtype == DRIVE_REMOTE {
                    nets.push(root);
                }
            }
        }
        return nets;
    }
    #[cfg(not(windows))]
    {
        vec![]
    }
}

/// Detect Cloud Provider & Placeholder/Synced state using strict root prefix matching
/// and optional pre-fetched `Metadata` (avoids redundant `symlink_metadata` syscalls during scan).
pub fn detect_cloud_status_with_meta(
    path: &Path,
    meta: Option<&std::fs::Metadata>,
    cloud_drives: &[DetectedCloudDrive],
) -> (Option<String>, CloudSyncStatus) {
    let norm_path = path.to_string_lossy().replace('/', "\\").to_lowercase();
    let mut provider: Option<String> = None;

    for drive in cloud_drives {
        let root_norm = drive
            .path
            .replace('/', "\\")
            .trim_end_matches('\\')
            .to_lowercase();
        if !root_norm.is_empty()
            && (norm_path == root_norm || norm_path.starts_with(&format!("{root_norm}\\")))
        {
            provider = Some(drive.name.clone());
            break;
        }
    }

    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_RECALL_ON_OPEN: u32 = 0x0004_0000;
        const FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS: u32 = 0x0040_0000;
        const FILE_ATTRIBUTE_OFFLINE: u32 = 0x0000_1000;
        let owned_meta = if meta.is_none() {
            std::fs::symlink_metadata(to_windows_fs_path(path)).ok()
        } else {
            None
        };
        if let Some(m) = meta.or(owned_meta.as_ref()) {
            let attrs = m.file_attributes();
            if (attrs
                & (FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS
                    | FILE_ATTRIBUTE_RECALL_ON_OPEN
                    | FILE_ATTRIBUTE_OFFLINE))
                != 0
            {
                return (
                    provider.or_else(|| Some("Cloud Drive".into())),
                    CloudSyncStatus::CloudOnly,
                );
            }
        }
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
    }

    if let Some(p) = provider {
        (Some(p), CloudSyncStatus::Synced)
    } else {
        (None, CloudSyncStatus::Local)
    }
}

/// Detect Cloud Provider & Placeholder/Synced state using strict root prefix matching (zero false positives on filenames).
pub fn detect_cloud_status_with_roots(
    path: &Path,
    cloud_drives: &[DetectedCloudDrive],
) -> (Option<String>, CloudSyncStatus) {
    detect_cloud_status_with_meta(path, None, cloud_drives)
}

pub fn detect_cloud_status(path: &Path) -> (Option<String>, CloudSyncStatus) {
    let drives = cached_cloud_drives();
    detect_cloud_status_with_roots(path, &drives)
}

/// Evict local copy of a synced Cloud Drive file while preserving the cloud copy (`CfSetPinState` + `CfDehydratePlaceholder`).
pub fn evict_cloud_local_copy(path: &Path) -> Result<(), String> {
    let (_, status) = detect_cloud_status(path);
    if status != CloudSyncStatus::Synced {
        return Err("ERR:EVICT_UNAVAILABLE".into());
    }

    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Storage::CloudFilters::{
            CfDehydratePlaceholder, CfSetPinState, CF_DEHYDRATE_FLAG_NONE, CF_PIN_STATE_UNPINNED,
            CF_SET_PIN_FLAG_NONE,
        };
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAG_OPEN_REPARSE_POINT,
            FILE_READ_ATTRIBUTES, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
            FILE_WRITE_ATTRIBUTES, OPEN_EXISTING,
        };
        let fs_path = to_windows_fs_path(path);
        let wide: Vec<u16> = fs_path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            // Open with attribute-only access + OPEN_REPARSE_POINT so read-only synced cloud files
            // work without needing FILE_GENERIC_WRITE and without accidentally triggering hydration.
            let handle = CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_READ_ATTRIBUTES.0 | FILE_WRITE_ATTRIBUTES.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | FILE_FLAG_OPEN_REPARSE_POINT,
                None,
            )
            .map_err(|e| format!("Cannot open cloud placeholder handle: {e}"))?;
            // Unpinning via CfSetPinState queues dehydration with OneDrive/iCloud/Dropbox sync engines.
            let pin_res = CfSetPinState(handle, CF_PIN_STATE_UNPINNED, CF_SET_PIN_FLAG_NONE, None);
            // Attempt immediate dehydration as best-effort (may fail outside sync-provider context).
            let dehydrate_res = CfDehydratePlaceholder(handle, 0, -1, CF_DEHYDRATE_FLAG_NONE, None);
            let _ = CloseHandle(handle);
            if dehydrate_res.is_ok() || pin_res.is_ok() {
                return Ok(());
            }
            if let Err(err) = dehydrate_res {
                return Err(format!("Cloud dehydrate failed: {err}"));
            }
            return Err("Cloud dehydrate failed".into());
        }
    }

    #[cfg(not(windows))]
    {
        Err("ERR:EVICT_UNAVAILABLE".into())
    }
}

/// Trigger on-demand hydration/download of a CloudOnly placeholder file (`CfHydratePlaceholder` on Windows).
pub fn download_cloud_file(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::CloseHandle;
        use windows::Win32::Storage::CloudFilters::{CfHydratePlaceholder, CF_HYDRATE_FLAG_NONE};
        use windows::Win32::Storage::FileSystem::{
            CreateFileW, FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_READ, FILE_SHARE_DELETE,
            FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
        };
        let fs_path = to_windows_fs_path(path);
        let wide: Vec<u16> = fs_path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            let handle = CreateFileW(
                PCWSTR(wide.as_ptr()),
                FILE_GENERIC_READ.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS,
                None,
            )
            .map_err(|e| format!("Cannot open cloud file handle: {e}"))?;
            let res = CfHydratePlaceholder(handle, 0, -1, CF_HYDRATE_FLAG_NONE, None);
            let _ = CloseHandle(handle);
            res.map_err(|e| format!("Cloud hydrate failed: {e}"))?;
            return Ok(());
        }
    }

    #[cfg(not(windows))]
    {
        if path.exists() {
            let _ = std::fs::File::open(path);
            Ok(())
        } else {
            Err("ERR:FILE_NOT_FOUND".into())
        }
    }
}

/// Copy real file objects to OS clipboard (`CF_HDROP` on Windows so Ctrl+V works in File Explorer/Slack/Mail).
pub fn copy_files_to_clipboard(paths: &[String]) -> Result<(), String> {
    if paths.is_empty() {
        return Ok(());
    }
    #[cfg(windows)]
    {
        use std::mem::size_of;
        use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL, HWND};
        use windows::Win32::System::DataExchange::{
            CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
        };
        use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
        use windows::Win32::UI::Shell::DROPFILES;
        const CF_HDROP: u32 = 15;

        let mut wide_list: Vec<u16> = Vec::new();
        for p in paths {
            let norm = normalize_shell_path_impl(p);
            wide_list.extend(norm.encode_utf16());
            wide_list.push(0);
        }
        wide_list.push(0); // double-null terminator

        let total_bytes = size_of::<DROPFILES>() + wide_list.len() * 2;
        unsafe {
            let hmem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, total_bytes)
                .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
            let ptr = GlobalLock(hmem) as *mut u8;
            if ptr.is_null() {
                let _ = GlobalFree(hmem);
                return Err("GlobalLock failed".into());
            }
            let dropfiles = DROPFILES {
                pFiles: size_of::<DROPFILES>() as u32,
                pt: Default::default(),
                fNC: false.into(),
                fWide: true.into(),
            };
            std::ptr::copy_nonoverlapping(
                &dropfiles as *const DROPFILES as *const u8,
                ptr,
                size_of::<DROPFILES>(),
            );
            std::ptr::copy_nonoverlapping(
                wide_list.as_ptr() as *const u8,
                ptr.add(size_of::<DROPFILES>()),
                wide_list.len() * 2,
            );
            let _ = GlobalUnlock(hmem);

            // Retry OpenClipboard briefly since Windows Clipboard History / RDP / other apps
            // frequently hold transient 10-50ms locks.
            let mut opened = false;
            let mut last_err = String::new();
            for attempt in 0..5 {
                match OpenClipboard(HWND::default()) {
                    Ok(()) => {
                        opened = true;
                        break;
                    }
                    Err(e) => {
                        last_err = format!("{e}");
                        if attempt < 4 {
                            std::thread::sleep(Duration::from_millis(20));
                        }
                    }
                }
            }
            if !opened {
                let _ = GlobalFree(hmem);
                return Err(format!("OpenClipboard failed: {last_err}"));
            }
            if let Err(e) = EmptyClipboard() {
                let _ = CloseClipboard();
                let _ = GlobalFree(hmem);
                return Err(format!("EmptyClipboard failed: {e}"));
            }
            let set_res = SetClipboardData(CF_HDROP, HANDLE(hmem.0));
            let _ = CloseClipboard();
            if let Err(e) = set_res {
                let _ = GlobalFree(hmem);
                return Err(format!("SetClipboardData failed: {e}"));
            }
            return Ok(());
        }
    }

    #[cfg(not(windows))]
    {
        let _ = paths;
        Err("TEXT_FALLBACK".into())
    }
}

/// Read download source domain from NTFS Alternate Data Stream `Zone.Identifier` (`HostUrl` / `ReferrerUrl`).
pub fn read_download_origin(path: &Path) -> Option<String> {
    #[cfg(windows)]
    {
        let ads_path = format!("{}:Zone.Identifier", to_windows_fs_path(path).to_string_lossy());
        if let Ok(bytes) = std::fs::read(&ads_path) {
            let (content, _) = crate::parsers::encoding::decode_text_smart(&bytes, false);
            for prefix in ["HostUrl=", "ReferrerUrl="] {
                if let Some(line) = content.lines().find(|l| {
                    l.trim_start()
                        .to_ascii_lowercase()
                        .starts_with(&prefix.to_ascii_lowercase())
                }) {
                    let trimmed = line.trim_start();
                    if let Some(rest) = trimmed.get(prefix.len()..) {
                        let url_str = rest.trim();
                        if let Some(host) = extract_domain(url_str) {
                            return Some(host);
                        }
                    }
                }
            }
        }
    }
    let _ = path;
    None
}

#[allow(dead_code)]
fn extract_domain(url: &str) -> Option<String> {
    let lower_trimmed = url.trim();
    let rest = lower_trimmed
        .strip_prefix("https://")
        .or_else(|| lower_trimmed.strip_prefix("http://"))
        .or_else(|| lower_trimmed.strip_prefix("ftp://"))?;
    let authority = rest.split('/').next()?.split('?').next()?.split('#').next()?;
    // Strip optional user[:pass]@ credentials
    let host_port = authority.rsplit('@').next().unwrap_or(authority);
    let host = host_port.split(':').next()?.trim();
    if host.is_empty() {
        None
    } else {
        Some(host.strip_prefix("www.").unwrap_or(host).to_string())
    }
}

/// Convert a 32-bit Windows GDI BGRA DIB buffer (either opaque all-zero-alpha, straight BGRA, or
/// premultiplied `PARGB32` returned by `IShellItemImageFactory::GetImage`) into straight `RGBA8`
/// pixels suitable for PNG encoding (avoiding dark/black halos on transparent edges).
#[cfg(any(windows, test))]
pub(crate) fn bgra_dib_to_straight_rgba(pixels: &mut [u8]) {
    let mut has_nonzero_alpha = false;
    let mut any_channel_exceeds_alpha = false;

    for px in pixels.chunks_exact_mut(4) {
        px.swap(0, 2); // BGRA -> RGBA
        let a = px[3];
        if a != 0 {
            has_nonzero_alpha = true;
        }
        if px[0] > a || px[1] > a || px[2] > a {
            any_channel_exceeds_alpha = true;
        }
    }

    if !has_nonzero_alpha {
        // Opaque 24/32-bit DIB where the alpha byte was left zeroed
        for px in pixels.chunks_exact_mut(4) {
            px[3] = 255;
        }
        return;
    }

    // If every pixel obeys R,G,B <= A, the HBITMAP uses premultiplied alpha (PARGB32);
    // un-premultiply so PNG's straight-alpha spec doesn't double-darken semi-transparent pixels.
    if !any_channel_exceeds_alpha {
        for px in pixels.chunks_exact_mut(4) {
            let a = px[3] as u32;
            if a == 0 {
                px[0] = 0;
                px[1] = 0;
                px[2] = 0;
            } else if a < 255 {
                let half = a / 2;
                px[0] = (((px[0] as u32) * 255 + half) / a).min(255) as u8;
                px[1] = (((px[1] as u32) * 255 + half) / a).min(255) as u8;
                px[2] = (((px[2] as u32) * 255 + half) / a).min(255) as u8;
            }
        }
    }
}

/// Extract a native Windows Explorer Shell thumbnail (`IShellItemImageFactory::GetImage`) as a PNG data URL.
/// Returns `None` on non-Windows or if Windows has no thumbnail/preview handler for the file.
pub fn get_shell_thumbnail_png(path: &Path, size: u32) -> Option<String> {
    #[cfg(windows)]
    {
        use base64::Engine;
        use image::ImageEncoder;
        use std::ffi::c_void;
        use std::mem::size_of;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{RPC_E_CHANGED_MODE, SIZE};
        use windows::Win32::Graphics::Gdi::{
            CreateCompatibleDC, DeleteDC, DeleteObject, GetDIBits, GetObjectW, BITMAP, BITMAPINFO,
            BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, HGDIOBJ,
        };
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED,
        };
        use windows::Win32::UI::Shell::{
            IShellItemImageFactory, SHCreateItemFromParsingName, SIIGBF_BIGGERSIZEOK,
            SIIGBF_RESIZETOFIT, SIIGBF_THUMBNAILONLY,
        };

        let clamped = size.clamp(64, 1536) as i32;
        let path_str = to_windows_shell_path_str(path);
        let wide: Vec<u16> = path_str.encode_utf16().chain(std::iter::once(0)).collect();

        unsafe {
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
            let should_uninit = hr.is_ok();
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return None;
            }

            struct ComGuard(bool);
            impl Drop for ComGuard {
                fn drop(&mut self) {
                    if self.0 {
                        unsafe {
                            CoUninitialize();
                        }
                    }
                }
            }
            let _com_guard = ComGuard(should_uninit);

            let factory: IShellItemImageFactory =
                SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None).ok()?;
            let hbitmap = factory
                .GetImage(
                    SIZE {
                        cx: clamped,
                        cy: clamped,
                    },
                    SIIGBF_RESIZETOFIT | SIIGBF_BIGGERSIZEOK | SIIGBF_THUMBNAILONLY,
                )
                .ok()?;
            if hbitmap.is_invalid() {
                return None;
            }

            let mut bm = BITMAP::default();
            let got = GetObjectW(
                HGDIOBJ(hbitmap.0),
                size_of::<BITMAP>() as i32,
                Some(&mut bm as *mut BITMAP as *mut c_void),
            );
            if got == 0 || bm.bmWidth <= 0 || bm.bmHeight <= 0 || bm.bmWidth > 4096 || bm.bmHeight > 4096 {
                let _ = DeleteObject(HGDIOBJ(hbitmap.0));
                return None;
            }

            let width = bm.bmWidth as u32;
            let height = bm.bmHeight as u32;
            let Some(pixel_bytes) = (width as usize)
                .checked_mul(height as usize)
                .and_then(|px| px.checked_mul(4))
            else {
                let _ = DeleteObject(HGDIOBJ(hbitmap.0));
                return None;
            };
            let hdc = CreateCompatibleDC(HDC::default());
            if hdc.is_invalid() {
                let _ = DeleteObject(HGDIOBJ(hbitmap.0));
                return None;
            }

            let mut bmi = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: width as i32,
                    biHeight: -(height as i32), // top-down DIB
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB.0,
                    ..Default::default()
                },
                ..Default::default()
            };

            let mut pixels = vec![0u8; pixel_bytes];
            let lines = GetDIBits(
                hdc,
                hbitmap,
                0,
                height,
                Some(pixels.as_mut_ptr() as *mut c_void),
                &mut bmi,
                DIB_RGB_COLORS,
            );
            let _ = DeleteDC(hdc);
            let _ = DeleteObject(HGDIOBJ(hbitmap.0));

            if lines == 0 {
                return None;
            }

            // Convert BGRA (opaque or premultiplied PARGB32) -> straight RGBA8 for PNG encoding.
            bgra_dib_to_straight_rgba(&mut pixels);

            let mut png_bytes = Vec::new();
            let encoder = image::codecs::png::PngEncoder::new(&mut png_bytes);
            encoder
                .write_image(&pixels, width, height, image::ExtendedColorType::Rgba8)
                .ok()?;

            let b64 = base64::engine::general_purpose::STANDARD.encode(&png_bytes);
            return Some(format!("data:image/png;base64,{b64}"));
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (path, size);
        None
    }
}

/// Decode HEIC / HEIF / RAW / TIFF / AVIF / JXL natively via Windows Imaging Component (WIC),
/// scaling cleanly down to `max_edge` (<= 2048px) with `IWICBitmapScaler` and returning
/// `(data_url, original_width, original_height)`. Zero file-size limit, < 180 ms.
pub fn decode_image_via_wic_data_url(path: &Path, max_edge: u32) -> Option<(String, u32, u32)> {
    #[cfg(windows)]
    {
        use base64::Engine;
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{GENERIC_READ, RPC_E_CHANGED_MODE};
        use windows::Win32::Graphics::Imaging::{
            CLSID_WICImagingFactory, GUID_WICPixelFormat32bppBGRA, IWICBitmapSource,
            IWICImagingFactory, WICBitmapDitherTypeNone, WICBitmapInterpolationModeFant,
            WICBitmapPaletteTypeCustom, WICDecodeMetadataCacheOnDemand,
        };
        use windows::Win32::System::Com::{
            CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_INPROC_SERVER,
            COINIT_MULTITHREADED,
        };

        let clamped_edge = max_edge.clamp(256, 2560);
        let fs_path = to_windows_fs_path(path);
        let wide: Vec<u16> = fs_path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();

        unsafe {
            let hr = CoInitializeEx(None, COINIT_MULTITHREADED);
            let should_uninit = hr.is_ok();
            if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                return None;
            }
            struct ComGuard(bool);
            impl Drop for ComGuard {
                fn drop(&mut self) {
                    if self.0 {
                        unsafe {
                            CoUninitialize();
                        }
                    }
                }
            }
            let _com_guard = ComGuard(should_uninit);

            let factory: IWICImagingFactory =
                CoCreateInstance(&CLSID_WICImagingFactory, None, CLSCTX_INPROC_SERVER).ok()?;
            let decoder = factory
                .CreateDecoderFromFilename(
                    PCWSTR(wide.as_ptr()),
                    None,
                    GENERIC_READ,
                    WICDecodeMetadataCacheOnDemand,
                )
                .ok()?;
            let frame = decoder.GetFrame(0).ok()?;

            let mut orig_w = 0u32;
            let mut orig_h = 0u32;
            frame.GetSize(&mut orig_w, &mut orig_h).ok()?;
            if orig_w == 0 || orig_h == 0 {
                return None;
            }

            let (dst_w, dst_h) = if orig_w > clamped_edge || orig_h > clamped_edge {
                let scale = (clamped_edge as f64) / (orig_w.max(orig_h) as f64);
                (
                    ((orig_w as f64 * scale).round() as u32).max(1),
                    ((orig_h as f64 * scale).round() as u32).max(1),
                )
            } else {
                (orig_w, orig_h)
            };

            let source_for_convert: IWICBitmapSource = if dst_w != orig_w || dst_h != orig_h {
                let scaler = factory.CreateBitmapScaler().ok()?;
                scaler
                    .Initialize(&frame, dst_w, dst_h, WICBitmapInterpolationModeFant)
                    .ok()?;
                scaler.into()
            } else {
                frame.into()
            };

            let converter = factory.CreateFormatConverter().ok()?;
            converter
                .Initialize(
                    &source_for_convert,
                    &GUID_WICPixelFormat32bppBGRA,
                    WICBitmapDitherTypeNone,
                    None,
                    0.0,
                    WICBitmapPaletteTypeCustom,
                )
                .ok()?;

            let stride = dst_w.checked_mul(4)?;
            let buf_len = (stride as usize).checked_mul(dst_h as usize)?;
            let mut pixels = vec![0u8; buf_len];
            converter
                .CopyPixels(std::ptr::null(), stride, &mut pixels)
                .ok()?;

            // Convert BGRA -> RGB8 directly for fast, lightweight JPEG output
            let mut rgb = Vec::with_capacity((dst_w as usize).checked_mul(dst_h as usize)?.checked_mul(3)?);
            for px in pixels.chunks_exact(4) {
                rgb.push(px[2]);
                rgb.push(px[1]);
                rgb.push(px[0]);
            }

            let mut jpeg_bytes = Vec::with_capacity(64 * 1024);
            image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg_bytes, 88)
                .encode(&rgb, dst_w, dst_h, image::ExtendedColorType::Rgb8)
                .ok()?;

            let b64 = base64::engine::general_purpose::STANDARD.encode(&jpeg_bytes);
            return Some((format!("data:image/jpeg;base64,{b64}"), orig_w, orig_h));
        }
    }

    #[cfg(not(windows))]
    {
        let _ = (path, max_edge);
        None
    }
}

pub fn is_screenshot_file(path: &Path) -> bool {
    let full_lower = path.to_string_lossy().replace('/', "\\").to_lowercase();
    for folder_marker in [
        "\\screenshots\\",
        "\\スクリーンショット\\",
        "\\스크린샷\\",
        "\\bildschirmfotos\\",
        "\\captures d",
        "\\屏幕截图\\",
        "\\螢幕擷取畫面\\",
    ] {
        if full_lower.contains(folder_marker) {
            return true;
        }
    }
    let name = path
        .file_name()
        .and_then(|s| s.to_str())
        .map(|s| s.to_lowercase())
        .unwrap_or_default();
    const PREFIXES: &[&str] = &[
        "screenshot",
        "screen shot",
        "screen recording",
        "スクリーンショット",
        "画面収録",
        "스크린샷",
        "화면 기록",
        "截圖",
        "螢幕截圖",
        "螢幕錄影",
        "截屏",
        "截图",
        "录屏",
        "bildschirmfoto",
        "bildschirmaufnahme",
        "capture d’écran",
        "capture d'écran",
        "enregistrement de",
        "captura de pantalla",
    ];
    PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Read installed software display names (Windows Uninstall Registry / macOS `/Applications`).
pub fn installed_application_names() -> Vec<String> {
    let mut apps = Vec::new();

    #[cfg(windows)]
    {
        use windows::core::{PCWSTR, PWSTR};
        use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_NO_MORE_ITEMS};
        use windows::Win32::System::Registry::{
            RegCloseKey, RegEnumKeyExW, RegOpenKeyExW, RegQueryValueExW, HKEY, HKEY_CURRENT_USER,
            HKEY_LOCAL_MACHINE, KEY_READ, KEY_WOW64_64KEY, REG_EXPAND_SZ, REG_SZ,
        };

        let roots: &[(HKEY, &str, bool)] = &[
            (
                HKEY_LOCAL_MACHINE,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
                true,
            ),
            (
                HKEY_LOCAL_MACHINE,
                "SOFTWARE\\WOW6432Node\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
                false,
            ),
            (
                HKEY_CURRENT_USER,
                "SOFTWARE\\Microsoft\\Windows\\CurrentVersion\\Uninstall",
                false,
            ),
        ];

        for &(root_key, sub_path, use_64_view) in roots {
            let sub_w: Vec<u16> = sub_path.encode_utf16().chain(std::iter::once(0)).collect();
            let mut hkey = HKEY::default();
            let sam = if use_64_view {
                KEY_READ | KEY_WOW64_64KEY
            } else {
                KEY_READ
            };
            if unsafe { RegOpenKeyExW(root_key, PCWSTR(sub_w.as_ptr()), 0, sam, &mut hkey) }
                .is_ok()
            {
                let mut idx = 0u32;
                while idx < 10_000 {
                    let mut name_buf = [0u16; 256];
                    let mut name_len = name_buf.len() as u32;
                    let res = unsafe {
                        RegEnumKeyExW(
                            hkey,
                            idx,
                            PWSTR(name_buf.as_mut_ptr()),
                            &mut name_len,
                            None,
                            PWSTR::null(),
                            None,
                            None,
                        )
                    };
                    if res == ERROR_NO_MORE_ITEMS {
                        break;
                    }
                    if res == ERROR_MORE_DATA {
                        idx += 1;
                        continue;
                    }
                    if res.is_err() {
                        break;
                    }
                    idx += 1;
                    let mut child = HKEY::default();
                    if unsafe {
                        RegOpenKeyExW(hkey, PCWSTR(name_buf.as_ptr()), 0, sam, &mut child)
                    }
                    .is_ok()
                    {
                        let val_name: Vec<u16> =
                            "DisplayName".encode_utf16().chain(std::iter::once(0)).collect();
                        let mut data_buf = [0u8; 512];
                        let mut data_len = data_buf.len() as u32;
                        let mut reg_type = REG_SZ;
                        if unsafe {
                            RegQueryValueExW(
                                child,
                                PCWSTR(val_name.as_ptr()),
                                None,
                                Some(&mut reg_type),
                                Some(data_buf.as_mut_ptr()),
                                Some(&mut data_len),
                            )
                        }
                        .is_ok()
                            && (reg_type == REG_SZ || reg_type == REG_EXPAND_SZ)
                        {
                            let bounded_len = (data_len as usize).min(data_buf.len());
                            let u16s: Vec<u16> = data_buf[..bounded_len]
                                .chunks_exact(2)
                                .map(|c| u16::from_le_bytes([c[0], c[1]]))
                                .collect();
                            let disp = String::from_utf16_lossy(&u16s)
                                .trim_matches('\0')
                                .trim()
                                .to_string();
                            if !disp.is_empty() {
                                apps.push(disp);
                            }
                        }
                        let _ = unsafe { RegCloseKey(child) };
                    }
                }
                let _ = unsafe { RegCloseKey(hkey) };
            }
        }
    }

    #[cfg(not(windows))]
    {
        if let Ok(rd) = std::fs::read_dir("/Applications") {
            for e in rd.flatten() {
                let name = e.file_name().to_string_lossy().to_string();
                if let Some(stem) = name.strip_suffix(".app") {
                    apps.push(stem.to_string());
                }
            }
        }
    }

    apps.sort();
    apps.dedup();
    apps
}

/// Detect which Windows processes are currently locking a file via Restart Manager API (`RmGetList`).
pub fn detect_locking_processes(path: &Path) -> Vec<String> {
    #[cfg(windows)]
    {
        use windows::core::{PCWSTR, PWSTR};
        use windows::Win32::Foundation::{ERROR_MORE_DATA, ERROR_SUCCESS};
        use windows::Win32::System::RestartManager::{
            RmEndSession, RmGetList, RmRegisterResources, RmStartSession, RM_PROCESS_INFO,
        };
        let mut session_handle: u32 = 0;
        let mut session_key = [0u16; 64];
        unsafe {
            if RmStartSession(&mut session_handle, 0, PWSTR(session_key.as_mut_ptr()))
                != ERROR_SUCCESS
            {
                return vec![];
            }
            let fs_path = to_windows_fs_path(path);
            let wide: Vec<u16> = fs_path
                .to_string_lossy()
                .encode_utf16()
                .chain(std::iter::once(0))
                .collect();
            let files = [PCWSTR(wide.as_ptr())];
            let mut names = Vec::new();
            if RmRegisterResources(session_handle, Some(&files), None, None) == ERROR_SUCCESS {
                let mut needed: u32 = 0;
                let mut count: u32 = 16;
                let mut infos = vec![RM_PROCESS_INFO::default(); count as usize];
                let mut reasons: u32 = 0;
                let mut status = RmGetList(
                    session_handle,
                    &mut needed,
                    &mut count,
                    Some(infos.as_mut_ptr()),
                    &mut reasons,
                );
                if status == ERROR_MORE_DATA && needed > 0 {
                    let resized = (needed as usize).min(64);
                    infos = vec![RM_PROCESS_INFO::default(); resized];
                    count = resized as u32;
                    status = RmGetList(
                        session_handle,
                        &mut needed,
                        &mut count,
                        Some(infos.as_mut_ptr()),
                        &mut reasons,
                    );
                }
                if status == ERROR_SUCCESS || status == ERROR_MORE_DATA {
                    for info in infos.into_iter().take(count as usize) {
                        let end = info
                            .strAppName
                            .iter()
                            .position(|&c| c == 0)
                            .unwrap_or(info.strAppName.len());
                        let app = String::from_utf16_lossy(&info.strAppName[..end])
                            .trim()
                            .to_string();
                        if !app.is_empty() && !names.contains(&app) {
                            names.push(app);
                        }
                    }
                }
            }
            let _ = RmEndSession(session_handle);
            return names;
        }
    }

    #[cfg(not(windows))]
    {
        let _ = path;
        vec![]
    }
}

pub fn list_directory_children(dir: &Path) -> Result<Vec<DirectoryEntry>, String> {
    let raw = dir.to_string_lossy();
    let b = raw.as_bytes();
    let normalized = if b.len() == 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
        PathBuf::from(format!("{raw}\\"))
    } else {
        dir.to_path_buf()
    };
    let rd = std::fs::read_dir(to_windows_fs_path(&normalized))
        .map_err(|e| format!("Cannot read folder: {e}"))?;
    let mut dirs = Vec::new();
    for entry in rd.flatten() {
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if !ft.is_dir() || ft.is_symlink() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') {
            continue;
        }
        let p = entry.path();
        if is_windows_reparse_junction_or_symlink(&p) {
            continue;
        }
        let lower = name.to_lowercase();
        if matches!(
            lower.as_str(),
            "$recycle.bin" | "system volume information" | "$winreagent"
        ) {
            continue;
        }
        // Use file_type() (zero extra stat syscalls on Windows) and cap scan so 50k-file folders never stall.
        let has_children = std::fs::read_dir(&p)
            .ok()
            .map(|it| {
                it.take(2_000).any(|c| {
                    c.ok()
                        .and_then(|ce| ce.file_type().ok())
                        .map(|cft| cft.is_dir() && !cft.is_symlink())
                        .unwrap_or(false)
                })
            })
            .unwrap_or(false);
        dirs.push(DirectoryEntry {
            name,
            path: p.to_string_lossy().to_string(),
            is_directory: true,
            has_children,
        });
    }
    dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(dirs)
}

/// 2-level recursive fuzzy directory search across seed folders (1:1 with macOS WorkbenchStore.searchArchiveDirectoriesSync).
pub fn search_directories(query: &str, seeds: &[String], max_depth: usize) -> Vec<DirectoryEntry> {
    let lower_q = query.trim().to_lowercase();
    if lower_q.is_empty() {
        return vec![];
    }
    let home = home_dir().to_string_lossy().to_lowercase();
    let mut seen: HashSet<String> = HashSet::new();
    let mut candidates: Vec<(DirectoryEntry, i32)> = Vec::new();
    let mut visited_dirs: usize = 0;

    fn consider(
        p: &Path,
        lower_q: &str,
        home: &str,
        depth_penalty: i32,
        seen: &mut HashSet<String>,
        candidates: &mut Vec<(DirectoryEntry, i32)>,
    ) {
        let p_str = p.to_string_lossy().to_string();
        let norm = p_str.to_lowercase();
        if !seen.insert(norm.clone()) {
            return;
        }
        let name = p
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or(&p_str)
            .to_string();
        let name_lower = name.to_lowercase();
        let rel = norm.replace(home, "~");

        let score = if name_lower == lower_q {
            120 - depth_penalty
        } else if name_lower.starts_with(lower_q) {
            95 - depth_penalty
        } else if name_lower.contains(lower_q) {
            75 - depth_penalty
        } else if rel.contains(lower_q) {
            50 - depth_penalty
        } else {
            return;
        };

        candidates.push((
            DirectoryEntry {
                name,
                path: p_str,
                is_directory: true,
                has_children: false,
            },
            score,
        ));
    }

    #[allow(clippy::too_many_arguments)]
    fn scan_children(
        dir: &Path,
        depth: usize,
        max_depth: usize,
        lower_q: &str,
        home: &str,
        seen: &mut HashSet<String>,
        candidates: &mut Vec<(DirectoryEntry, i32)>,
        visited_dirs: &mut usize,
    ) {
        if depth > max_depth || candidates.len() >= 120 || *visited_dirs >= 4_000 {
            return;
        }
        let Ok(rd) = std::fs::read_dir(to_windows_fs_path(dir)) else {
            return;
        };
        for entry in rd.flatten() {
            if candidates.len() >= 120 || *visited_dirs >= 4_000 {
                break;
            }
            let Ok(ft) = entry.file_type() else {
                continue;
            };
            if !ft.is_dir() || ft.is_symlink() {
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') {
                continue;
            }
            let lower_name = name.to_lowercase();
            if matches!(
                lower_name.as_str(),
                "node_modules"
                    | "appdata"
                    | "$recycle.bin"
                    | "system volume information"
                    | "windows"
                    | "program files"
                    | "program files (x86)"
                    | "programdata"
            ) {
                continue;
            }
            let p = entry.path();
            if is_windows_reparse_junction_or_symlink(&p) {
                continue;
            }
            *visited_dirs += 1;
            consider(&p, lower_q, home, (depth as i32) * 8, seen, candidates);
            if depth < max_depth {
                scan_children(
                    &p,
                    depth + 1,
                    max_depth,
                    lower_q,
                    home,
                    seen,
                    candidates,
                    visited_dirs,
                );
            }
        }
    }

    for seed in seeds {
        let trimmed = seed.trim();
        let sb = trimmed.as_bytes();
        let p = if sb.len() == 2 && sb[0].is_ascii_alphabetic() && sb[1] == b':' {
            PathBuf::from(format!("{trimmed}\\"))
        } else {
            PathBuf::from(trimmed)
        };
        if p.exists() && p.is_dir() {
            consider(&p, &lower_q, &home, 0, &mut seen, &mut candidates);
            scan_children(
                &p,
                1,
                max_depth,
                &lower_q,
                &home,
                &mut seen,
                &mut candidates,
                &mut visited_dirs,
            );
        }
    }

    candidates.sort_by(|a, b| {
        b.1.cmp(&a.1)
            .then_with(|| a.0.name.to_lowercase().cmp(&b.0.name.to_lowercase()))
    });
    candidates.into_iter().take(16).map(|(e, _)| e).collect()
}

pub fn create_folder(parent: &Path, name: &str) -> Result<DirectoryEntry, String> {
    let clean = name.trim();
    crate::actions::validate_windows_filename(clean)?;
    let parent_raw = parent.to_string_lossy();
    let pb = parent_raw.as_bytes();
    let normalized_parent = if pb.len() == 2 && pb[0].is_ascii_alphabetic() && pb[1] == b':' {
        PathBuf::from(format!("{parent_raw}\\"))
    } else {
        parent.to_path_buf()
    };
    let target = normalized_parent.join(clean);
    std::fs::create_dir_all(&target).map_err(|e| format!("Failed creating folder: {e}"))?;
    Ok(DirectoryEntry {
        name: clean.to_string(),
        path: target.to_string_lossy().to_string(),
        is_directory: true,
        has_children: false,
    })
}

pub fn reveal_in_file_manager(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        let normalized = to_windows_shell_path_str(path).replace('"', "");
        Command::new("explorer.exe")
            .raw_arg(format!("/select,\"{normalized}\""))
            .spawn()
            .map_err(|e| format!("Failed to open Explorer: {e}"))?;
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .args(["-R", &path.to_string_lossy()])
            .spawn()
            .map_err(|e| format!("Failed to reveal in Finder: {e}"))?;
        return Ok(());
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        if let Some(parent) = path.parent() {
            Command::new("xdg-open")
                .arg(parent)
                .spawn()
                .map_err(|e| format!("Failed to open file manager: {e}"))?;
        }
        Ok(())
    }
}

pub fn open_in_default_app(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Foundation::{HWND, RPC_E_CHANGED_MODE};
        use windows::Win32::System::Com::{
            CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE,
        };
        use windows::Win32::UI::Shell::ShellExecuteW;

        struct ComGuard(bool);
        impl Drop for ComGuard {
            fn drop(&mut self) {
                if self.0 {
                    unsafe {
                        CoUninitialize();
                    }
                }
            }
        }

        let verb: Vec<u16> = "open".encode_utf16().chain(std::iter::once(0)).collect();
        let shell_path = to_windows_shell_path_str(path);
        let file: Vec<u16> = shell_path
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            // ShellExecuteW requires COM STA for UWP apps (Photos, Media Player, Edge).
            let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE);
            let should_uninit = hr.is_ok();
            let _com_guard = ComGuard(should_uninit && hr != RPC_E_CHANGED_MODE);
            let res = ShellExecuteW(
                HWND::default(),
                PCWSTR(verb.as_ptr()),
                PCWSTR(file.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                windows::Win32::UI::WindowsAndMessaging::SHOW_WINDOW_CMD(5),
            );
            if (res.0 as isize) <= 32 {
                return Err("Failed to open file in default application".into());
            }
        }
        return Ok(());
    }
    #[cfg(target_os = "macos")]
    {
        Command::new("open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open file: {e}"))?;
        return Ok(());
    }
    #[cfg(all(not(windows), not(target_os = "macos")))]
    {
        Command::new("xdg-open")
            .arg(path)
            .spawn()
            .map_err(|e| format!("Failed to open file: {e}"))?;
        Ok(())
    }
}

fn normalize_tag_key(path: &str) -> String {
    #[cfg(windows)]
    {
        path.replace('/', "\\").to_lowercase()
    }
    #[cfg(not(windows))]
    {
        path.to_string()
    }
}

fn persist_tag_store_json(json: &str) {
    use std::io::Write;
    let lock = TAG_PERSIST_LOCK.get_or_init(|| Mutex::new(()));
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());

    let dir = app_data_dir();
    let p = dir.join("color_tags.json");
    let tmp = dir.join(format!(
        "color_tags.{}.{}.tmp",
        std::process::id(),
        uuid::Uuid::new_v4().simple()
    ));
    let wrote = (|| -> std::io::Result<()> {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(json.as_bytes())?;
        f.sync_all()?;
        Ok(())
    })();
    if wrote.is_err() {
        let _ = std::fs::remove_file(&tmp);
        return;
    }

    #[cfg(windows)]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::{
            MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH,
        };
        let src_w: Vec<u16> = to_windows_fs_path(&tmp)
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let dst_w: Vec<u16> = to_windows_fs_path(&p)
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        let mut replaced = false;
        for attempt in 0..3 {
            let ok = unsafe {
                MoveFileExW(
                    PCWSTR(src_w.as_ptr()),
                    PCWSTR(dst_w.as_ptr()),
                    MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
                )
                .is_ok()
            };
            if ok {
                replaced = true;
                break;
            }
            if attempt < 2 {
                std::thread::sleep(Duration::from_millis(25));
            }
        }
        if !replaced {
            let _ = std::fs::rename(&tmp, &p);
            let _ = std::fs::remove_file(&tmp);
        }
    }
    #[cfg(not(windows))]
    {
        if std::fs::rename(&tmp, &p).is_err() {
            let _ = std::fs::remove_file(&tmp);
        }
    }
}

fn tag_store() -> &'static Mutex<HashMap<String, Vec<String>>> {
    TAG_STORE.get_or_init(|| {
        let p = app_data_dir().join("color_tags.json");
        let raw_map: HashMap<String, Vec<String>> = std::fs::read_to_string(&p)
            .ok()
            .and_then(|s| serde_json::from_str(&s).ok())
            .unwrap_or_default();
        let mut normalized = HashMap::with_capacity(raw_map.len());
        for (k, v) in raw_map {
            normalized.insert(normalize_tag_key(&k), v);
        }
        Mutex::new(normalized)
    })
}

pub fn read_file_tags(path: &str) -> Vec<String> {
    let key = normalize_tag_key(path);
    tag_store()
        .lock()
        .ok()
        .and_then(|m| m.get(&key).cloned())
        .unwrap_or_default()
}

pub fn toggle_file_tag(path: &str, tag: &str) -> Vec<String> {
    let key = normalize_tag_key(path);
    let (result, json_opt) = {
        let mut guard = tag_store().lock().unwrap_or_else(|e| e.into_inner());
        let entry = guard.entry(key.clone()).or_default();
        if let Some(pos) = entry.iter().position(|t| t == tag) {
            entry.remove(pos);
        } else {
            entry.push(tag.to_string());
        }
        let result = entry.clone();
        if entry.is_empty() {
            guard.remove(&key);
        }
        (result, serde_json::to_string_pretty(&*guard).ok())
    };
    if let Some(json) = json_opt {
        persist_tag_store_json(&json);
    }
    result
}

/// Migrate color tags when a file is renamed or moved to another directory.
pub fn migrate_file_tag(old_path: &str, new_path: &str) {
    let old_key = normalize_tag_key(old_path);
    let new_key = normalize_tag_key(new_path);
    if old_key == new_key {
        return;
    }
    let json_opt = {
        let mut guard = tag_store().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(tags) = guard.remove(&old_key) {
            if !tags.is_empty() {
                guard.insert(new_key, tags);
                serde_json::to_string_pretty(&*guard).ok()
            } else {
                None
            }
        } else {
            None
        }
    };
    if let Some(json) = json_opt {
        persist_tag_store_json(&json);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bgra_dib_unpremultiplies_pargb_and_handles_opaque_and_straight() {
        // 1. Premultiplied PARGB32: 50% translucent white (B=128, G=128, R=128, A=128) + transparent (0,0,0,0)
        let mut pargb = vec![128, 128, 128, 128, 0, 0, 0, 0, 50, 100, 200, 255];
        bgra_dib_to_straight_rgba(&mut pargb);
        assert_eq!(&pargb[0..4], &[255, 255, 255, 128]);
        assert_eq!(&pargb[4..8], &[0, 0, 0, 0]);
        assert_eq!(&pargb[8..12], &[200, 100, 50, 255]);

        // 2. Opaque DIB with all-zero alpha channel -> alpha promoted to 255
        let mut opaque = vec![10, 20, 30, 0, 40, 50, 60, 0];
        bgra_dib_to_straight_rgba(&mut opaque);
        assert_eq!(&opaque[0..4], &[30, 20, 10, 255]);
        assert_eq!(&opaque[4..8], &[60, 50, 40, 255]);

        // 3. Already straight alpha (R > A proves unpremultiplied) -> channels preserved
        let mut straight = vec![50, 100, 255, 128];
        bgra_dib_to_straight_rgba(&mut straight);
        assert_eq!(&straight[0..4], &[255, 100, 50, 128]);
    }

    #[test]
    fn windows_path_helpers_handle_long_and_shell_paths() {
        assert_eq!(
            to_extended_windows_path_impl("C:/Users/Alice/test.txt"),
            PathBuf::from("C:\\Users\\Alice\\test.txt")
        );
        let long_drive = format!("C:/Users/Alice/{}/file.pdf", "a".repeat(250));
        let ext_drive = to_extended_windows_path_impl(&long_drive);
        assert!(ext_drive.to_string_lossy().starts_with("\\\\?\\C:\\"));

        let long_unc = format!("//server/share/{}/file.pdf", "b".repeat(250));
        let ext_unc = to_extended_windows_path_impl(&long_unc);
        assert!(ext_unc
            .to_string_lossy()
            .starts_with("\\\\?\\UNC\\server\\share\\"));

        assert_eq!(
            normalize_shell_path_impl("\\\\?\\C:\\Users\\Alice\\doc.pdf"),
            "C:\\Users\\Alice\\doc.pdf"
        );
        assert_eq!(
            normalize_shell_path_impl("\\\\?\\UNC\\srv\\share\\doc.pdf"),
            "\\\\srv\\share\\doc.pdf"
        );
    }
}
