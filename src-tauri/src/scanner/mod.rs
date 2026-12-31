use crate::models::{
    file_ext_lower, CloudSyncStatus, ComparisonGroup, ComparisonGroupKind, FileCategory, FileItem,
    FileStatus, LineageHint, ScanFileType, ScanProgress, ScanRequest, ScanResult,
};
use crate::parsers::international::find_matching_installed_app;
use crate::platform;
use jwalk::{Parallelism, WalkDir};
use rayon::prelude::*;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Instant, UNIX_EPOCH};

/// Dedicated Rayon thread pool for `jwalk` directory scans so background SHA-256 / dHash
/// comparison analysis can NEVER trigger `jwalk::Error::ThreadpoolBusy` on rescan.
fn scanner_thread_pool() -> Option<Arc<rayon::ThreadPool>> {
    static POOL: OnceLock<Option<Arc<rayon::ThreadPool>>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism()
            .map(|n| n.get().clamp(2, 8))
            .unwrap_or(4);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .stack_size(4 * 1024 * 1024)
            .thread_name(|i| format!("peeksort-scan-{i}"))
            .build()
            .ok()
            .map(Arc::new)
    })
    .clone()
}

/// Separate dedicated Rayon thread pool for comparison analysis (SHA-256 / perceptual dHash).
fn comparison_thread_pool() -> Option<Arc<rayon::ThreadPool>> {
    static POOL: OnceLock<Option<Arc<rayon::ThreadPool>>> = OnceLock::new();
    POOL.get_or_init(|| {
        let threads = std::thread::available_parallelism()
            .map(|n| (n.get() / 2).clamp(2, 6))
            .unwrap_or(2);
        rayon::ThreadPoolBuilder::new()
            .num_threads(threads)
            .stack_size(4 * 1024 * 1024)
            .thread_name(|i| format!("peeksort-cmp-{i}"))
            .build()
            .ok()
            .map(Arc::new)
    })
    .clone()
}

const PROTECTED_DIRS: &[&str] = &[
    ".git",
    "node_modules",
    ".svn",
    ".hg",
    ".build",
    ".venv",
    "venv",
    "pods",
    "deriveddata",
    "__pycache__",
    ".swiftpm",
    ".gradle",
    ".cargo",
    ".rustup",
    ".trash",
    "backups.backupdb",
    "$recycle.bin",
    "system volume information",
    "$winreagent",
    "$windows.~bt",
    "$windows.~ws",
    "program files",
    "program files (x86)",
    "programdata",
];

const PROTECTED_PACKAGE_EXTS: &[&str] = &[
    "app",
    "bundle",
    "framework",
    "xcodeproj",
    "xcworkspace",
    "photoslibrary",
    "appex",
    "kext",
    "plugin",
    "vmwarevm",
    "pvm",
    "utm",
    "sparsebundle",
    "sparseimage",
    "musiclibrary",
    "tvlibrary",
    "fcpbundle",
];

/// Compiled whitelist exclusion rules (1:1 port of macOS CompiledExclusionRules):
/// Supports ~/path prefixes, absolute paths, *.ext wildcards, exact names, parenthetical note stripping, and " / " or "," compound rules.
#[derive(Debug, Clone)]
pub struct CompiledExclusionRules {
    path_prefixes: Vec<String>,
    exact_names: HashSet<String>,
    suffixes: Vec<String>,
}

impl CompiledExclusionRules {
    pub fn compile(patterns: &[String], home: &Path) -> Self {
        let home_norm = normalize_path_lower(&home.to_string_lossy());
        let mut path_prefixes = Vec::new();
        let mut exact_names = HashSet::new();
        let mut suffixes = Vec::new();

        for raw in patterns {
            let stripped = strip_parenthetical_notes(raw);
            let stripped = stripped.trim();
            if stripped.is_empty() {
                continue;
            }
            let is_path_like = stripped.starts_with("~/")
                || stripped.starts_with("~\\")
                || stripped == "~"
                || stripped.starts_with('/')
                || (stripped.len() >= 2 && stripped.as_bytes()[1] == b':');

            let tokens: Vec<String> = if is_path_like {
                vec![stripped.to_string()]
            } else {
                stripped
                    .replace(" / ", ",")
                    .split(',')
                    .map(|s| s.trim().to_string())
                    .filter(|s| !s.is_empty())
                    .collect()
            };

            for token in tokens {
                if token == "~" {
                    path_prefixes.push(home_norm.clone());
                } else if let Some(rest) = token.strip_prefix("~/").or_else(|| token.strip_prefix("~\\")) {
                    let expanded = format!(
                        "{}/{}",
                        home_norm.trim_end_matches('/'),
                        rest.replace('\\', "/").trim_matches('/')
                    );
                    path_prefixes.push(expanded.to_lowercase());
                } else if token.starts_with('/') || (token.len() >= 2 && token.as_bytes()[1] == b':') {
                    path_prefixes.push(normalize_path_lower(&token));
                } else if let Some(ext) = token.strip_prefix("*.") {
                    if !ext.is_empty() {
                        suffixes.push(format!(".{}", ext.to_lowercase()));
                    }
                } else if let Some(suf) = token.strip_prefix('*') {
                    if !suf.is_empty() {
                        suffixes.push(suf.to_lowercase());
                    }
                } else {
                    exact_names.insert(token.to_lowercase());
                }
            }
        }

        Self {
            path_prefixes,
            exact_names,
            suffixes,
        }
    }

    pub fn matches(&self, path: &Path) -> bool {
        let path_norm = normalize_path_lower(&path.to_string_lossy());
        for prefix in &self.path_prefixes {
            if path_norm == *prefix || path_norm.starts_with(&format!("{prefix}/")) {
                return true;
            }
        }
        let lower_name = path
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_lowercase())
            .unwrap_or_default();
        if self.exact_names.contains(&lower_name) {
            return true;
        }
        for suf in &self.suffixes {
            if lower_name.ends_with(suf) {
                return true;
            }
        }
        false
    }
}

fn normalize_path_lower(p: &str) -> String {
    p.replace('\\', "/").trim_end_matches('/').to_lowercase()
}

fn strip_parenthetical_notes(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut depth = 0usize;
    for ch in raw.chars() {
        if ch == '(' || ch == '（' {
            depth += 1;
        } else if ch == ')' || ch == '）' {
            depth = depth.saturating_sub(1);
        } else if depth == 0 {
            out.push(ch);
        }
    }
    out
}

/// Fast multi-threaded directory scanner + lineage annotation.
/// Runs fast version-series detection immediately; heavy SHA-256 & dHash can run via `analyze_comparisons` or inline.
pub fn run_scan<F>(
    request: &ScanRequest,
    cancel_flag: Arc<AtomicBool>,
    installed_apps: &[String],
    mut on_progress: F,
) -> ScanResult
where
    F: FnMut(ScanProgress),
{
    let started = Instant::now();
    let home = platform::home_dir();
    let home_appdata = normalize_path_lower(&home.join("AppData").to_string_lossy());
    let home_library = normalize_path_lower(&home.join("Library").to_string_lossy());
    let home_apps = normalize_path_lower(&home.join("Applications").to_string_lossy());
    let cloud_drives = platform::refresh_cloud_drives_cache(&home);
    let im_apps = platform::detect_im_apps(&home);
    let mut skipped_subtrees: Vec<String> = Vec::new();
    if request.mode == crate::models::ScanMode::FullDisk {
        if !request.include_cloud_drives {
            for drive in &cloud_drives {
                skipped_subtrees.push(normalize_path_lower(&drive.path));
            }
        }
        if !request.include_im {
            for app in &im_apps {
                skipped_subtrees.push(normalize_path_lower(&app.path));
            }
        }
    }

    let enabled_types: HashSet<ScanFileType> = request.enabled_types.iter().copied().collect();
    let custom_exts: HashSet<String> = request
        .custom_extensions
        .iter()
        .map(|s| s.trim().trim_start_matches(['.', '*']).to_lowercase())
        .filter(|s| !s.is_empty())
        .collect();
    let exclusions = CompiledExclusionRules::compile(&request.excluded_patterns, &home);
    let min_bytes = request.min_size_mb.saturating_mul(1024 * 1024);

    let roots = resolve_scan_roots(request);
    let mut items: Vec<FileItem> = Vec::new();
    let mut seen_paths: HashSet<String> = HashSet::new();
    let mut unreadable_roots: Vec<String> = Vec::new();
    let mut unreadable_seen: HashSet<String> = HashSet::new();
    let mut dir_siblings_dirs: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut dir_siblings_files: HashMap<String, HashMap<String, String>> = HashMap::new();
    let mut scanned_bytes: u64 = 0;
    let mut recent_trail: Vec<String> = Vec::with_capacity(4);
    let mut last_emit = Instant::now();

    for root in &roots {
        if cancel_flag.load(Ordering::Relaxed) {
            break;
        }
        let normalized_root = normalize_scan_root_str(root);
        let raw_root = PathBuf::from(&normalized_root);
        let root_path = if raw_root.is_file() {
            raw_root
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or(raw_root)
        } else {
            raw_root
        };
        if exclusions.matches(&root_path) {
            continue;
        }
        if !root_path.exists() || std::fs::read_dir(&root_path).is_err() {
            let s = root_path.to_string_lossy().to_string();
            if unreadable_seen.insert(s.to_lowercase()) {
                unreadable_roots.push(s);
            }
            continue;
        }
        let root_norm = normalize_path_lower(&root_path.to_string_lossy());
        let skip_home_sys_dirs = !(root_norm == home_appdata
            || root_norm.starts_with(&format!("{home_appdata}/"))
            || root_norm == home_library
            || root_norm.starts_with(&format!("{home_library}/")));

        let root_name = root_path
            .file_name()
            .and_then(|s| s.to_str())
            .map(|s| s.to_string())
            .unwrap_or_else(|| {
                let trimmed = normalized_root.trim_end_matches(['\\', '/']);
                if trimmed.is_empty() {
                    normalized_root.clone()
                } else {
                    trimmed.to_string()
                }
            });

        let build_walker = |parallelism: Parallelism| {
            let excl_clone = exclusions.clone();
            let appdata_c = home_appdata.clone();
            let library_c = home_library.clone();
            let apps_c = home_apps.clone();
            let skipped_subtrees_c = skipped_subtrees.clone();
            let cancel_c = cancel_flag.clone();
            WalkDir::new(&root_path)
                .parallelism(parallelism)
                .max_depth(64)
                .skip_hidden(true)
                .follow_links(false)
                .process_read_dir(move |depth, _path, _state, children| {
                    // Abort parallel directory reads immediately when the user switches folders or cancels.
                    if cancel_c.load(Ordering::Relaxed) {
                        children.clear();
                        return;
                    }
                    // Never filter out the explicitly requested scan root itself (depth == None).
                    // On Windows, NTFS volume roots such as `C:\` and `D:\` ALWAYS carry
                    // FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM (0x16), which would otherwise
                    // discard the root before reading a single child.
                    if depth.is_none() {
                        return;
                    }
                    children.retain(|entry_res| {
                        let Ok(entry) = entry_res else { return true };
                        let ft = entry.file_type();
                        if ft.is_symlink() {
                            return false;
                        }
                        let p = entry.path();
                        let is_dir = ft.is_dir();
                        let name_lower = entry.file_name().to_string_lossy().to_lowercase();
                        if is_system_junk_name(&name_lower)
                            || is_windows_hidden_or_system(&p, is_dir)
                        {
                            return false;
                        }
                        if is_dir {
                            if platform::is_windows_reparse_junction_or_symlink(&p) {
                                return false;
                            }
                            if PROTECTED_DIRS.contains(&name_lower.as_str())
                                || is_windows_drive_root_system_dir(&p, &name_lower)
                            {
                                return false;
                            }
                            if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
                                if PROTECTED_PACKAGE_EXTS.contains(&ext.to_lowercase().as_str()) {
                                    return false;
                                }
                            }
                            let pn = normalize_path_lower(&p.to_string_lossy());
                            if skip_home_sys_dirs
                                && (pn == appdata_c || pn == library_c || pn == apps_c)
                            {
                                return false;
                            }
                            if skipped_subtrees_c
                                .iter()
                                .any(|sub| pn == *sub || pn.starts_with(&format!("{sub}/")))
                            {
                                return false;
                            }
                            if excl_clone.matches(&p) {
                                return false;
                            }
                            // Protect Git repositories from being dismantled (1:1 with macOS FastDirectoryScanner)
                            if p.join(".git").exists() {
                                return false;
                            }
                        }
                        true
                    });
                })
        };

        if !cancel_flag.load(Ordering::Relaxed) {
            on_progress(ScanProgress {
                scanned_items: items.len(),
                scanned_bytes,
                current_root_name: root_name.clone(),
                latest_file_name: String::new(),
                recent_trail: recent_trail.clone(),
            });
            last_emit = Instant::now();
        }

        let preferred_parallelism = scanner_thread_pool()
            .map(|pool| Parallelism::RayonExistingPool {
                pool,
                busy_timeout: None,
            })
            .unwrap_or(Parallelism::Serial);
        let walker = build_walker(preferred_parallelism)
            .try_into_iter()
            .unwrap_or_else(|_| build_walker(Parallelism::Serial).into_iter());

        for entry_res in walker {
            if cancel_flag.load(Ordering::Relaxed) {
                break;
            }
            let entry = match entry_res {
                Ok(e) => e,
                Err(err) => {
                    if err
                        .io_error()
                        .map(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
                        .unwrap_or(false)
                        && unreadable_roots.len() < 64
                    {
                        if let Some(p) = err.path() {
                            let s = p.to_string_lossy().to_string();
                            if unreadable_seen.insert(s.to_lowercase()) {
                                unreadable_roots.push(s);
                            }
                        }
                    }
                    continue;
                }
            };
            let path = entry.path();
            let file_name = entry.file_name().to_string_lossy().to_string();
            let ft = entry.file_type();

            if ft.is_dir() {
                if let Some(ref err) = entry.read_children_error {
                    if err
                        .io_error()
                        .map(|io| io.kind() == std::io::ErrorKind::PermissionDenied)
                        .unwrap_or(false)
                        && unreadable_roots.len() < 64
                    {
                        let s = path.to_string_lossy().to_string();
                        if unreadable_seen.insert(s.to_lowercase()) {
                            unreadable_roots.push(s);
                        }
                    }
                }
                if let Some(parent) = path.parent() {
                    let p_key = parent.to_string_lossy().to_string();
                    dir_siblings_dirs
                        .entry(p_key)
                        .or_default()
                        .insert(file_name.to_lowercase(), file_name);
                }
                continue;
            }

            if !ft.is_file() {
                continue;
            }

            if exclusions.matches(&path) {
                continue;
            }

            if let Some(parent) = path.parent() {
                let p_key = parent.to_string_lossy().to_string();
                dir_siblings_files
                    .entry(p_key)
                    .or_default()
                    .insert(file_name.to_lowercase(), file_name.clone());
            }

            let path_str = path.to_string_lossy().to_string();
            if !seen_paths.insert(path_str.to_lowercase()) {
                continue;
            }

            let meta = match entry.metadata() {
                Ok(m) => m,
                Err(_) => continue,
            };
            let size_bytes = meta.len();
            if size_bytes < min_bytes {
                continue;
            }

            let ext = file_ext_lower(&path);
            let category = FileCategory::from_extension(&ext);
            let scan_type = ScanFileType::from_category(category);

            let matches_type = enabled_types.contains(&scan_type)
                || (!ext.is_empty() && custom_exts.contains(&ext));
            if !matches_type {
                continue;
            }

            let modified_at = meta
                .modified()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0);
            let last_opened_at = meta
                .accessed()
                .ok()
                .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64);

            let parent_dir = path.parent().unwrap_or_else(|| Path::new(""));
            let parent_path = parent_dir.to_string_lossy().to_string();
            let parent_name = parent_dir
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or(&parent_path)
                .to_string();
            let relative_breadcrumb = make_breadcrumb(parent_dir, &root_path, &root_name);

            let (cloud_provider, cloud_status) =
                platform::detect_cloud_status_with_meta(&path, Some(&meta), &cloud_drives);
            // Never open NTFS Alternate Data Streams on CloudOnly placeholders during scan.
            let download_origin = if cloud_status == CloudSyncStatus::CloudOnly {
                None
            } else {
                platform::read_download_origin(&path)
            };
            let is_screenshot = matches!(category, FileCategory::Image | FileCategory::Video)
                && platform::is_screenshot_file(&path);
            let tags = platform::read_file_tags(&path_str);

            scanned_bytes = scanned_bytes.saturating_add(size_bytes);
            if recent_trail.len() >= 3 {
                recent_trail.remove(0);
            }
            recent_trail.push(file_name.clone());

            items.push(FileItem {
                id: uuid::Uuid::new_v4().to_string(),
                path: path_str,
                name: file_name.clone(),
                extension: ext,
                parent_path,
                parent_name,
                relative_breadcrumb,
                size_bytes,
                modified_at,
                last_opened_at,
                category,
                status: FileStatus::Pending,
                is_screenshot,
                download_origin,
                cloud_provider,
                cloud_status,
                tags,
                lineage_hint: None,
                group_id: None,
                is_recommended_keep: false,
            });

            if last_emit.elapsed().as_millis() >= 80 && !cancel_flag.load(Ordering::Relaxed) {
                on_progress(ScanProgress {
                    scanned_items: items.len(),
                    scanned_bytes,
                    current_root_name: root_name.clone(),
                    latest_file_name: file_name,
                    recent_trail: recent_trail.clone(),
                });
                last_emit = Instant::now();
            }
        }
    }

    // Attach lineage hints (extracted archive, exported PDF, RAW+JPG pair, already-installed EXE/MSI)
    attach_lineage_hints(
        &mut items,
        &dir_siblings_dirs,
        &dir_siblings_files,
        installed_apps,
    );

    // Skip synchronous SHA-256 / perceptual dHash during initial scan so the workbench opens instantaneously;
    // frontend invokes `analyze_comparisons` asynchronously right after scan and after destructive mutations.
    let groups = Vec::new();

    // Default sort: largest first
    items.sort_by(|a, b| b.size_bytes.cmp(&a.size_bytes));

    ScanResult {
        items,
        groups,
        total_bytes: scanned_bytes,
        scanned_roots: roots,
        unreadable_roots,
        duration_ms: started.elapsed().as_millis() as u64,
    }
}

fn is_system_junk_name(lower: &str) -> bool {
    matches!(
        lower,
        "desktop.ini"
            | "thumbs.db"
            | "ntuser.dat"
            | "ntuser.ini"
            | "$winreagent"
            | "$recycle.bin"
            | "system volume information"
            | "pagefile.sys"
            | "hiberfil.sys"
            | "swapfile.sys"
            | ".ds_store"
    )
}

fn normalize_scan_root_str(raw: &str) -> String {
    let trimmed = raw.trim();
    let bytes = trimmed.as_bytes();
    // On Windows, a bare drive specifier like "C:" refers to that drive's current working
    // directory rather than the volume root "C:\". Always expand "C:" -> "C:\".
    if bytes.len() == 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return format!("{trimmed}\\");
    }
    trimmed.to_string()
}

fn is_windows_drive_root_system_dir(path: &Path, name_lower: &str) -> bool {
    let raw = path.to_string_lossy();
    let norm_owned = raw.replace('/', "\\");
    let norm = norm_owned.strip_prefix("\\\\?\\").unwrap_or(&norm_owned);
    let bytes = norm.as_bytes();
    let is_at_drive_root = bytes.len() > 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && bytes[2] == b'\\'
        && !norm[3..].contains('\\');
    if !is_at_drive_root {
        return false;
    }
    matches!(
        name_lower,
        "windows"
            | "program files"
            | "program files (x86)"
            | "programdata"
            | "recovery"
            | "boot"
            | "config.msi"
            | "msocache"
            | "documents and settings"
            | "recycler"
            | "onedrivetemp"
    )
}

fn is_windows_hidden_or_system(path: &Path, is_dir: bool) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_HIDDEN: u32 = 0x0000_0002;
        const FILE_ATTRIBUTE_SYSTEM: u32 = 0x0000_0004;
        if let Ok(meta) = std::fs::symlink_metadata(path) {
            let attrs = meta.file_attributes();
            // On Windows, visible user directories with custom icons / desktop.ini often carry
            // FILE_ATTRIBUTE_SYSTEM (via PathMakeSystemFolderW / `attrib +s`) without being hidden.
            // Skip hidden directories (all OS hidden dirs like $Recycle.Bin, Recovery, Boot,
            // System Volume Information carry HIDDEN), and skip hidden OR system files.
            if is_dir {
                return (attrs & FILE_ATTRIBUTE_HIDDEN) != 0;
            }
            return (attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM)) != 0;
        }
    }
    let _ = (path, is_dir);
    false
}

/// On-demand / re-runnable comparison analysis (Exact SHA-256 Duplicates + Version Series + Perceptual dHash Similar Images).
/// Runs inside a dedicated thread pool so heavy hashing/image decoding never starves `jwalk` rescans.
pub fn analyze_comparisons(
    mut items: Vec<FileItem>,
    cancel_flag: Arc<AtomicBool>,
) -> Vec<ComparisonGroup> {
    if let Some(pool) = comparison_thread_pool() {
        pool.install(|| analyze_comparisons_internal(&mut items, &cancel_flag))
    } else {
        analyze_comparisons_internal(&mut items, &cancel_flag)
    }
}

fn analyze_comparisons_internal(
    items: &mut [FileItem],
    cancel_flag: &AtomicBool,
) -> Vec<ComparisonGroup> {
    let mut groups = Vec::new();
    let mut assigned_ids: HashSet<String> = HashSet::new();

    if !cancel_flag.load(Ordering::Relaxed) {
        groups.extend(detect_exact_duplicates(items, &mut assigned_ids, cancel_flag));
    }
    if !cancel_flag.load(Ordering::Relaxed) {
        groups.extend(detect_version_series(items, &mut assigned_ids));
    }
    if !cancel_flag.load(Ordering::Relaxed) {
        groups.extend(detect_similar_images(items, &mut assigned_ids, cancel_flag));
    }

    groups.sort_by(|a, b| b.reclaimable_bytes.cmp(&a.reclaimable_bytes));
    groups
}

fn make_breadcrumb(dir: &Path, root: &Path, root_name: &str) -> String {
    if let Ok(rel) = dir.strip_prefix(root) {
        let parts: Vec<String> = rel
            .components()
            .filter_map(|c| c.as_os_str().to_str().map(|s| s.to_string()))
            .collect();
        if parts.is_empty() {
            return root_name.to_string();
        }
        return format!("{root_name} › {}", parts.join(" › "));
    }
    root_name.to_string()
}

fn resolve_scan_roots(req: &ScanRequest) -> Vec<String> {
    // When explicit roots were provided or the user selected CustomFolder mode, never silently
    // fall back to Downloads/Desktop if the target folders do not exist — pass them through so
    // `run_scan` reports them in `unreadable_roots`.
    if !req.roots.is_empty() || req.mode == crate::models::ScanMode::CustomFolder {
        let mut explicit: Vec<String> = req
            .roots
            .iter()
            .filter_map(|r| {
                let normalized = normalize_scan_root_str(r);
                if normalized.is_empty() {
                    return None;
                }
                let p = Path::new(&normalized);
                if p.exists() && p.is_file() {
                    p.parent().map(|parent| parent.to_string_lossy().to_string())
                } else if !p.exists() && p.extension().is_some() {
                    // If the user dragged a single file as a custom root and later deleted it,
                    // continue scanning its parent folder instead of failing with unreadable_roots.
                    if let Some(parent) = p.parent().filter(|d| d.is_dir()) {
                        Some(parent.to_string_lossy().to_string())
                    } else {
                        Some(normalized)
                    }
                } else {
                    Some(normalized)
                }
            })
            .collect();
        explicit.sort();
        explicit.dedup();
        return explicit;
    }
    let env = platform::discover_environment();
    let mut roots = Vec::new();
    match req.mode {
        crate::models::ScanMode::FullDisk => {
            roots.push(env.home_dir.clone());
            if req.include_im {
                for app in env.im_apps {
                    roots.push(app.path);
                }
            }
            if req.include_cloud_drives {
                for drive in env.cloud_drives {
                    roots.push(drive.path);
                }
            }
            if req.include_external_volumes {
                roots.extend(env.external_volumes);
            }
        }
        crate::models::ScanMode::AllPresets => {
            for p in env.presets {
                roots.extend(p.paths);
            }
        }
        crate::models::ScanMode::Preset | crate::models::ScanMode::CustomFolder => {
            for p in env.presets {
                if p.id == "downloads" || p.id == "desktop" {
                    roots.extend(p.paths);
                }
            }
        }
    }
    roots.sort();
    roots.dedup();
    roots
}

fn attach_lineage_hints(
    items: &mut [FileItem],
    dir_siblings_dirs: &HashMap<String, HashMap<String, String>>,
    dir_siblings_files: &HashMap<String, HashMap<String, String>>,
    installed_apps: &[String],
) {
    for item in items.iter_mut() {
        let stem = Path::new(&item.name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        if stem.is_empty() {
            continue;
        }

        // 1. Archive already extracted into a same-named sibling DIRECTORY
        if item.category == FileCategory::Archive {
            if let Some(dirs) = dir_siblings_dirs.get(&item.parent_path) {
                if let Some(actual_name) = dirs.get(&stem) {
                    let full = Path::new(&item.parent_path)
                        .join(actual_name)
                        .to_string_lossy()
                        .to_string();
                    item.lineage_hint = Some(LineageHint {
                        kind: "extractedArchive".into(),
                        related_name: actual_name.clone(),
                        related_path: Some(full),
                    });
                    continue;
                }
            }
        }

        // 2. PDF exported from nearby Word/PPT/HWP/Pages/Keynote/ODT
        if item.extension == "pdf" {
            if let Some(files) = dir_siblings_files.get(&item.parent_path) {
                for src_ext in ["docx", "doc", "pptx", "ppt", "hwpx", "hwp", "pages", "key", "odt"] {
                    let cand = format!("{stem}.{src_ext}");
                    if let Some(actual_name) = files.get(&cand) {
                        let full = Path::new(&item.parent_path)
                            .join(actual_name)
                            .to_string_lossy()
                            .to_string();
                        item.lineage_hint = Some(LineageHint {
                            kind: "exportedPDF".into(),
                            related_name: actual_name.clone(),
                            related_path: Some(full),
                        });
                        break;
                    }
                }
            }
        }

        // 3. Camera RAW paired with developed JPG/HEIC in same directory
        if matches!(
            item.extension.as_str(),
            "raw" | "dng" | "cr2" | "cr3" | "nef" | "arw" | "orf" | "raf" | "rw2" | "pef" | "srw"
        ) {
            if let Some(files) = dir_siblings_files.get(&item.parent_path) {
                for jpg_ext in ["jpg", "jpeg", "heic", "heif", "hif"] {
                    let cand = format!("{stem}.{jpg_ext}");
                    if let Some(actual_name) = files.get(&cand) {
                        let full = Path::new(&item.parent_path)
                            .join(actual_name)
                            .to_string_lossy()
                            .to_string();
                        item.lineage_hint = Some(LineageHint {
                            kind: "rawJpgPair".into(),
                            related_name: actual_name.clone(),
                            related_path: Some(full),
                        });
                        break;
                    }
                }
            }
        }

        // 4. Windows/macOS Installer already installed on this machine
        if item.category == FileCategory::Installer {
            if let Some(app_name) = find_matching_installed_app(&stem, installed_apps) {
                item.lineage_hint = Some(LineageHint {
                    kind: "alreadyInstalled".into(),
                    related_name: app_name,
                    related_path: None,
                });
            }
        }
    }
}

/// Smart keep-priority score (1:1 port of macOS ExactDuplicateDetector.keepPriorityScore):
/// Prefers organized folders (Documents/Pictures/Videos/Music > Desktop > Downloads > IM caches)
/// and penalizes duplicate copy suffixes like `(1)`, `副本`, `copy`, `- 2`.
fn keep_priority_score(item: &FileItem) -> i32 {
    let lower_path = item.path.replace('\\', "/").to_lowercase();
    let stem = Path::new(&item.name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .to_lowercase();
    let mut score = 100i32;

    if lower_path.contains("/documents/")
        || lower_path.contains("/pictures/")
        || lower_path.contains("/videos/")
        || lower_path.contains("/movies/")
        || lower_path.contains("/music/")
    {
        score += 30;
    } else if lower_path.contains("/desktop/") {
        score += 10;
    } else if lower_path.contains("/downloads/") {
        score -= 10;
    }

    for im_marker in [
        "wechat files",
        "xwechat_files",
        "com.tencent.",
        "larkshell",
        "dingtalk",
        "whatsapp",
        "kakaotalk",
        "line/data",
        "telegram desktop",
        "slack",
        "content.outlook",
        "mail downloads",
    ] {
        if lower_path.contains(im_marker) {
            score -= 35;
            break;
        }
    }

    if has_copy_suffix(&stem) {
        score -= 25;
    }

    score -= (item.name.len() as i32 / 12).min(15);
    score
}

fn has_copy_suffix(stem: &str) -> bool {
    let trimmed = stem.trim();
    if let Some(idx) = trimmed.rfind('(') {
        if let Some(inner) = trimmed
            .strip_suffix(')')
            .and_then(|s| s.get(idx + 1..))
        {
            if inner.chars().all(|c| c.is_ascii_digit() || c == ' ') {
                return true;
            }
        }
    }
    for kw in ["copy", "副本", "拷贝", "복사본", "사본", "コピー", "kopie", "copie"] {
        if trimmed.ends_with(kw)
            || trimmed
                .trim_end_matches(|c: char| c.is_ascii_digit())
                .trim_end()
                .ends_with(kw)
        {
            return true;
        }
    }
    if let Some(pos) = trimmed.rfind('-') {
        if let Some(tail) = trimmed.get(pos + 1..).map(str::trim) {
            if !tail.is_empty() && tail.len() <= 2 && tail.chars().all(|c| c.is_ascii_digit()) {
                return true;
            }
        }
    }
    false
}

/// 3-stage cross-directory SHA-256 exact duplicate detector (with <=128KB short-circuit & cancel checks).
fn detect_exact_duplicates(
    items: &mut [FileItem],
    assigned_ids: &mut HashSet<String>,
    cancel_flag: &AtomicBool,
) -> Vec<ComparisonGroup> {
    const EDGE_CHUNK: u64 = 65_536;
    let mut by_size: HashMap<u64, Vec<usize>> = HashMap::new();
    for (idx, item) in items.iter().enumerate() {
        if item.size_bytes > 0 && item.cloud_status != CloudSyncStatus::CloudOnly {
            by_size.entry(item.size_bytes).or_default().push(idx);
        }
    }

    let size_candidates: Vec<usize> = by_size
        .into_values()
        .filter(|v| v.len() >= 2)
        .flatten()
        .collect();

    // Stage 2: Partial hash in parallel (covers entire file for <= 128 KB)
    let partial_hashes: Vec<(usize, Option<[u8; 32]>)> = size_candidates
        .par_iter()
        .map(|&idx| {
            if cancel_flag.load(Ordering::Relaxed) {
                return (idx, None);
            }
            let h = partial_sha256(Path::new(&items[idx].path), items[idx].size_bytes);
            (idx, h)
        })
        .collect();

    if cancel_flag.load(Ordering::Relaxed) {
        return vec![];
    }

    let mut by_partial: HashMap<([u8; 32], u64), Vec<usize>> = HashMap::new();
    for (idx, hash_opt) in partial_hashes {
        if let Some(h) = hash_opt {
            by_partial
                .entry((h, items[idx].size_bytes))
                .or_default()
                .push(idx);
        }
    }

    let mut final_buckets: Vec<Vec<usize>> = Vec::new();
    let mut need_full: Vec<usize> = Vec::new();

    for ((_, sz), bucket) in by_partial {
        if bucket.len() < 2 {
            continue;
        }
        if sz <= EDGE_CHUNK * 2 {
            // <= 128KB already fully hashed in Stage 2!
            final_buckets.push(bucket);
        } else {
            need_full.extend(bucket);
        }
    }

    // Stage 3: Full streaming SHA-256 in parallel for > 128KB collisions only
    if !need_full.is_empty() && !cancel_flag.load(Ordering::Relaxed) {
        let full_hashes: Vec<(usize, Option<[u8; 32]>)> = need_full
            .par_iter()
            .map(|&idx| {
                if cancel_flag.load(Ordering::Relaxed) {
                    return (idx, None);
                }
                (idx, full_sha256(Path::new(&items[idx].path), cancel_flag))
            })
            .collect();

        let mut by_full: HashMap<[u8; 32], Vec<usize>> = HashMap::new();
        for (idx, hash_opt) in full_hashes {
            if let Some(h) = hash_opt {
                by_full.entry(h).or_default().push(idx);
            }
        }
        for bucket in by_full.into_values().filter(|v| v.len() >= 2) {
            final_buckets.push(bucket);
        }
    }

    let mut groups = Vec::new();
    for mut sorted in final_buckets {
        sorted.sort_by(|&a, &b| {
            let sa = keep_priority_score(&items[a]);
            let sb = keep_priority_score(&items[b]);
            sb.cmp(&sa)
                .then_with(|| {
                    Path::new(&items[a].path)
                        .components()
                        .count()
                        .cmp(&Path::new(&items[b].path).components().count())
                })
                .then_with(|| items[a].modified_at.cmp(&items[b].modified_at))
        });

        let group_id = format!("dup-{}", uuid::Uuid::new_v4().simple());
        let keep_idx = sorted[0];
        let keep_id = items[keep_idx].id.clone();
        let title = items[keep_idx].name.clone();
        let reclaimable = items[keep_idx]
            .size_bytes
            .saturating_mul((sorted.len() as u64).saturating_sub(1));

        let mut item_ids = Vec::with_capacity(sorted.len());
        for (pos, &idx) in sorted.iter().enumerate() {
            items[idx].group_id = Some(group_id.clone());
            items[idx].is_recommended_keep = pos == 0;
            assigned_ids.insert(items[idx].id.clone());
            item_ids.push(items[idx].id.clone());
        }

        groups.push(ComparisonGroup {
            id: group_id,
            kind: ComparisonGroupKind::ExactDuplicate,
            title,
            item_ids,
            recommended_keep_id: keep_id,
            reclaimable_bytes: reclaimable,
        });
    }

    groups
}

/// Multi-version office document series detector (restricted to Document | Spreadsheet, 1:1 with macOS).
fn detect_version_series(
    items: &mut [FileItem],
    assigned_ids: &mut HashSet<String>,
) -> Vec<ComparisonGroup> {
    let mut buckets: HashMap<(String, String, String), Vec<usize>> = HashMap::new();
    for (idx, item) in items.iter().enumerate() {
        if assigned_ids.contains(&item.id) {
            continue;
        }
        if !matches!(item.category, FileCategory::Document | FileCategory::Spreadsheet) {
            continue;
        }
        let stem = Path::new(&item.name)
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        let normalized = normalize_version_stem(stem);
        if normalized.chars().count() < 2 {
            continue;
        }
        buckets
            .entry((item.parent_path.clone(), normalized, item.extension.clone()))
            .or_default()
            .push(idx);
    }

    let mut groups = Vec::new();
    for ((_, norm_name, _), mut indices) in buckets {
        if indices.len() < 2 {
            continue;
        }
        indices.sort_by(|&a, &b| {
            items[b]
                .modified_at
                .cmp(&items[a].modified_at)
                .then_with(|| items[b].size_bytes.cmp(&items[a].size_bytes))
        });
        let group_id = format!("ver-{}", uuid::Uuid::new_v4().simple());
        let keep_idx = indices[0];
        let keep_id = items[keep_idx].id.clone();
        let reclaimable: u64 = indices[1..]
            .iter()
            .fold(0u64, |acc, &i| acc.saturating_add(items[i].size_bytes));

        let mut item_ids = Vec::with_capacity(indices.len());
        for (pos, &idx) in indices.iter().enumerate() {
            items[idx].group_id = Some(group_id.clone());
            items[idx].is_recommended_keep = pos == 0;
            assigned_ids.insert(items[idx].id.clone());
            item_ids.push(items[idx].id.clone());
        }

        groups.push(ComparisonGroup {
            id: group_id,
            kind: ComparisonGroupKind::VersionSeries,
            title: norm_name,
            item_ids,
            recommended_keep_id: keep_id,
            reclaimable_bytes: reclaimable,
        });
    }
    groups
}

/// Pure local, zero-AI perceptual dHash (64-bit) visual similarity + 30s burst fallback clustering.
fn detect_similar_images(
    items: &mut [FileItem],
    assigned_ids: &mut HashSet<String>,
    cancel_flag: &AtomicBool,
) -> Vec<ComparisonGroup> {
    let mut image_indices: Vec<usize> = items
        .iter()
        .enumerate()
        .filter(|(_, it)| {
            !assigned_ids.contains(&it.id)
                && it.category == FileCategory::Image
                && it.cloud_status != CloudSyncStatus::CloudOnly
                && it.size_bytes <= 40 * 1024 * 1024
        })
        .map(|(i, _)| i)
        .collect();

    // Sort newest first, cap at 160 (matching macOS WorkbenchStore.swift:1485)
    image_indices.sort_by(|&a, &b| items[b].modified_at.cmp(&items[a].modified_at));
    image_indices.truncate(160);

    if image_indices.len() < 2 {
        return vec![];
    }

    // Only cluster images with valid perceptual dHash (never cluster undecodable HEIC/RAW blindly by timestamp)
    let hashed: Vec<(usize, u64)> = image_indices
        .par_iter()
        .filter_map(|&idx| {
            if cancel_flag.load(Ordering::Relaxed) {
                return None;
            }
            let can_decode = matches!(
                items[idx].extension.as_str(),
                "jpg" | "jpeg" | "png" | "webp" | "bmp" | "gif" | "tif" | "tiff"
            );
            if !can_decode {
                return None;
            }
            compute_dhash64(Path::new(&items[idx].path)).map(|h| (idx, h))
        })
        .collect();

    if cancel_flag.load(Ordering::Relaxed) || hashed.len() < 2 {
        return vec![];
    }

    let mut visited = vec![false; hashed.len()];
    let mut groups = Vec::new();

    for i in 0..hashed.len() {
        if visited[i] {
            continue;
        }
        let mut cluster = vec![hashed[i].0];
        visited[i] = true;
        for j in (i + 1)..hashed.len() {
            if visited[j] {
                continue;
            }
            if (hashed[i].1 ^ hashed[j].1).count_ones() <= 6 {
                visited[j] = true;
                cluster.push(hashed[j].0);
            }
        }

        if cluster.len() >= 2 {
            cluster.sort_by(|&a, &b| {
                items[b]
                    .size_bytes
                    .cmp(&items[a].size_bytes)
                    .then_with(|| items[b].modified_at.cmp(&items[a].modified_at))
            });
            let group_id = format!("sim-{}", uuid::Uuid::new_v4().simple());
            let keep_idx = cluster[0];
            let keep_id = items[keep_idx].id.clone();
            let title = items[keep_idx].name.clone();
            let reclaimable: u64 = cluster[1..]
                .iter()
                .fold(0u64, |acc, &idx| acc.saturating_add(items[idx].size_bytes));

            let mut item_ids = Vec::with_capacity(cluster.len());
            for (pos, &idx) in cluster.iter().enumerate() {
                items[idx].group_id = Some(group_id.clone());
                items[idx].is_recommended_keep = pos == 0;
                assigned_ids.insert(items[idx].id.clone());
                item_ids.push(items[idx].id.clone());
            }

            groups.push(ComparisonGroup {
                id: group_id,
                kind: ComparisonGroupKind::SimilarImage,
                title,
                item_ids,
                recommended_keep_id: keep_id,
                reclaimable_bytes: reclaimable,
            });
        }
    }

    groups
}

fn compute_dhash64(path: &Path) -> Option<u64> {
    let fs_path = platform::to_windows_fs_path(path);
    let mut reader = image::ImageReader::open(&fs_path).ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode().ok()?;
    let gray = img
        .resize_exact(9, 8, image::imageops::FilterType::Triangle)
        .to_luma8();
    let mut hash: u64 = 0;
    let mut bit = 0;
    for y in 0..8 {
        for x in 0..8 {
            let left = gray.get_pixel(x, y)[0];
            let right = gray.get_pixel(x + 1, y)[0];
            if left > right {
                hash |= 1u64 << bit;
            }
            bit += 1;
        }
    }
    Some(hash)
}

fn partial_sha256(path: &Path, size: u64) -> Option<[u8; 32]> {
    let mut f = File::open(platform::to_windows_fs_path(path)).ok()?;
    let mut hasher = Sha256::new();
    hasher.update(size.to_le_bytes());
    let chunk = 65_536usize;
    let mut buf = vec![0u8; chunk];

    if size <= (chunk as u64) * 2 {
        let mut full = Vec::with_capacity((size as usize).min(chunk * 2));
        (&mut f)
            .take((chunk as u64) * 2 + 1)
            .read_to_end(&mut full)
            .ok()?;
        hasher.update(&full);
    } else {
        let n = f.read(&mut buf).ok()?;
        hasher.update(&buf[..n]);
        let tail_start = size.saturating_sub(chunk as u64);
        f.seek(SeekFrom::Start(tail_start)).ok()?;
        let m = f.read(&mut buf).ok()?;
        hasher.update(&buf[..m]);
    }
    Some(hasher.finalize().into())
}

fn full_sha256(path: &Path, cancel_flag: &AtomicBool) -> Option<[u8; 32]> {
    let mut f = File::open(platform::to_windows_fs_path(path)).ok()?;
    let mut hasher = Sha256::new();
    // Heap-allocate 256 KB buffer so Windows 1 MB thread stacks are never pressured.
    let mut buf = vec![0u8; 262_144];
    loop {
        if cancel_flag.load(Ordering::Relaxed) {
            return None;
        }
        let n = f.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Some(hasher.finalize().into())
}

fn normalize_version_stem(stem: &str) -> String {
    let mut s = stem.trim().to_lowercase();
    const KEYWORDS: &[&str] = &[
        // EN
        "final", "draft", "copy", "backup", "edited", "updated", "revised",
        // JA
        "最終版", "最終", "確定版", "確定", "修正版", "修正", "最新版", "提出用", "確認用",
        "下書き", "コピー", "控え", "案",
        // KO
        "진짜최종", "최종본", "최종", "수정본", "수정", "사본", "초안", "백업", "완료",
        "완성본", "완성",
        // ZH-Hant / ZH-Hans
        "终稿", "終稿", "定稿", "定案", "修改版", "修改", "副本", "複本", "备份", "備份",
        "草稿", "最终版", "终版",
        // DE / FR / ES
        "endfassung", "entwurf", "kopie", "korrektur", "définitif", "definitif", "brouillon",
        "copie", "borrador", "copia",
    ];

    loop {
        let prev = s.clone();
        // Strip trailing "(1)", " (2)"
        if let Some(idx) = s.rfind('(') {
            if let Some(inner) = s.strip_suffix(')').and_then(|st| st.get(idx + 1..)) {
                if inner.chars().all(|c| c.is_ascii_digit() || c == ' ') {
                    if let Some(prefix) = s.get(..idx) {
                        s = prefix
                            .trim_end_matches(|c: char| {
                                c.is_whitespace() || c == '_' || c == '-' || c == '.'
                            })
                            .to_string();
                    }
                }
            }
        }
        // Strip trailing digits attached to version keywords (e.g. final2, 修正2, rev3)
        let without_digits = s.trim_end_matches(|c: char| c.is_ascii_digit());
        for kw in KEYWORDS {
            if let Some(stripped) = without_digits.strip_suffix(kw) {
                if stripped.is_empty()
                    || stripped.ends_with(|c: char| {
                        c.is_whitespace() || c == '_' || c == '-' || c == '.'
                    })
                {
                    s = stripped
                        .trim_end_matches(|c: char| {
                            c.is_whitespace() || c == '_' || c == '-' || c == '.'
                        })
                        .to_string();
                    break;
                }
            }
        }
        // Strip trailing _v12 / -v3.1 / _rev2 / _20260101
        if let Some(pos) = s.rfind(|c: char| c == '_' || c == '-' || c == ' ' || c == '.') {
            if let Some(tail) = s.get(pos + 1..) {
                let is_ver = tail
                    .strip_prefix('v')
                    .map(|rest| !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit() || c == '.'))
                    .unwrap_or(false)
                    || tail
                        .strip_prefix("rev")
                        .map(|rest| rest.chars().all(|c| c.is_ascii_digit()))
                        .unwrap_or(false)
                    || (tail.len() == 8
                        && tail.starts_with("20")
                        && tail.chars().all(|c| c.is_ascii_digit()));
                if is_ver {
                    if let Some(prefix) = s.get(..pos) {
                        s = prefix
                            .trim_end_matches(|c: char| {
                                c.is_whitespace() || c == '_' || c == '-' || c == '.'
                            })
                            .to_string();
                    }
                }
            }
        }
        if s == prev {
            break;
        }
    }
    s.trim_matches(|c: char| c.is_whitespace() || c == '_' || c == '-' || c == '.')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_multilingual_version_stems() {
        assert_eq!(normalize_version_stem("Q3_Report_v1"), "q3_report");
        assert_eq!(normalize_version_stem("Q3_Report_final (2)"), "q3_report");
        assert_eq!(normalize_version_stem("合同_最终版"), "合同");
        assert_eq!(normalize_version_stem("企画書_最終"), "企画書");
        assert_eq!(normalize_version_stem("보고서_진짜최종"), "보고서");
        assert_eq!(normalize_version_stem("Vertrag_Endfassung"), "vertrag");
        assert_eq!(normalize_version_stem("Bilan_Definitif_v4"), "bilan");
    }

    #[test]
    fn compiled_exclusion_rules_match_files_and_paths_accurately() {
        let home = PathBuf::from("/Users/test");
        let rules = CompiledExclusionRules::compile(
            &[
                "~/Projects (Code)".into(),
                "*.log".into(),
                "bin".into(),
            ],
            &home,
        );
        assert!(rules.matches(Path::new("/Users/test/Projects/app")));
        assert!(rules.matches(Path::new("/Users/test/Downloads/debug.log")));
        assert!(rules.matches(Path::new("/Users/test/bin")));
        // Must NOT false-positive substring match "cabin" for exclusion "bin"!
        assert!(!rules.matches(Path::new("/Users/test/Documents/cabin")));
    }

    #[test]
    fn keep_priority_prefers_documents_over_downloads_copy() {
        let doc = FileItem {
            id: "1".into(),
            path: "/Users/me/Documents/Report.pdf".into(),
            name: "Report.pdf".into(),
            extension: "pdf".into(),
            parent_path: "/Users/me/Documents".into(),
            parent_name: "Documents".into(),
            relative_breadcrumb: "Documents".into(),
            size_bytes: 1000,
            modified_at: 100,
            last_opened_at: None,
            category: FileCategory::Document,
            status: FileStatus::Pending,
            is_screenshot: false,
            download_origin: None,
            cloud_provider: None,
            cloud_status: CloudSyncStatus::Local,
            tags: vec![],
            lineage_hint: None,
            group_id: None,
            is_recommended_keep: false,
        };
        let dl_copy = FileItem {
            id: "2".into(),
            path: "/Users/me/Downloads/Report (1).pdf".into(),
            name: "Report (1).pdf".into(),
            parent_path: "/Users/me/Downloads".into(),
            parent_name: "Downloads".into(),
            relative_breadcrumb: "Downloads".into(),
            modified_at: 200,
            ..doc.clone()
        };
        assert!(keep_priority_score(&doc) > keep_priority_score(&dl_copy));
    }

    #[test]
    fn normalizes_bare_windows_drive_roots() {
        assert_eq!(normalize_scan_root_str("C:"), "C:\\");
        assert_eq!(normalize_scan_root_str("d:"), "d:\\");
        assert_eq!(normalize_scan_root_str("C:\\"), "C:\\");
        assert_eq!(normalize_scan_root_str("C:\\Users\\Alice"), "C:\\Users\\Alice");
        assert_eq!(normalize_scan_root_str("/Users/Alice"), "/Users/Alice");
    }

    #[test]
    fn protects_windows_system_dirs_only_at_drive_root() {
        assert!(is_windows_drive_root_system_dir(
            Path::new("C:\\Windows"),
            "windows"
        ));
        assert!(is_windows_drive_root_system_dir(
            Path::new("C:\\Recovery"),
            "recovery"
        ));
        assert!(is_windows_drive_root_system_dir(
            Path::new("D:\\Program Files"),
            "program files"
        ));
        assert!(is_windows_drive_root_system_dir(
            Path::new("\\\\?\\C:\\Windows"),
            "windows"
        ));
        assert!(!is_windows_drive_root_system_dir(
            Path::new("C:\\Users\\Alice\\Documents\\Windows"),
            "windows"
        ));
        assert!(!is_windows_drive_root_system_dir(
            Path::new("C:\\Users\\Alice\\Desktop\\Recovery"),
            "recovery"
        ));
    }

    #[test]
    fn run_scan_does_not_drop_explicit_root_matching_hidden_or_protected_filters() {
        let parent = tempfile::tempdir().unwrap();
        // Root directory whose own name would be filtered if process_read_dir filtered depth == None
        let root = parent.path().join(".hidden_volume_root");
        std::fs::create_dir_all(root.join("Users/Alice")).unwrap();
        std::fs::create_dir_all(root.join("node_modules/pkg")).unwrap();
        std::fs::write(root.join("Users/Alice/photo.png"), b"png-bytes").unwrap();
        std::fs::write(root.join("node_modules/pkg/ignored.png"), b"ignored").unwrap();

        let req = ScanRequest {
            mode: crate::models::ScanMode::CustomFolder,
            roots: vec![root.to_string_lossy().to_string()],
            enabled_types: vec![ScanFileType::Images],
            custom_extensions: vec![],
            excluded_patterns: vec![],
            min_size_mb: 0,
            include_im: false,
            include_external_volumes: false,
            include_cloud_drives: false,
        };
        let res = run_scan(&req, Arc::new(AtomicBool::new(false)), &[], |_| {});
        assert_eq!(res.items.len(), 1);
        assert_eq!(res.items[0].name, "photo.png");
    }

    #[test]
    fn custom_folder_with_missing_root_reports_unreadable_without_fallback() {
        let missing = "/nonexistent/peeksort_test_folder_does_not_exist_12345";
        let req = ScanRequest {
            mode: crate::models::ScanMode::CustomFolder,
            roots: vec![missing.into()],
            enabled_types: vec![ScanFileType::Images],
            custom_extensions: vec![],
            excluded_patterns: vec![],
            min_size_mb: 0,
            include_im: false,
            include_external_volumes: false,
            include_cloud_drives: false,
        };
        let res = run_scan(&req, Arc::new(AtomicBool::new(false)), &[], |_| {});
        assert!(res.items.is_empty());
        assert_eq!(res.unreadable_roots, vec![missing.to_string()]);
    }

    #[test]
    fn deleted_dropped_single_file_root_rescans_parent_directory() {
        let dir = tempfile::tempdir().unwrap();
        let deleted_file = dir.path().join("removed.png");
        let remaining_file = dir.path().join("kept.png");
        std::fs::write(&remaining_file, b"png-bytes").unwrap();
        let req = ScanRequest {
            mode: crate::models::ScanMode::CustomFolder,
            roots: vec![deleted_file.to_string_lossy().to_string()],
            enabled_types: vec![ScanFileType::Images],
            custom_extensions: vec![],
            excluded_patterns: vec![],
            min_size_mb: 0,
            include_im: false,
            include_external_volumes: false,
            include_cloud_drives: false,
        };
        let res = run_scan(&req, Arc::new(AtomicBool::new(false)), &[], |_| {});
        assert!(res.unreadable_roots.is_empty());
        assert_eq!(res.items.len(), 1);
        assert_eq!(res.items[0].name, "kept.png");
    }

    #[test]
    fn rescan_succeeds_even_when_global_rayon_pool_is_saturated() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("a.png"), b"png-a").unwrap();
        std::fs::write(dir.path().join("b.png"), b"png-b").unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        let stop_bg = stop.clone();
        let n_global = rayon::current_num_threads();
        let started = Arc::new(std::sync::Barrier::new(n_global + 1));
        for _ in 0..n_global {
            let stop_c = stop_bg.clone();
            let started_c = started.clone();
            rayon::spawn(move || {
                started_c.wait();
                while !stop_c.load(Ordering::Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(10));
                }
            });
        }
        started.wait();

        let req = ScanRequest {
            mode: crate::models::ScanMode::CustomFolder,
            roots: vec![dir.path().to_string_lossy().to_string()],
            enabled_types: vec![ScanFileType::Images],
            custom_extensions: vec![],
            excluded_patterns: vec![],
            min_size_mb: 0,
            include_im: false,
            include_external_volumes: false,
            include_cloud_drives: false,
        };
        let res = run_scan(&req, Arc::new(AtomicBool::new(false)), &[], |_| {});
        stop.store(true, Ordering::Relaxed);
        assert_eq!(res.items.len(), 2);
    }
}
