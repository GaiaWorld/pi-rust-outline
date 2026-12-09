use std::collections::BTreeSet;

#[derive(Clone, Copy, Eq, PartialEq)]
struct ModuleEntry<'a> {
    root: u64,
    relative: &'a str,
    file_id: Option<u64>,
}

impl<'a> ModuleEntry<'a> {
    fn key(self) -> (u64, &'a str) {
        (self.root, self.relative)
    }
}

struct ModuleSnapshot<'a> {
    scope: ModuleScope,
    number: u64,
    entries: Vec<ModuleEntry<'a>>,
}

#[derive(Default)]
struct ModuleChanges<'a> {
    removed: Vec<ModuleEntry<'a>>,
    added: Vec<ModuleEntry<'a>>,
}

struct ModuleDelta<'a> {
    scope: ModuleScope,
    before: u64,
    after: u64,
    digests: Option<(&'a str, &'a str)>,
    changes: ModuleChanges<'a>,
}

#[derive(Default)]
struct ModuleParents<'a> {
    directories: BTreeMap<(u64, &'a str), u32>,
    file_ids: BTreeSet<u64>,
    last: Option<(u64, &'a str)>,
}

impl<'a> ModuleParents<'a> {
    fn insert(&mut self, index: u32, entry: ModuleEntry<'a>) -> Result<u32, ArchiveError> {
        let error = ArchiveError::Record(index);
        let key = entry.key();
        // 规范路径顺序保证直接父目录先登记，并拒绝同一根内的重复路径。
        // 多根和错误父项见 tests/module_snapshot.rs 的工作区和校验用例。
        if self.last.is_some_and(|last| last >= key) {
            return Err(error);
        }
        let parent = if entry.relative.is_empty() {
            0
        } else {
            let relative = entry
                .relative
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent);
            *self.directories.get(&(entry.root, relative)).ok_or(error)?
        };
        match entry.file_id {
            Some(file_id) => {
                // 文件不能占用虚拟根（virtual root），文件标识在整份快照唯一。
                if parent == 0 || !self.file_ids.insert(file_id) {
                    return Err(error);
                }
            }
            None => {
                self.directories.insert(key, index);
            }
        }
        self.last = Some(key);
        Ok(parent)
    }
}

impl<C: Codec> Serializer<C> {
    fn capture_module_snapshot_inner(
        &self,
        scope: ModuleScope,
        input: DiffInput<&FileInventory>,
    ) -> pi_result::Result<Archive> {
        let entries = input.view.entries().filter_map(|entry| {
            let file_id = match entry {
                InventoryEntry::Directory { .. } => None,
                InventoryEntry::File { file_id, .. } if entry.is_rust_source() => Some(*file_id),
                InventoryEntry::File { .. } => return None,
            };
            let path = entry.path();
            Some(ModuleEntry {
                root: path.root_id(),
                relative: path.relative(),
                file_id,
            })
        });
        write_module_snapshot(scope, input.snapshot, entries, self.limits)
            .map_err(|error| patch_error(error).attach(Stage("module_snapshot")))
    }

    fn capture_module_update_inner(
        &self,
        before: &Archive,
        after: &Archive,
        files_with_changed_mtime: &[u64],
    ) -> pi_result::Result<SnapshotUpdate> {
        let before = read_module_snapshot(before, self.limits)
            .map_err(|error| patch_error(error).attach(Stage("module_before")))?;
        let after = read_module_snapshot(after, self.limits)
            .map_err(|error| patch_error(error).attach(Stage("module_after")))?;
        if before.scope != after.scope {
            return Err(module_update_error(
                ErrorKind::Conflict,
                "module_scope",
                format!(
                    "两端的模块树范围分别为 {:?} 和 {:?}",
                    before.scope, after.scope,
                ),
            ));
        }
        if before.number == after.number {
            if before.entries != after.entries {
                return Err(module_update_error(
                    ErrorKind::Conflict,
                    "module_snapshot",
                    format!("同一快照标识 {} 对应不同结构", before.number,),
                ));
            }
            if !files_with_changed_mtime.is_empty() {
                return Err(module_update_error(
                    ErrorKind::InvalidInput,
                    "module_file_time",
                    "比较同一模块树快照时，修改时间提示须为空".into(),
                ));
            }
        }
        let hints = module_time_hints(
            &before.entries,
            &after.entries,
            files_with_changed_mtime,
            self.limits,
        )?;
        let base_digest = module_snapshot_digest(&before);
        let target_digest = module_snapshot_digest(&after);
        let mut delta = ModuleDelta {
            scope: before.scope,
            before: before.number,
            after: after.number,
            digests: Some((&base_digest, &target_digest)),
            changes: compare_module_entries(&before.entries, &after.entries),
        };
        let patch = write_module_delta(&delta, &[], self.limits)
            .map_err(|error| patch_error(error).attach(Stage("module_patch")))?;
        delta.digests = None;
        let diff = write_module_delta(&delta, &hints, self.limits)
            .map_err(|error| patch_error(error).attach(Stage("module_diff")))?;
        Ok(SnapshotUpdate { diff, patch })
    }

    fn apply_module_patch_inner(
        &self,
        before: &Archive,
        patch: &Archive,
    ) -> pi_result::Result<Archive> {
        let before = read_module_snapshot(before, self.limits)
            .map_err(|error| patch_error(error).attach(Stage("module_base")))?;
        let patch = read_module_delta(patch, self.limits)
            .map_err(|error| patch_error(error).attach(Stage("module_patch")))?;
        let (base_digest, target_digest) = patch
            .digests
            .ok_or_else(|| patch_error(ArchiveError::Record(0)))?;
        if (before.scope, before.number) != (patch.scope, patch.before) {
            return Err(module_update_error(
                ErrorKind::Conflict,
                "module_base",
                format!(
                    "应为范围 {:?}、快照 {}，实为范围 {:?}、快照 {}",
                    patch.scope, patch.before, before.scope, before.number,
                ),
            ));
        }
        let actual_base = module_snapshot_digest(&before);
        if actual_base != base_digest {
            return Err(module_update_error(
                ErrorKind::Conflict,
                "module_base_digest",
                format!("应为 SHA-256 {base_digest}，实为 {actual_base}",),
            ));
        }
        // 在独立的条目集合重放，验证完整目标和摘要（digest）后一次返回。
        // 错误范围、摘要及目标限额见 tests/module_snapshot.rs 的校验用例。
        let entries = replay_module_entries(before.entries, patch.changes)?;
        let target = ModuleSnapshot {
            scope: patch.scope,
            number: patch.after,
            entries,
        };
        let archive = write_module_snapshot(
            target.scope,
            target.number,
            target.entries.iter().copied(),
            self.limits,
        )
        .map_err(|error| {
            if matches!(error, ArchiveError::Limit(_)) {
                return patch_error(error).attach(Stage("module_target_tree"));
            }
            Report::new(error)
                .attach(Stage("module_target_tree"))
                .change_context(ErrorKind::Corrupted)
        })?;
        let actual_target = module_snapshot_digest(&target);
        if actual_target != target_digest {
            return Err(module_update_error(
                ErrorKind::Corrupted,
                "module_target_digest",
                format!("应为 SHA-256 {target_digest}，实为 {actual_target}",),
            ));
        }
        Ok(archive)
    }
}

fn module_update_error(kind: ErrorKind, stage: &'static str, details: String) -> pi_result::Error {
    Report::new(ArchiveError::Record(0))
        .attach(Stage(stage))
        .attach(details)
        .change_context(kind)
}

fn module_scope_parts(scope: ModuleScope) -> (&'static str, u64) {
    match scope {
        ModuleScope::Crate(id) => ("crate", id),
        ModuleScope::Workspace(id) => ("workspace", id),
    }
}

fn write_module_snapshot<'a>(
    scope: ModuleScope,
    snapshot: u64,
    entries: impl IntoIterator<Item = ModuleEntry<'a>>,
    limits: ArchiveLimits,
) -> Result<Archive, ArchiveError> {
    let mut builder = ArchiveBuilder::new(ArchiveKind::ModuleSnapshot, limits);
    let root = builder.row(None, RecordKind::Directory, "module_snapshot", None, None)?;
    let (name, id) = module_scope_parts(scope);
    builder.text(root, "scope", name)?;
    builder.id(root, "scope_id", id)?;
    builder.id(root, "snapshot", snapshot)?;
    let mut parents = ModuleParents::default();
    for entry in entries {
        let parent = parents.insert(builder.data.records.len() as u32, entry)?;
        let (kind, name) = if entry.file_id.is_some() {
            (RecordKind::File, "rust_file")
        } else {
            (RecordKind::Directory, "directory")
        };
        let row = builder.row(Some(parent), kind, name, None, None)?;
        write_module_entry(&mut builder, row, entry)?;
    }
    Ok(builder.data)
}

fn write_module_entry(
    builder: &mut ArchiveBuilder,
    row: u32,
    entry: ModuleEntry<'_>,
) -> Result<(), ArchiveError> {
    let path = builder.path_parts(entry.root, entry.relative)?;
    builder.field(row, "path", ArchiveValue::Path(path))?;
    if let Some(file_id) = entry.file_id {
        builder.id(row, "file_id", file_id)?;
    }
    Ok(())
}

fn write_module_delta(
    delta: &ModuleDelta<'_>,
    hints: &[ModuleEntry<'_>],
    limits: ArchiveLimits,
) -> Result<Archive, ArchiveError> {
    let (kind, name) = if delta.digests.is_some() {
        (ArchiveKind::ModulePatch, "module_patch")
    } else {
        (ArchiveKind::ModuleDiff, "module_diff")
    };
    let mut builder = ArchiveBuilder::new(kind, limits);
    let root = builder.row(None, RecordKind::Diff, name, None, None)?;
    let (scope_name, id) = module_scope_parts(delta.scope);
    builder.text(root, "scope", scope_name)?;
    builder.id(root, "scope_id", id)?;
    builder.id(root, "before_snapshot", delta.before)?;
    builder.id(root, "after_snapshot", delta.after)?;
    if let Some((base, target)) = delta.digests {
        builder.text(root, "base_digest", base)?;
        builder.text(root, "target_digest", target)?;
    }
    for (name, entries) in [
        ("removed", delta.changes.removed.as_slice()),
        ("added", delta.changes.added.as_slice()),
        ("file_modified_time_changed", hints),
    ] {
        for &entry in entries {
            let row = builder.row(Some(root), RecordKind::Change, name, None, None)?;
            write_module_entry(&mut builder, row, entry)?;
        }
    }
    Ok(builder.data)
}

fn read_module_snapshot(
    archive: &Archive,
    limits: ArchiveLimits,
) -> Result<ModuleSnapshot<'_>, ArchiveError> {
    if archive.kind != ArchiveKind::ModuleSnapshot {
        return Err(ArchiveError::Kind(archive.kind));
    }
    let (root, records, mut budget) = module_archive_rows(archive, limits)?;
    let error = ArchiveError::Record(0);
    check_module_fields(root, 3, &mut budget, error)?;
    if root.kind != RecordKind::Directory || root.type_name != "module_snapshot" {
        return Err(error);
    }
    let scope = read_module_scope(root)?;
    let number = module_id_field(root, "snapshot").ok_or(error)?;
    let mut entries = Vec::with_capacity(records.len());
    let mut parents = ModuleParents::default();
    for (index, row) in records.iter().enumerate() {
        let index = (index + 1) as u32;
        let error = ArchiveError::Record(index);
        let entry = read_module_entry(row, &mut budget, error)?;
        let valid_kind = match entry.file_id {
            Some(_) => row.kind == RecordKind::File && row.type_name == "rust_file",
            None => row.kind == RecordKind::Directory && row.type_name == "directory",
        };
        if !valid_kind || row.parent != Some(parents.insert(index, entry)?) {
            return Err(error);
        }
        entries.push(entry);
    }
    Ok(ModuleSnapshot {
        scope,
        number,
        entries,
    })
}

fn read_module_delta(
    archive: &Archive,
    limits: ArchiveLimits,
) -> Result<ModuleDelta<'_>, ArchiveError> {
    let (name, count) = match archive.kind {
        ArchiveKind::ModulePatch => ("module_patch", 6),
        ArchiveKind::ModuleDiff => ("module_diff", 4),
        kind => return Err(ArchiveError::Kind(kind)),
    };
    let (root, records, mut budget) = module_archive_rows(archive, limits)?;
    let error = ArchiveError::Record(0);
    check_module_fields(root, count, &mut budget, error)?;
    if root.kind != RecordKind::Diff || root.type_name != name {
        return Err(error);
    }
    let scope = read_module_scope(root)?;
    let before = module_id_field(root, "before_snapshot").ok_or(error)?;
    let after = module_id_field(root, "after_snapshot").ok_or(error)?;
    if before == after && !records.is_empty() {
        return Err(error);
    }
    let digests = if archive.kind == ArchiveKind::ModulePatch {
        let base = patch_digest(archive, "base_digest")?;
        let target = patch_digest(archive, "target_digest")?;
        if before == after && base != target {
            return Err(error);
        }
        Some((base, target))
    } else {
        None
    };

    let mut changes = ModuleChanges::default();
    let mut removed_ids = BTreeSet::new();
    let mut added_ids = BTreeSet::new();
    let mut hint_paths = BTreeSet::new();
    let mut last_hint = None;
    // 删除按路径降序在前，新增按路径升序在后，修改时间提示最后按文件标识排序。
    for (index, row) in records.iter().enumerate() {
        let error = ArchiveError::Record((index + 1) as u32);
        if row.kind != RecordKind::Change || row.parent != Some(0) {
            return Err(error);
        }
        let entry = read_module_entry(row, &mut budget, error)?;
        match row.type_name.as_str() {
            "removed" if changes.added.is_empty() && last_hint.is_none() => {
                if changes
                    .removed
                    .last()
                    .is_some_and(|last| last.key() <= entry.key())
                    || entry.file_id.is_some_and(|id| !removed_ids.insert(id))
                {
                    return Err(error);
                }
                changes.removed.push(entry);
            }
            "added" if last_hint.is_none() => {
                if changes
                    .added
                    .last()
                    .is_some_and(|last| last.key() >= entry.key())
                    || entry.file_id.is_some_and(|id| !added_ids.insert(id))
                    || changes
                        .removed
                        .binary_search_by(|removed| entry.key().cmp(&removed.key()))
                        .is_ok_and(|index| changes.removed[index] == entry)
                {
                    return Err(error);
                }
                changes.added.push(entry);
            }
            "file_modified_time_changed" if digests.is_none() => {
                let id = entry.file_id.ok_or(error)?;
                if last_hint.is_some_and(|last| last >= id)
                    || removed_ids.contains(&id)
                    || added_ids.contains(&id)
                    || !hint_paths.insert(entry.key())
                    || changes
                        .removed
                        .binary_search_by(|removed| entry.key().cmp(&removed.key()))
                        .is_ok()
                    || changes
                        .added
                        .binary_search_by_key(&entry.key(), |added| added.key())
                        .is_ok()
                {
                    return Err(error);
                }
                last_hint = Some(id);
            }
            _ => return Err(error),
        }
    }
    if !hint_paths.is_empty() {
        let mut prefix = String::new();
        // 变化的祖先与两端都保留的文件提示互斥。斜线限定完整目录名。
        // 两类伪造提示见 tests/module_snapshot.rs 的修改时间提示用例。
        for (index, change) in changes.removed.iter().chain(&changes.added).enumerate() {
            prefix.clear();
            if !change.relative.is_empty() {
                prefix.push_str(change.relative);
                prefix.push('/');
            }
            if hint_paths
                .range((change.root, prefix.as_str())..)
                .next()
                .is_some_and(|&(root, path)| root == change.root && path.starts_with(&prefix))
            {
                return Err(ArchiveError::Record((index + 1) as u32));
            }
        }
    }
    Ok(ModuleDelta {
        scope,
        before,
        after,
        digests,
        changes,
    })
}

fn module_archive_rows(
    archive: &Archive,
    limits: ArchiveLimits,
) -> Result<(&ArchiveRecord, &[ArchiveRecord], Budget), ArchiveError> {
    check_version(archive)?;
    if !archive.files.is_empty() {
        return Err(ArchiveError::File(0));
    }
    let mut budget = Budget::new(limits);
    budget.entries(archive.records.len())?;
    let (root, records) = archive
        .records
        .split_first()
        .ok_or(ArchiveError::Record(0))?;
    if root.parent.is_some() {
        return Err(ArchiveError::Record(0));
    }
    Ok((root, records, budget))
}

fn check_module_fields(
    row: &ArchiveRecord,
    count: usize,
    budget: &mut Budget,
    error: ArchiveError,
) -> Result<(), ArchiveError> {
    if row.name.is_some() || row.owner.is_some() || row.span.is_some() || row.fields.len() != count
    {
        return Err(error);
    }
    budget.text(&row.type_name)?;
    budget.entries(row.fields.len())?;
    for field in &row.fields {
        budget.text(&field.name)?;
        charge_value(budget, &field.value, error)?;
    }
    Ok(())
}

fn read_module_scope(root: &ArchiveRecord) -> Result<ModuleScope, ArchiveError> {
    let error = ArchiveError::Record(0);
    let id = module_id_field(root, "scope_id").ok_or(error)?;
    match text_field(root, "scope") {
        Some("crate") => Ok(ModuleScope::Crate(id)),
        Some("workspace") => Ok(ModuleScope::Workspace(id)),
        _ => Err(error),
    }
}

fn module_id_field(row: &ArchiveRecord, key: &str) -> Option<u64> {
    match field_value(row, key) {
        Some(ArchiveValue::Id(id)) => decimal(id),
        _ => None,
    }
}

fn read_module_entry<'a>(
    row: &'a ArchiveRecord,
    budget: &mut Budget,
    error: ArchiveError,
) -> Result<ModuleEntry<'a>, ArchiveError> {
    let file_id = match field_value(row, "file_id") {
        Some(ArchiveValue::Id(id)) => Some(decimal(id).ok_or(error)?),
        None => None,
        _ => return Err(error),
    };
    check_module_fields(row, 1 + usize::from(file_id.is_some()), budget, error)?;
    let Some(ArchiveValue::Path(path)) = field_value(row, "path") else {
        return Err(error);
    };
    if file_id.is_some() && path.relative.is_empty() {
        return Err(error);
    }
    Ok(ModuleEntry {
        root: decimal(&path.root_id).ok_or(error)?,
        relative: &path.relative,
        file_id,
    })
}

fn validate_module_archive(archive: &Archive, limits: ArchiveLimits) -> Result<(), ArchiveError> {
    match archive.kind {
        ArchiveKind::ModuleSnapshot => read_module_snapshot(archive, limits).map(|_| ()),
        ArchiveKind::ModuleDiff | ArchiveKind::ModulePatch => {
            read_module_delta(archive, limits).map(|_| ())
        }
        kind => Err(ArchiveError::Kind(kind)),
    }
}

fn compare_module_entries<'a>(
    before: &[ModuleEntry<'a>],
    after: &[ModuleEntry<'a>],
) -> ModuleChanges<'a> {
    let mut changes = ModuleChanges::default();
    let mut after = after.iter().copied().peekable();
    for &old in before {
        while let Some(new) = after.next_if(|new| new.key() < old.key()) {
            changes.added.push(new);
        }
        match after.next_if(|new| new.key() == old.key()) {
            Some(new) if old == new => {}
            Some(new) => {
                changes.removed.push(old);
                changes.added.push(new);
            }
            None => changes.removed.push(old),
        }
    }
    changes.removed.reverse();
    changes.added.extend(after);
    changes
}

fn module_time_hints<'a>(
    before: &[ModuleEntry<'a>],
    after: &[ModuleEntry<'a>],
    files: &[u64],
    limits: ArchiveLimits,
) -> pi_result::Result<Vec<ModuleEntry<'a>>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let mut budget = Budget::new(limits);
    let mut requested = BTreeMap::new();
    for &id in files {
        if let std::collections::btree_map::Entry::Vacant(slot) = requested.entry(id) {
            budget
                .entries(1)
                .map_err(|error| patch_error(error).attach(Stage("module_file_time")))?;
            slot.insert(None);
        }
    }
    for &entry in before {
        if let Some(mark) = entry.file_id.and_then(|id| requested.get_mut(&id)) {
            if after
                .binary_search_by_key(&entry.key(), |other| other.key())
                .is_ok_and(|index| after[index] == entry)
            {
                *mark = Some(entry);
            }
        }
    }
    requested
        .into_iter()
        .map(|(id, entry)| {
            entry.ok_or_else(|| {
                module_update_error(
                    ErrorKind::InvalidInput,
                    "module_file_time",
                    format!("文件 {id} 未在两侧使用同一路径"),
                )
            })
        })
        .collect()
}

fn replay_module_entries<'a>(
    base: Vec<ModuleEntry<'a>>,
    changes: ModuleChanges<'a>,
) -> pi_result::Result<Vec<ModuleEntry<'a>>> {
    let mut nodes: BTreeMap<_, _> = base.into_iter().map(|entry| (entry.key(), entry)).collect();
    for removed in changes.removed {
        if nodes.remove(&removed.key()) != Some(removed) {
            return Err(module_update_error(
                ErrorKind::Corrupted,
                "module_remove",
                format!(
                    "根 {} 的路径 {:?} 与要删除的节点不匹配",
                    removed.root, removed.relative,
                ),
            ));
        }
    }
    for added in changes.added {
        if nodes.insert(added.key(), added).is_some() {
            return Err(module_update_error(
                ErrorKind::Corrupted,
                "module_add",
                format!("根 {} 的路径 {:?} 已有节点", added.root, added.relative,),
            ));
        }
    }
    Ok(nodes.into_values().collect())
}

fn module_snapshot_digest(snapshot: &ModuleSnapshot<'_>) -> String {
    // 规范顺序、小端整数和长度前缀使摘要（digest）独立于编解码器及目标平台。
    let mut digest = SnapshotDigest(Sha256::new());
    digest.text("pi-rust-outline/module-snapshot");
    digest.count(MODULE_ARCHIVE_VERSION);
    let (tag, id) = match snapshot.scope {
        ModuleScope::Crate(id) => (0, id),
        ModuleScope::Workspace(id) => (1, id),
    };
    digest.0.update([tag]);
    digest.0.update(id.to_le_bytes());
    digest.0.update(snapshot.number.to_le_bytes());
    digest.count(snapshot.entries.len() as u32);
    for entry in &snapshot.entries {
        digest.0.update(entry.root.to_le_bytes());
        digest.text(entry.relative);
        digest.0.update([u8::from(entry.file_id.is_some())]);
        if let Some(file_id) = entry.file_id {
            digest.0.update(file_id.to_le_bytes());
        }
    }
    format!("{:x}", digest.0.finalize())
}
