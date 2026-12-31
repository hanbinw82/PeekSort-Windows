use crate::models::{
    EmptyTrashResult, FileStatus, RevertResult, UndoActionType, UndoRecord, UndoTransaction,
};
use crate::platform;
use std::path::{Path, PathBuf};

#[derive(Debug, Default)]
pub struct FileActionService {
    undo_stack: Vec<UndoTransaction>,
    history_log: Vec<UndoTransaction>,
}

#[derive(Debug, Clone)]
pub struct TrashInputItem {
    pub id: String,
    pub path: String,
    pub previous_status: FileStatus,
    pub size_bytes: u64,
}

impl FileActionService {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn history(&self) -> Vec<UndoTransaction> {
        self.history_log.clone()
    }

    pub fn history_len(&self) -> usize {
        self.history_log.len()
    }

    pub fn latest_history_transaction(&self) -> Option<&UndoTransaction> {
        self.history_log.first()
    }

    pub fn active_undo_count(&self) -> usize {
        self.undo_stack.iter().filter(|t| !t.is_reverted).count()
    }

    pub fn active_trashed_item_count(&self) -> usize {
        self.history_log
            .iter()
            .filter(|t| !t.is_reverted && t.is_trash_action())
            .map(|t| t.records.len())
            .sum()
    }

    /// Safe move to OS Recycle Bin / Trash with atomic undo tracking & partial-batch safety.
    pub fn trash_items(
        &mut self,
        items: &[TrashInputItem],
        action_type: UndoActionType,
        summary: String,
    ) -> Result<UndoTransaction, String> {
        let mut records = Vec::with_capacity(items.len());
        let mut first_err: Option<String> = None;

        for item in items {
            let src = PathBuf::from(&item.path);
            let src_fs = platform::to_windows_fs_path(&src);
            if !src_fs.exists() {
                first_err = Some(format!("ERR:FILE_NOT_FOUND:{}", item.path));
                break;
            }
            match move_to_os_recycle_bin(&src) {
                Ok((resulting_path, info_path)) => {
                    records.push(UndoRecord {
                        item_id: item.id.clone(),
                        original_path: item.path.clone(),
                        resulting_path,
                        recycle_info_path: info_path,
                        previous_status: item.previous_status,
                        size_bytes: item.size_bytes,
                    });
                }
                Err(e) => {
                    first_err = Some(e);
                    break;
                }
            }
        }

        // Partial-batch safety: if earlier items succeeded before an error, commit them to undo history so zero files are orphaned!
        if !records.is_empty() {
            let tx = UndoTransaction {
                id: uuid::Uuid::new_v4().to_string(),
                action_type,
                summary,
                records,
                timestamp: chrono::Utc::now().timestamp(),
                is_reverted: false,
            };
            self.undo_stack.push(tx.clone());
            self.history_log.insert(0, tx.clone());
            if let Some(err) = first_err {
                return Err(err);
            }
            return Ok(tx);
        }

        Err(first_err.unwrap_or_else(|| "ERR:FILE_NOT_FOUND".into()))
    }

    /// Single or batch archive move (supports cross-volume copy+verify+delete, partial-batch safety & tag migration).
    pub fn archive_items(
        &mut self,
        items: &[TrashInputItem],
        destination_dir: &Path,
        summary: String,
    ) -> Result<UndoTransaction, String> {
        if !destination_dir.exists() {
            std::fs::create_dir_all(destination_dir)
                .map_err(|e| format!("Failed creating destination folder: {e}"))?;
        }
        let dest_dir_norm = normalize_dir_for_compare(destination_dir);
        let mut records = Vec::with_capacity(items.len());
        let mut first_err: Option<String> = None;
        let mut skipped_same_dir = 0usize;

        for item in items {
            let src = PathBuf::from(&item.path);
            let Some(file_name) = src.file_name() else {
                first_err = Some("ERR:INVALID_FILENAME".to_string());
                break;
            };
            if let Some(parent) = src.parent() {
                if normalize_dir_for_compare(parent) == dest_dir_norm {
                    skipped_same_dir += 1;
                    continue;
                }
            }
            let dest = unique_destination_path(destination_dir, file_name);
            match move_file_cross_volume(&src, &dest) {
                Ok(()) => {
                    let dest_str = dest.to_string_lossy().to_string();
                    platform::migrate_file_tag(&item.path, &dest_str);
                    records.push(UndoRecord {
                        item_id: item.id.clone(),
                        original_path: item.path.clone(),
                        resulting_path: Some(dest_str),
                        recycle_info_path: None,
                        previous_status: item.previous_status,
                        size_bytes: item.size_bytes,
                    });
                }
                Err(e) => {
                    first_err = Some(e);
                    break;
                }
            }
        }

        if !records.is_empty() {
            let tx = UndoTransaction {
                id: uuid::Uuid::new_v4().to_string(),
                action_type: UndoActionType::ArchiveMove,
                summary,
                records,
                timestamp: chrono::Utc::now().timestamp(),
                is_reverted: false,
            };
            self.undo_stack.push(tx.clone());
            self.history_log.insert(0, tx.clone());
            if let Some(err) = first_err {
                return Err(err);
            }
            return Ok(tx);
        }

        if first_err.is_none() && skipped_same_dir > 0 {
            return Err("ERR:ALREADY_IN_DESTINATION".into());
        }

        Err(first_err.unwrap_or_else(|| "ERR:FILE_NOT_FOUND".into()))
    }

    /// In-place rename with Windows filename validation & NTFS case-only rename support.
    pub fn rename_item(
        &mut self,
        item: &TrashInputItem,
        new_name: &str,
    ) -> Result<(UndoTransaction, String), String> {
        let trimmed = new_name.trim();
        validate_windows_filename(trimmed)?;

        let src = PathBuf::from(&item.path);
        let parent = src
            .parent()
            .ok_or_else(|| "ERR:INVALID_FILENAME".to_string())?;
        let dest = parent.join(trimmed);

        let src_str = src.to_string_lossy();
        let dest_str = dest.to_string_lossy();
        if src_str == dest_str {
            return Err("ERR:SAME_NAME".into());
        }
        let is_case_only_rename = src_str.to_lowercase() == dest_str.to_lowercase();
        if !is_case_only_rename && dest.exists() {
            return Err(format!("ERR:DEST_EXISTS:{trimmed}"));
        }

        if is_case_only_rename {
            // Two-step hop ensures reliable case-only rename across Windows NTFS & case-insensitive FS
            let hop = parent.join(format!(".ck_ren_{}", uuid::Uuid::new_v4().simple()));
            move_file_cross_volume(&src, &hop)?;
            if let Err(err) = move_file_cross_volume(&hop, &dest) {
                let _ = move_file_cross_volume(&hop, &src);
                return Err(err);
            }
        } else {
            move_file_cross_volume(&src, &dest)?;
        }

        let new_path_str = dest.to_string_lossy().to_string();
        platform::migrate_file_tag(&item.path, &new_path_str);
        let tx = UndoTransaction {
            id: uuid::Uuid::new_v4().to_string(),
            action_type: UndoActionType::Rename,
            summary: format!("Rename → {trimmed}"),
            records: vec![UndoRecord {
                item_id: item.id.clone(),
                original_path: item.path.clone(),
                resulting_path: Some(new_path_str.clone()),
                recycle_info_path: None,
                previous_status: item.previous_status,
                size_bytes: item.size_bytes,
            }],
            timestamp: chrono::Utc::now().timestamp(),
            is_reverted: false,
        };
        self.undo_stack.push(tx.clone());
        self.history_log.insert(0, tx.clone());
        Ok((tx, new_path_str))
    }

    /// Atomic `Z` undo of the most recent active transaction.
    pub fn undo_last(&mut self) -> Result<Option<RevertResult>, String> {
        let target_id = self
            .undo_stack
            .iter()
            .rev()
            .find(|t| !t.is_reverted)
            .map(|t| t.id.clone());
        match target_id {
            Some(id) => self.revert_transaction(&id).map(Some),
            None => Ok(None),
        }
    }

    /// Restore a specific trashed item by locating its active trash transaction (1:1 with macOS restoreTrashedItem).
    /// When the item belongs to a multi-item batch trash transaction, restores ONLY that single item
    /// and leaves the remaining items in the batch transaction untouched.
    pub fn restore_trashed_item(&mut self, item_id: &str) -> Result<Option<RevertResult>, String> {
        let found = self
            .history_log
            .iter()
            .find(|t| {
                !t.is_reverted
                    && t.is_trash_action()
                    && t.records.iter().any(|r| r.item_id == item_id)
            })
            .map(|t| (t.id.clone(), t.records.len(), t.summary.clone()));

        let Some((tx_id, record_count, tx_summary)) = found else {
            return Ok(None);
        };

        if record_count <= 1 {
            return self.revert_transaction(&tx_id).map(Some);
        }

        let mut rec = self
            .history_log
            .iter()
            .find(|t| t.id == tx_id)
            .and_then(|t| t.records.iter().find(|r| r.item_id == item_id))
            .cloned()
            .ok_or_else(|| "ERR:TX_NOT_FOUND".to_string())?;

        let was_restored = restore_single_record(&mut rec, UndoActionType::TrashSingle, true)?;

        // Remove only this item from the original batch transaction in both history_log & undo_stack.
        for t in &mut self.history_log {
            if t.id == tx_id {
                t.records.retain(|r| r.item_id != item_id);
                if t.records.is_empty() {
                    t.is_reverted = true;
                }
            }
        }
        for t in &mut self.undo_stack {
            if t.id == tx_id {
                t.records.retain(|r| r.item_id != item_id);
                if t.records.is_empty() {
                    t.is_reverted = true;
                }
            }
        }

        let restored_count = usize::from(was_restored);
        let missing_count = usize::from(!was_restored);
        let restored_item_ids = if was_restored {
            vec![rec.item_id.clone()]
        } else {
            Vec::new()
        };

        let single_tx = UndoTransaction {
            id: uuid::Uuid::new_v4().to_string(),
            action_type: UndoActionType::TrashSingle,
            summary: tx_summary,
            records: vec![rec],
            timestamp: chrono::Utc::now().timestamp(),
            is_reverted: true,
        };

        Ok(Some(RevertResult {
            transaction: single_tx,
            restored_count,
            missing_count,
            restored_item_ids,
        }))
    }

    /// Revert a specific transaction by ID (restores files back to original paths).
    pub fn revert_transaction(&mut self, tx_id: &str) -> Result<RevertResult, String> {
        let mut updated_tx = self
            .history_log
            .iter()
            .find(|t| t.id == tx_id && !t.is_reverted)
            .cloned()
            .ok_or_else(|| "ERR:TX_NOT_FOUND".to_string())?;

        let action_type = updated_tx.action_type;
        let is_trash = updated_tx.is_trash_action();

        let mut restored = 0usize;
        let mut missing = 0usize;
        let mut restored_item_ids: Vec<String> = Vec::new();
        let mut failed_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut first_err: Option<String> = None;

        for rec in updated_tx.records.iter_mut().rev() {
            match restore_single_record(rec, action_type, is_trash) {
                Ok(true) => {
                    restored += 1;
                    restored_item_ids.push(rec.item_id.clone());
                }
                Ok(false) => {
                    missing += 1;
                }
                Err(e) => {
                    if first_err.is_none() {
                        first_err = Some(e);
                    }
                    failed_ids.insert(rec.item_id.clone());
                }
            }
        }

        if failed_ids.is_empty() {
            updated_tx.is_reverted = true;
            for t in &mut self.undo_stack {
                if t.id == tx_id {
                    t.is_reverted = true;
                    t.records = updated_tx.records.clone();
                }
            }
            for t in &mut self.history_log {
                if t.id == tx_id {
                    t.is_reverted = true;
                    t.records = updated_tx.records.clone();
                }
            }
            return Ok(RevertResult {
                transaction: updated_tx,
                restored_count: restored,
                missing_count: missing,
                restored_item_ids,
            });
        }

        // If nothing succeeded at all, return the error without altering transaction history.
        if restored == 0 && missing == 0 {
            return Err(first_err.unwrap_or_else(|| "ERR:RESTORE_FAILED".into()));
        }

        // Partial restore: keep ONLY the un-restored failed records active so they can be retried,
        // while returning the handled records so the frontend stays consistent with disk.
        for t in &mut self.undo_stack {
            if t.id == tx_id {
                t.records.retain(|r| failed_ids.contains(&r.item_id));
            }
        }
        for t in &mut self.history_log {
            if t.id == tx_id {
                t.records.retain(|r| failed_ids.contains(&r.item_id));
            }
        }

        updated_tx
            .records
            .retain(|r| !failed_ids.contains(&r.item_id));
        updated_tx.is_reverted = true;

        Ok(RevertResult {
            transaction: updated_tx,
            restored_count: restored,
            missing_count: missing,
            restored_item_ids,
        })
    }

    /// Safety guarantee: ONLY permanently delete items moved to Recycle Bin by PeekSort in this session.
    /// NEVER calls SHEmptyRecycleBin or touches user's other Recycle Bin items!
    pub fn empty_peeksort_trash(&mut self) -> Result<EmptyTrashResult, String> {
        let mut removed = 0usize;
        let mut missing = 0usize;
        let mut freed: u64 = 0;
        let mut cleared_item_ids: Vec<String> = Vec::new();
        let mut cleared_tx_ids: std::collections::HashSet<String> = std::collections::HashSet::new();
        let mut partially_cleared_by_tx: std::collections::HashMap<
            String,
            std::collections::HashSet<String>,
        > = std::collections::HashMap::new();

        for tx in &mut self.history_log {
            if tx.is_reverted || !tx.is_trash_action() {
                continue;
            }
            let mut all_cleared = true;
            let mut tx_cleared: std::collections::HashSet<String> =
                std::collections::HashSet::new();
            for rec in &tx.records {
                if let Some(res_str) = &rec.resulting_path {
                    let p = platform::to_windows_fs_path(Path::new(res_str));
                    if p.exists() {
                        let res = if p.is_dir() {
                            remove_dir_all_clearing_readonly(&p)
                        } else {
                            remove_file_clearing_readonly(&p)
                        };
                        if res.is_ok() {
                            removed += 1;
                            freed = freed.saturating_add(rec.size_bytes);
                            if let Some(info_p) = &rec.recycle_info_path {
                                let _ = remove_file_clearing_readonly(Path::new(info_p));
                            }
                            cleared_item_ids.push(rec.item_id.clone());
                            tx_cleared.insert(rec.item_id.clone());
                        } else {
                            all_cleared = false;
                        }
                    } else {
                        missing += 1;
                        // Clean up orphaned Windows $I metadata file even when $R is already gone.
                        if let Some(info_p) = &rec.recycle_info_path {
                            let _ = remove_file_clearing_readonly(Path::new(info_p));
                        }
                        cleared_item_ids.push(rec.item_id.clone());
                        tx_cleared.insert(rec.item_id.clone());
                    }
                } else {
                    missing += 1;
                    if let Some(info_p) = &rec.recycle_info_path {
                        let _ = remove_file_clearing_readonly(Path::new(info_p));
                    }
                    cleared_item_ids.push(rec.item_id.clone());
                    tx_cleared.insert(rec.item_id.clone());
                }
            }
            if all_cleared {
                tx.is_reverted = true;
                cleared_tx_ids.insert(tx.id.clone());
            } else if !tx_cleared.is_empty() {
                tx.records.retain(|r| !tx_cleared.contains(&r.item_id));
                partially_cleared_by_tx.insert(tx.id.clone(), tx_cleared);
            }
        }
        for tx in &mut self.undo_stack {
            if cleared_tx_ids.contains(&tx.id) {
                tx.is_reverted = true;
            } else if let Some(tx_cleared) = partially_cleared_by_tx.get(&tx.id) {
                tx.records.retain(|r| !tx_cleared.contains(&r.item_id));
            }
        }

        if removed > 0 {
            notify_shell_recycle_flush();
        }

        Ok(EmptyTrashResult {
            removed_count: removed,
            missing_count: missing,
            freed_bytes: freed,
            cleared_item_ids,
        })
    }
}

/// Restore a single `UndoRecord` back to its original (or conflict-resolved) path.
/// Returns `Ok(true)` if moved back on disk, `Ok(false)` if the trashed/moved file is missing.
/// Updates `rec.original_path` when conflict resolution wrote to a unique destination path.
fn restore_single_record(
    rec: &mut UndoRecord,
    action_type: UndoActionType,
    is_trash: bool,
) -> Result<bool, String> {
    let orig = PathBuf::from(&rec.original_path);
    let Some(res_str) = rec.resulting_path.clone() else {
        return Ok(false);
    };
    let current = PathBuf::from(&res_str);
    if !current.exists() {
        return Ok(false);
    }

    if let Some(parent) = orig.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let is_case_only = action_type == UndoActionType::Rename
        && current.to_string_lossy().to_lowercase() == orig.to_string_lossy().to_lowercase();
    let restored_target = if is_case_only {
        let parent = orig.parent().unwrap_or_else(|| Path::new("."));
        let hop = parent.join(format!(".ck_undo_{}", uuid::Uuid::new_v4().simple()));
        move_file_cross_volume(&current, &hop)?;
        if let Err(err) = move_file_cross_volume(&hop, &orig) {
            let _ = move_file_cross_volume(&hop, &current);
            return Err(err);
        }
        orig.clone()
    } else {
        let target = if orig.exists() {
            unique_destination_path(
                orig.parent().unwrap_or_else(|| Path::new(".")),
                orig.file_name().unwrap_or_default(),
            )
        } else {
            orig.clone()
        };
        move_file_cross_volume(&current, &target)?;
        target
    };

    let restored_str = restored_target.to_string_lossy().to_string();
    rec.original_path = restored_str.clone();

    if matches!(
        action_type,
        UndoActionType::Rename | UndoActionType::ArchiveMove
    ) {
        platform::migrate_file_tag(&res_str, &restored_str);
    }
    if let Some(info_p) = &rec.recycle_info_path {
        let _ = remove_file_clearing_readonly(Path::new(info_p));
    }
    if is_trash {
        notify_shell_recycle_restore(&restored_target);
    }
    Ok(true)
}

fn normalize_dir_for_compare(dir: &Path) -> String {
    let resolved = std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());
    #[cfg(windows)]
    {
        normalize_windows_path(&resolved.to_string_lossy())
    }
    #[cfg(not(windows))]
    {
        resolved
            .to_string_lossy()
            .trim_end_matches('/')
            .to_string()
    }
}

pub fn validate_windows_filename(name: &str) -> Result<(), String> {
    if name.is_empty() || name == "." || name == ".." {
        return Err("ERR:INVALID_FILENAME".into());
    }
    if name.ends_with('.') || name.ends_with(' ') {
        return Err("ERR:INVALID_FILENAME".into());
    }
    if name.chars().any(|c| (c as u32) <= 0x1F) {
        return Err("ERR:INVALID_FILENAME".into());
    }
    if name.contains(['<', '>', ':', '"', '/', '\\', '|', '?', '*']) {
        return Err("ERR:INVALID_FILENAME".into());
    }
    let upper_stem = name
        .split('.')
        .next()
        .unwrap_or("")
        .trim_end_matches([' ', '.'])
        .to_ascii_uppercase();
    const RESERVED: &[&str] = &[
        "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
        "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
    ];
    if RESERVED.contains(&upper_stem.as_str()) {
        return Err(format!("ERR:RESERVED_FILENAME:{name}"));
    }
    Ok(())
}

fn unique_destination_path(dir: &Path, file_name: &std::ffi::OsStr) -> PathBuf {
    let base = dir.join(file_name);
    if !base.exists() {
        return base;
    }
    let stem = base
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("file");
    let ext = base.extension().and_then(|s| s.to_str());
    for n in 1..10_000 {
        let candidate_name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({n}).{e}"),
            _ => format!("{stem} ({n})"),
        };
        let cand = dir.join(candidate_name);
        if !cand.exists() {
            return cand;
        }
    }
    dir.join(format!("{stem}_{}", uuid::Uuid::new_v4().simple()))
}

/// Remove a file, clearing the read-only attribute first on `PermissionDenied`
/// (required on Windows where `DeleteFileW` fails with `ERROR_ACCESS_DENIED` for `FILE_ATTRIBUTE_READONLY`).
fn remove_file_clearing_readonly(path: &Path) -> std::io::Result<()> {
    let fs_path = platform::to_windows_fs_path(path);
    match std::fs::remove_file(&fs_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            if let Ok(meta) = std::fs::symlink_metadata(&fs_path) {
                let mut perms = meta.permissions();
                if perms.readonly() {
                    #[allow(clippy::permissions_set_readonly_false)]
                    perms.set_readonly(false);
                    let _ = std::fs::set_permissions(&fs_path, perms);
                }
            }
            std::fs::remove_file(&fs_path)
        }
        Err(err) => Err(err),
    }
}

/// Remove a directory tree, clearing read-only attributes on files/dirs if initial removal hits `PermissionDenied`.
fn remove_dir_all_clearing_readonly(path: &Path) -> std::io::Result<()> {
    let fs_path = platform::to_windows_fs_path(path);
    match std::fs::remove_dir_all(&fs_path) {
        Ok(()) => Ok(()),
        Err(err) if err.kind() == std::io::ErrorKind::PermissionDenied => {
            clear_readonly_recursive(&fs_path, 0);
            std::fs::remove_dir_all(&fs_path)
        }
        Err(err) => Err(err),
    }
}

fn clear_readonly_recursive(path: &Path, depth: usize) {
    if depth > 64 {
        return;
    }
    if let Ok(meta) = std::fs::symlink_metadata(path) {
        let mut perms = meta.permissions();
        if perms.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            perms.set_readonly(false);
            let _ = std::fs::set_permissions(path, perms);
        }
        if meta.file_type().is_dir() && !meta.file_type().is_symlink() {
            if let Ok(rd) = std::fs::read_dir(path) {
                for entry in rd.flatten() {
                    clear_readonly_recursive(&entry.path(), depth + 1);
                }
            }
        }
    }
}

fn move_file_cross_volume(src: &Path, dest: &Path) -> Result<(), String> {
    let src_fs = platform::to_windows_fs_path(src);
    let dest_fs = platform::to_windows_fs_path(dest);

    #[allow(unused_mut)]
    let mut rename_res = std::fs::rename(&src_fs, &dest_fs);
    #[cfg(windows)]
    {
        // Absorb transient sharing violations while WebView2 media elements, prevhost.exe,
        // or Windows Defender finish closing the final kernel handle.
        const RETRY_MS: [u64; 3] = [40, 80, 140];
        for delay in RETRY_MS {
            let is_sharing = rename_res
                .as_ref()
                .err()
                .map(|e| matches!(e.raw_os_error(), Some(32) | Some(33)))
                .unwrap_or(false);
            if !is_sharing {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(delay));
            rename_res = std::fs::rename(&src_fs, &dest_fs);
        }
    }

    match rename_res {
        Ok(()) => Ok(()),
        Err(rename_err) => {
            // Check Windows sharing/lock violation (error codes 32 / 33)
            #[cfg(windows)]
            if matches!(rename_err.raw_os_error(), Some(32) | Some(33)) {
                let lockers = platform::detect_locking_processes(src);
                if !lockers.is_empty() {
                    return Err(format!("LOCKED_BY:{}", lockers.join(", ")));
                }
                return Err("LOCKED_BY:Another Application".into());
            }

            // Strictly gate copy+remove fallback on cross-device rename errors only:
            // Windows ERROR_NOT_SAME_DEVICE (17) / Unix EXDEV (18).
            // Never overwrite or delete `dest` on permission/collision/lock errors!
            #[cfg(windows)]
            let is_cross_device = rename_err.raw_os_error() == Some(17);
            #[cfg(not(windows))]
            let is_cross_device = rename_err.raw_os_error() == Some(18);

            if is_cross_device && src_fs.is_file() {
                if dest_fs.exists() {
                    return Err(format!("ERR:DEST_EXISTS:{}", dest.display()));
                }
                let src_len = src_fs.metadata().map(|m| m.len()).unwrap_or(0);
                let mut src_file = std::fs::File::open(&src_fs)
                    .map_err(|e| format!("Cross-volume copy failed opening source: {e}"))?;
                let mut dst_file = std::fs::OpenOptions::new()
                    .write(true)
                    .create_new(true)
                    .open(&dest_fs)
                    .map_err(|e| format!("Cross-volume copy failed creating destination: {e}"))?;
                if let Err(e) = std::io::copy(&mut src_file, &mut dst_file) {
                    drop(dst_file);
                    let _ = remove_file_clearing_readonly(&dest_fs);
                    return Err(format!("Cross-volume copy failed: {e}"));
                }
                let _ = dst_file.sync_all();
                drop(dst_file);
                drop(src_file);

                let dst_len = dest_fs.metadata().map(|m| m.len()).unwrap_or(0);
                if dst_len != src_len {
                    let _ = remove_file_clearing_readonly(&dest_fs);
                    return Err("Cross-volume copy verification mismatch".into());
                }
                #[allow(unused_mut)]
                let mut rm_res = remove_file_clearing_readonly(&src_fs);
                #[cfg(windows)]
                {
                    if rm_res
                        .as_ref()
                        .err()
                        .map(|e| matches!(e.raw_os_error(), Some(32) | Some(33)))
                        .unwrap_or(false)
                    {
                        std::thread::sleep(std::time::Duration::from_millis(90));
                        rm_res = remove_file_clearing_readonly(&src_fs);
                    }
                }
                if let Err(rm_err) = rm_res {
                    let _ = remove_file_clearing_readonly(&dest_fs);
                    #[cfg(windows)]
                    if matches!(rm_err.raw_os_error(), Some(32) | Some(33)) {
                        let lockers = platform::detect_locking_processes(src);
                        if !lockers.is_empty() {
                            return Err(format!("LOCKED_BY:{}", lockers.join(", ")));
                        }
                    }
                    return Err(format!(
                        "Failed removing source after cross-volume copy: {rm_err}"
                    ));
                }
                Ok(())
            } else {
                Err(format!("Failed moving item: {rename_err}"))
            }
        }
    }
}

/// Parse original file path from a Windows `$Ixxxxxx` Recycle Bin metadata file (v1 & v2 formats).
#[allow(dead_code)]
fn parse_windows_recycle_info_path(data: &[u8]) -> Option<String> {
    if data.len() < 28 {
        return None;
    }
    let version = u64::from_le_bytes(data[0..8].try_into().ok()?);
    let path_slice = if version == 2 {
        let char_count = u32::from_le_bytes(data[24..28].try_into().ok()?) as usize;
        let byte_len = char_count.saturating_mul(2);
        let end = (28 + byte_len).min(data.len());
        &data[28..end]
    } else if version == 1 {
        &data[24..]
    } else {
        return None;
    };
    let u16s: Vec<u16> = path_slice
        .chunks_exact(2)
        .map(|c| u16::from_le_bytes([c[0], c[1]]))
        .take_while(|&c| c != 0)
        .collect();
    if u16s.is_empty() {
        None
    } else {
        Some(String::from_utf16_lossy(&u16s))
    }
}

/// Verify that the volume hosting `src` supports the Windows Recycle Bin so `IFileOperation`
/// with `FOF_SILENT | FOF_NOERRORUI` can never silently permanently destroy a user's file.
#[cfg(windows)]
fn ensure_windows_recycle_bin_supported(src: &Path) -> Result<(), String> {
    use std::mem::size_of;
    use windows::core::PCWSTR;
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    use windows::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};

    const DRIVE_FIXED: u32 = 3;
    const DRIVE_REMOTE: u32 = 4;

    let norm = normalize_windows_path(&src.to_string_lossy());
    if norm.starts_with("\\\\") {
        return Err(
            "ERR:RECYCLE_BIN_UNAVAILABLE:Network/UNC shares do not support Recycle Bin".into(),
        );
    }

    let mut chars = norm.chars();
    let (Some(drive_ch), Some(':')) = (chars.next(), chars.next()) else {
        return Err("ERR:RECYCLE_BIN_UNAVAILABLE:Unsupported path volume".into());
    };
    if !drive_ch.is_ascii_alphabetic() {
        return Err("ERR:RECYCLE_BIN_UNAVAILABLE:Unsupported drive letter".into());
    }

    let root = format!("{}:\\", drive_ch.to_ascii_uppercase());
    let root_w: Vec<u16> = root.encode_utf16().chain(std::iter::once(0)).collect();
    let dtype = unsafe { GetDriveTypeW(PCWSTR(root_w.as_ptr())) };
    if dtype == DRIVE_REMOTE {
        return Err(
            "ERR:RECYCLE_BIN_UNAVAILABLE:Mapped network drives do not support Recycle Bin".into(),
        );
    }
    if dtype != DRIVE_FIXED {
        return Err(
            "ERR:RECYCLE_BIN_UNAVAILABLE:Removable or read-only media does not support Recycle Bin"
                .into(),
        );
    }

    let mut rb_info = SHQUERYRBINFO {
        cbSize: size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    let query_res = unsafe { SHQueryRecycleBinW(PCWSTR(root_w.as_ptr()), &mut rb_info) };
    if query_res.is_err() {
        return Err(
            "ERR:RECYCLE_BIN_UNAVAILABLE:Recycle Bin is disabled or unavailable on this drive"
                .into(),
        );
    }
    Ok(())
}

/// Move item into OS Recycle Bin / Trash and return `(resulting_trash_path, optional_windows_$I_path)`.
#[cfg(windows)]
fn move_to_os_recycle_bin(src: &Path) -> Result<(Option<String>, Option<String>), String> {
    use std::collections::{HashMap, HashSet};
    use windows::core::PCWSTR;
    use windows::Win32::System::Com::{
        CoCreateInstance, CoInitializeEx, CoUninitialize, CLSCTX_ALL, COINIT_APARTMENTTHREADED,
    };
    use windows::Win32::UI::Shell::{
        FileOperation, IFileOperation, IShellItem, SHCreateItemFromParsingName,
        FOFX_RECYCLEONDELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_NOERRORUI, FOF_SILENT,
    };

    // Safety gate: never invoke silent IFileOperation on a volume without Recycle Bin support.
    ensure_windows_recycle_bin_supported(src)?;

    let bin_dirs = find_user_recycle_bin_dirs(src);
    let mut before: HashSet<PathBuf> = HashSet::new();
    for dir in &bin_dirs {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                before.insert(e.path());
            }
        }
    }

    let src_fs = platform::to_windows_fs_path(src);
    let run_recycle_once = |target: PathBuf| -> Result<(), String> {
        // Run COM IFileOperation on a dedicated fresh STA thread with a balanced ComGuard so we
        // never collide with Tokio/WebView2 COM apartments or call CoUninitialize() on RPC_E_CHANGED_MODE.
        std::thread::Builder::new()
            .name("peeksort-recycle-sta".into())
            .spawn(move || -> Result<(), String> {
                use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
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

                let shell_path = platform::to_windows_shell_path_str(&target);
                let wide: Vec<u16> = shell_path
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();

                unsafe {
                    let hr = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
                    let should_uninit = hr.is_ok();
                    if hr.is_err() && hr != RPC_E_CHANGED_MODE {
                        return Err(format!("COM init failed: {hr:?}"));
                    }
                    let _com_guard = ComGuard(should_uninit);

                    let op: IFileOperation = CoCreateInstance(&FileOperation, None, CLSCTX_ALL)
                        .map_err(|e| format!("COM IFileOperation init failed: {e}"))?;
                    let flags = FOF_ALLOWUNDO
                        | FOF_NOCONFIRMATION
                        | FOF_NOERRORUI
                        | FOF_SILENT
                        | FOFX_RECYCLEONDELETE;
                    op.SetOperationFlags(flags)
                        .map_err(|e| format!("SetOperationFlags failed: {e}"))?;
                    let item: IShellItem =
                        SHCreateItemFromParsingName(PCWSTR(wide.as_ptr()), None)
                            .map_err(|e| format!("SHCreateItemFromParsingName failed: {e}"))?;
                    op.DeleteItem(&item, None)
                        .map_err(|e| format!("DeleteItem failed: {e}"))?;
                    op.PerformOperations().map_err(|e| {
                        let lockers = platform::detect_locking_processes(&target);
                        if !lockers.is_empty() {
                            format!("LOCKED_BY:{}", lockers.join(", "))
                        } else {
                            format!("Move to Recycle Bin failed: {e}")
                        }
                    })?;
                    if op.GetAnyOperationsAborted().map(|b| b.as_bool()).unwrap_or(false) {
                        let lockers = platform::detect_locking_processes(&target);
                        if !lockers.is_empty() {
                            return Err(format!("LOCKED_BY:{}", lockers.join(", ")));
                        }
                        return Err("ERR:RECYCLE_BIN_ABORTED".into());
                    }
                    Ok(())
                }
            })
            .map_err(|e| format!("Failed spawning Recycle Bin STA thread: {e}"))?
            .join()
            .map_err(|_| "Recycle Bin operation terminated unexpectedly".to_string())?
    };

    let mut com_result = run_recycle_once(src.to_path_buf());
    // Single short retry when transient preview/media/AV handle release races with delete.
    if (com_result.is_err() || src_fs.exists()) && src_fs.exists() {
        std::thread::sleep(std::time::Duration::from_millis(90));
        com_result = run_recycle_once(src.to_path_buf());
    }
    com_result?;

    // Verify source file was actually removed from its original location before marking trashed.
    if src_fs.exists() {
        let lockers = platform::detect_locking_processes(src);
        if !lockers.is_empty() {
            return Err(format!("LOCKED_BY:{}", lockers.join(", ")));
        }
        return Err("ERR:RECYCLE_BIN_FAILED:File was not moved to Recycle Bin".into());
    }

    // Match paired $I<suffix> + $R<suffix> and verify $I original path against normalized `src`
    if bin_dirs.is_empty() {
        return Ok((None, None));
    }

    let src_norm = normalize_windows_path(&src.to_string_lossy());
    let mut new_i: HashMap<String, PathBuf> = HashMap::new();
    let mut new_r: HashMap<String, PathBuf> = HashMap::new();
    for dir in &bin_dirs {
        if let Ok(rd) = std::fs::read_dir(dir) {
            for e in rd.flatten() {
                let p = e.path();
                if !before.contains(&p) {
                    let fname = e.file_name().to_string_lossy().to_string();
                    if let Some(rest) = fname.strip_prefix("$I") {
                        new_i.insert(rest.to_string(), p);
                    } else if let Some(rest) = fname.strip_prefix("$R") {
                        new_r.insert(rest.to_string(), p);
                    }
                }
            }
        }
    }

    // 1. Exact path match via $I binary header (normalized \\?\ + slashes + lowercase)
    let mut any_parsed_mismatch = false;
    for (suffix, i_path) in &new_i {
        if let Ok(bytes) = std::fs::read(i_path) {
            if let Some(orig) = parse_windows_recycle_info_path(&bytes) {
                if normalize_windows_path(&orig) == src_norm {
                    let r_path = new_r
                        .get(suffix)
                        .map(|p| p.to_string_lossy().to_string());
                    return Ok((r_path, Some(i_path.to_string_lossy().to_string())));
                } else {
                    any_parsed_mismatch = true;
                }
            }
        }
    }

    // 2. Fallback: paired suffix match ONLY when exactly one new $I/$R pair appeared and
    // no $I header proved a different path — prevents ever attributing external Recycle Bin items.
    if !any_parsed_mismatch && new_r.len() == 1 && new_i.len() == 1 {
        for (suffix, r_path) in &new_r {
            if let Some(i_path) = new_i.get(suffix) {
                return Ok((
                    Some(r_path.to_string_lossy().to_string()),
                    Some(i_path.to_string_lossy().to_string()),
                ));
            }
        }
    }

    Ok((None, None))
}

#[allow(dead_code)]
fn normalize_windows_path(raw: &str) -> String {
    let mut s = raw.replace('/', "\\");
    if let Some(rest) = s.strip_prefix("\\\\?\\UNC\\") {
        s = format!("\\\\{rest}");
    } else if let Some(rest) = s.strip_prefix("\\\\?\\") {
        s = rest.to_string();
    }
    s.trim_end_matches('\\').to_lowercase()
}

fn notify_shell_recycle_restore(restored_path: &Path) {
    #[cfg(windows)]
    {
        use std::ffi::c_void;
        use windows::Win32::UI::Shell::{
            SHChangeNotify, SHCNE_UPDATEDIR, SHCNE_UPDATEITEM, SHCNF_FLUSH, SHCNF_PATHW,
        };
        let path_w: Vec<u16> = restored_path
            .to_string_lossy()
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        unsafe {
            SHChangeNotify(
                SHCNE_UPDATEITEM,
                SHCNF_PATHW,
                Some(path_w.as_ptr() as *const c_void),
                None,
            );
            if let Some(parent) = restored_path.parent() {
                let parent_w: Vec<u16> = parent
                    .to_string_lossy()
                    .encode_utf16()
                    .chain(std::iter::once(0))
                    .collect();
                SHChangeNotify(
                    SHCNE_UPDATEDIR,
                    SHCNF_PATHW | SHCNF_FLUSH,
                    Some(parent_w.as_ptr() as *const c_void),
                    None,
                );
            }
        }
    }
    let _ = restored_path;
}

fn notify_shell_recycle_flush() {
    #[cfg(windows)]
    {
        use windows::Win32::UI::Shell::{SHChangeNotify, SHCNE_ALLEVENTS, SHCNF_FLUSH};
        unsafe {
            SHChangeNotify(SHCNE_ALLEVENTS, SHCNF_FLUSH, None, None);
        }
    }
}

#[cfg(windows)]
fn find_user_recycle_bin_dirs(src: &Path) -> Vec<PathBuf> {
    let norm = normalize_windows_path(&src.to_string_lossy());
    // UNC network shares have no local $Recycle.Bin; never fall back to C:\$Recycle.Bin
    if norm.starts_with("\\\\") {
        return Vec::new();
    }
    let mut chars = norm.chars();
    let (Some(drive_ch), Some(':')) = (chars.next(), chars.next()) else {
        return Vec::new();
    };
    if !drive_ch.is_ascii_alphabetic() {
        return Vec::new();
    }
    let root = PathBuf::from(format!("{}:\\$Recycle.Bin", drive_ch.to_ascii_uppercase()));
    // Removable FAT32/exFAT drives may not have a $Recycle.Bin directory
    if !root.exists() {
        return Vec::new();
    }
    let mut out = Vec::new();
    if let Ok(rd) = std::fs::read_dir(&root) {
        for e in rd.flatten() {
            if e.path().is_dir() {
                out.push(e.path());
            }
        }
    }
    out
}

#[cfg(not(windows))]
fn move_to_os_recycle_bin(src: &Path) -> Result<(Option<String>, Option<String>), String> {
    let trash_dir = platform::home_dir().join(".Trash");
    let before: std::collections::HashSet<PathBuf> = std::fs::read_dir(&trash_dir)
        .ok()
        .map(|rd| rd.flatten().map(|e| e.path()).collect())
        .unwrap_or_default();

    trash::delete(src).map_err(|e| format!("Failed moving to Trash: {e}"))?;

    let mut resulting = None;
    if let Ok(rd) = std::fs::read_dir(&trash_dir) {
        for e in rd.flatten() {
            let p = e.path();
            if !before.contains(&p) {
                resulting = Some(p.to_string_lossy().to_string());
                break;
            }
        }
    }
    Ok((resulting, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rejects_invalid_windows_filenames() {
        assert!(validate_windows_filename("").is_err());
        assert!(validate_windows_filename(".").is_err());
        assert!(validate_windows_filename("..").is_err());
        assert!(validate_windows_filename("report.").is_err());
        assert!(validate_windows_filename("a:b.txt").is_err());
        assert!(validate_windows_filename("CON.txt").is_err());
        assert!(validate_windows_filename("CON .txt").is_err());
        assert!(validate_windows_filename("nul..txt").is_err());
        assert!(validate_windows_filename("bad\x01name.txt").is_err());
        assert!(validate_windows_filename("Report_2026.pdf").is_ok());
    }

    #[test]
    fn archive_rename_case_only_and_atomic_undo_work() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("sample.txt");
        let dest_dir = dir.path().join("Archive");
        std::fs::write(&src, b"hello peeksort").unwrap();

        let mut svc = FileActionService::new();
        let item = TrashInputItem {
            id: "id-1".into(),
            path: src.to_string_lossy().to_string(),
            previous_status: FileStatus::Pending,
            size_bytes: 14,
        };

        let tx = svc
            .archive_items(&[item.clone()], &dest_dir, "Archive sample".into())
            .unwrap();
        assert!(!src.exists());
        assert!(dest_dir.join("sample.txt").exists());
        assert_eq!(svc.active_undo_count(), 1);

        let rev = svc.revert_transaction(&tx.id).unwrap();
        assert_eq!(rev.restored_count, 1);
        assert!(src.exists());
        assert!(!dest_dir.join("sample.txt").exists());

        // Case-only rename test
        let (case_tx, case_path) = svc.rename_item(&item, "Sample.txt").unwrap();
        assert!(Path::new(&case_path).exists());
        let rev_case = svc.revert_transaction(&case_tx.id).unwrap();
        assert_eq!(rev_case.restored_count, 1);

        let (rtx, new_path) = svc.rename_item(&item, "renamed.txt").unwrap();
        assert!(Path::new(&new_path).exists());
        assert!(!src.exists());

        let rev2 = svc.revert_transaction(&rtx.id).unwrap();
        assert_eq!(rev2.restored_count, 1);
        assert!(src.exists());
    }

    #[test]
    fn parses_windows_recycle_bin_i_header_v2() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&2u64.to_le_bytes()); // version 2
        buf.extend_from_slice(&1024u64.to_le_bytes()); // file size
        buf.extend_from_slice(&0u64.to_le_bytes()); // deletion timestamp
        let path_w: Vec<u16> = "C:\\Users\\Test\\report.pdf"
            .encode_utf16()
            .chain(std::iter::once(0))
            .collect();
        buf.extend_from_slice(&(path_w.len() as u32).to_le_bytes());
        for w in path_w {
            buf.extend_from_slice(&w.to_le_bytes());
        }
        assert_eq!(
            parse_windows_recycle_info_path(&buf),
            Some("C:\\Users\\Test\\report.pdf".into())
        );
    }

    #[test]
    fn normalizes_windows_paths_and_preserves_partial_batch_undo() {
        assert_eq!(
            normalize_windows_path("\\\\?\\C:/Users/Alice/Report.pdf\\"),
            "c:\\users\\alice\\report.pdf"
        );
        assert_eq!(
            normalize_windows_path("\\\\?\\UNC\\server\\share\\file.txt"),
            "\\\\server\\share\\file.txt"
        );

        let dir = tempfile::tempdir().unwrap();
        let ok_file = dir.path().join("first.txt");
        let missing_file = dir.path().join("missing.txt");
        let dest_dir = dir.path().join("Dest");
        std::fs::write(&ok_file, b"ok").unwrap();

        let mut svc = FileActionService::new();
        let res = svc.archive_items(
            &[
                TrashInputItem {
                    id: "1".into(),
                    path: ok_file.to_string_lossy().to_string(),
                    previous_status: FileStatus::Pending,
                    size_bytes: 2,
                },
                TrashInputItem {
                    id: "2".into(),
                    path: missing_file.to_string_lossy().to_string(),
                    previous_status: FileStatus::Pending,
                    size_bytes: 5,
                },
            ],
            &dest_dir,
            "Batch archive".into(),
        );
        assert!(res.is_err());
        // First file moved BEFORE second failed — must still be undoable!
        assert_eq!(svc.active_undo_count(), 1);
        let rev = svc.undo_last().unwrap().unwrap();
        assert_eq!(rev.restored_count, 1);
        assert!(ok_file.exists());
    }

    #[test]
    fn archive_into_same_parent_skips_duplication_and_conflict_undo_updates_path() {
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("doc.txt");
        let dest_dir = dir.path().join("Sub");
        std::fs::write(&src, b"original").unwrap();

        let mut svc = FileActionService::new();
        let item = TrashInputItem {
            id: "doc-1".into(),
            path: src.to_string_lossy().to_string(),
            previous_status: FileStatus::Pending,
            size_bytes: 8,
        };

        // Archiving into its own parent must NOT create "doc (1).txt"
        let same_err = svc.archive_items(&[item.clone()], dir.path(), "Same dir".into());
        assert_eq!(same_err.unwrap_err(), "ERR:ALREADY_IN_DESTINATION");
        assert!(src.exists());
        assert!(!dir.path().join("doc (1).txt").exists());

        // Move to Sub, create a conflicting file at original path, then undo:
        // restored path must be updated on the returned UndoRecord & restored_item_ids populated!
        let tx = svc
            .archive_items(&[item], &dest_dir, "Archive doc".into())
            .unwrap();
        std::fs::write(&src, b"blocker").unwrap();

        let rev = svc.revert_transaction(&tx.id).unwrap();
        assert_eq!(rev.restored_count, 1);
        assert_eq!(rev.restored_item_ids, vec!["doc-1".to_string()]);
        let actual_restored = PathBuf::from(&rev.transaction.records[0].original_path);
        assert_ne!(actual_restored, src);
        assert!(actual_restored.exists());
        assert_eq!(std::fs::read(&actual_restored).unwrap(), b"original");
    }

    #[test]
    fn restore_single_trashed_item_from_batch_leaves_sibling_intact() {
        let dir = tempfile::tempdir().unwrap();
        let orig_a = dir.path().join("a.txt");
        let orig_b = dir.path().join("b.txt");
        let fake_bin_a = dir.path().join("$R_a.txt");
        let fake_bin_b = dir.path().join("$R_b.txt");
        let fake_info_a = dir.path().join("$I_a.txt");
        let fake_info_b = dir.path().join("$I_b.txt");
        std::fs::write(&fake_bin_a, b"aaa").unwrap();
        std::fs::write(&fake_bin_b, b"bbb").unwrap();
        std::fs::write(&fake_info_a, b"ia").unwrap();
        std::fs::write(&fake_info_b, b"ib").unwrap();

        let batch_tx = UndoTransaction {
            id: "batch-1".into(),
            action_type: UndoActionType::TrashBatch,
            summary: "Trash 2 files".into(),
            records: vec![
                UndoRecord {
                    item_id: "id-a".into(),
                    original_path: orig_a.to_string_lossy().to_string(),
                    resulting_path: Some(fake_bin_a.to_string_lossy().to_string()),
                    recycle_info_path: Some(fake_info_a.to_string_lossy().to_string()),
                    previous_status: FileStatus::Pending,
                    size_bytes: 3,
                },
                UndoRecord {
                    item_id: "id-b".into(),
                    original_path: orig_b.to_string_lossy().to_string(),
                    resulting_path: Some(fake_bin_b.to_string_lossy().to_string()),
                    recycle_info_path: Some(fake_info_b.to_string_lossy().to_string()),
                    previous_status: FileStatus::Pending,
                    size_bytes: 3,
                },
            ],
            timestamp: 0,
            is_reverted: false,
        };

        let mut svc = FileActionService {
            undo_stack: vec![batch_tx.clone()],
            history_log: vec![batch_tx],
        };

        // Restore ONLY item A from the 2-item batch
        let res = svc.restore_trashed_item("id-a").unwrap().unwrap();
        assert_eq!(res.restored_count, 1);
        assert_eq!(res.restored_item_ids, vec!["id-a".to_string()]);
        assert!(orig_a.exists());
        assert!(!fake_info_a.exists());
        // Item B must remain trashed and untouched!
        assert!(!orig_b.exists());
        assert!(fake_bin_b.exists());
        assert_eq!(svc.active_trashed_item_count(), 1);

        // Simulate $R_b externally deleted; empty_peeksort_trash must still clean orphaned $I_b
        std::fs::remove_file(&fake_bin_b).unwrap();
        let empty_res = svc.empty_peeksort_trash().unwrap();
        assert_eq!(empty_res.missing_count, 1);
        assert_eq!(empty_res.cleared_item_ids, vec!["id-b".to_string()]);
        assert!(!fake_info_b.exists());
        assert_eq!(svc.active_trashed_item_count(), 0);
    }

    #[test]
    fn empty_peeksort_trash_clears_readonly_files_and_only_peeksort_records() {
        let dir = tempfile::tempdir().unwrap();
        let peeksort_trashed = dir.path().join("$R_ro.txt");
        let peeksort_info = dir.path().join("$I_ro.txt");
        let user_other_bin = dir.path().join("$R_user_other.txt");
        std::fs::write(&peeksort_trashed, b"readonly").unwrap();
        std::fs::write(&peeksort_info, b"info").unwrap();
        std::fs::write(&user_other_bin, b"do not touch").unwrap();

        let mut perms = std::fs::metadata(&peeksort_trashed).unwrap().permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(&peeksort_trashed, perms).unwrap();

        let tx = UndoTransaction {
            id: "ro-tx".into(),
            action_type: UndoActionType::TrashSingle,
            summary: "Trash readonly".into(),
            records: vec![UndoRecord {
                item_id: "ro-1".into(),
                original_path: dir.path().join("orig.txt").to_string_lossy().to_string(),
                resulting_path: Some(peeksort_trashed.to_string_lossy().to_string()),
                recycle_info_path: Some(peeksort_info.to_string_lossy().to_string()),
                previous_status: FileStatus::Pending,
                size_bytes: 8,
            }],
            timestamp: 0,
            is_reverted: false,
        };

        let mut svc = FileActionService {
            undo_stack: vec![tx.clone()],
            history_log: vec![tx],
        };

        let res = svc.empty_peeksort_trash().unwrap();
        assert_eq!(res.removed_count, 1);
        assert_eq!(res.freed_bytes, 8);
        assert!(!peeksort_trashed.exists());
        assert!(!peeksort_info.exists());
        // User's other Recycle Bin item must NEVER be touched!
        assert!(user_other_bin.exists());
    }
}
