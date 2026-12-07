use imara_diff::{Algorithm, Diff as EditDiff, Hunk, Interner};
use pi_result::{ErrorKind, Report, Stage};
use std::hash::Hash;
use std::ops::Range;

struct SnapshotSource<'a> {
    file: &'a ArchiveFile,
    version: FileVersion,
    text: &'a str,
}

struct PatchText<'a> {
    range: Range<usize>,
    replacement: &'a str,
}

struct PatchRows<'a> {
    range: Range<usize>,
    replacement: &'a [ArchiveRecord],
}

struct CheckedPatch<'a> {
    kind: ArchiveKind,
    before: &'a ArchiveFile,
    after: &'a ArchiveFile,
    base_digest: &'a str,
    target_digest: &'a str,
    base_bytes: u32,
    base_rows: u32,
    target_bytes: u32,
    target_rows: u32,
    text: Vec<PatchText<'a>>,
    records: Vec<PatchRows<'a>>,
}

impl<C: Codec> Serializer<C> {
    fn capture_syntax_update_inner(
        &self,
        before: DiffInput<&ParsedFile>,
        after: DiffInput<&ParsedFile>,
        options: DiffOptions,
    ) -> pi_result::Result<SnapshotUpdate> {
        let old = capture_archive(ArchiveInput::Syntax(before.view.root()), self.limits)
            .map_err(patch_error)?;
        let new = capture_archive(ArchiveInput::Syntax(after.view.root()), self.limits)
            .map_err(patch_error)?;
        let patch = make_snapshot_patch(&old, &new, self.limits)?;
        let diff = SyntaxDiff::compare(
            DiffInput {
                snapshot: before.snapshot,
                view: before.view.root(),
            },
            DiffInput {
                snapshot: after.snapshot,
                view: after.view.root(),
            },
            options,
        );
        let diff = capture_update_diff(
            ArchiveKind::SyntaxDiff,
            diff.status(),
            diff.before(),
            diff.after(),
            diff.changes(),
            old == new,
            self.limits,
        )
        .map_err(patch_error)?;
        Ok(SnapshotUpdate { diff, patch })
    }

    fn capture_outline_update_inner<'a>(
        &self,
        before: DiffInput<&'a FileOutline>,
        after: DiffInput<&'a FileOutline>,
        options: DiffOptions,
        mapping: &[OutlineMapping<'a>],
    ) -> pi_result::Result<SnapshotUpdate> {
        let old = capture_archive(ArchiveInput::FileOutline(before.view), self.limits)
            .map_err(patch_error)?;
        let new = capture_archive(ArchiveInput::FileOutline(after.view), self.limits)
            .map_err(patch_error)?;
        let patch = make_snapshot_patch(&old, &new, self.limits)?;
        let diff = OutlineDiff::compare(
            DiffInput {
                snapshot: before.snapshot,
                view: crate::diff::OutlineSelection::File(before.view),
            },
            DiffInput {
                snapshot: after.snapshot,
                view: crate::diff::OutlineSelection::File(after.view),
            },
            options,
            mapping,
        )
        .map_err(|error| match error {
            crate::diff::DiffError::Mapping(index) => {
                Report::new(crate::diff::DiffError::<'static>::Mapping(index))
                    .change_context(ErrorKind::InvalidInput)
            }
            error => Report::new(ArchiveError::Record(0))
                .attach(error.to_string())
                .change_context(ErrorKind::InvalidInput),
        })?;
        let diff = capture_update_diff(
            ArchiveKind::OutlineDiff,
            diff.status(),
            diff.before(),
            diff.after(),
            diff.changes(),
            old == new,
            self.limits,
        )
        .map_err(patch_error)?;
        Ok(SnapshotUpdate { diff, patch })
    }

    fn apply_patch_inner(&self, before: &Archive, archive: &Archive) -> pi_result::Result<Archive> {
        check_version(archive).map_err(patch_error)?;
        let patch = read_snapshot_patch(archive, self.limits).map_err(patch_error)?;
        validate_archive(before, self.limits).map_err(patch_error)?;
        let source = snapshot_source(before, patch.kind).map_err(patch_error)?;
        if patch_file(source.file) != *patch.before {
            return Err(snapshot_conflict("base_file", patch.before, source.file));
        }
        if source.text.len() != patch.base_bytes as usize
            || before.records.len() != patch.base_rows as usize
        {
            let expected = (patch.base_bytes, patch.base_rows);
            let actual = (source.text.len() as u32, before.records.len() as u32);
            return Err(Report::new(ArchiveError::Source(0))
                .attach(Stage("base_size"))
                .attach(format!(
                    "应为 {} 字节和 {} 条记录，实为 {} 字节和 {} 条记录",
                    expected.0, expected.1, actual.0, actual.1
                ))
                .attach_opaque((expected, actual))
                .change_context(ErrorKind::Conflict));
        }
        let digest = snapshot_digest(before, source.file, source.text).map_err(patch_error)?;
        if digest != patch.base_digest {
            return Err(digest_conflict(
                "base_digest",
                patch.base_digest,
                digest,
                ErrorKind::Conflict,
            ));
        }
        let expected = patch.target_digest;
        let target = replay_snapshot(before, source.text, patch).map_err(patch_error)?;
        validate_archive(&target, self.limits).map_err(patch_error)?;
        let source = snapshot_source(&target, before.kind).map_err(patch_error)?;
        let digest = snapshot_digest(&target, source.file, source.text).map_err(patch_error)?;
        if digest != expected {
            return Err(digest_conflict(
                "target_digest",
                expected,
                digest,
                ErrorKind::Corrupted,
            ));
        }
        Ok(target)
    }
}

fn capture_update_diff(
    kind: ArchiveKind,
    status: DiffStatus,
    before: &DiffSide<'_>,
    after: &DiffSide<'_>,
    changes: &[crate::diff::Change<'_>],
    identical: bool,
    limits: ArchiveLimits,
) -> Result<Archive, ArchiveError> {
    let mut builder = ArchiveBuilder::new(kind, limits);
    let (status, changes) = if identical {
        (DiffStatus::Complete, &[][..])
    } else {
        (status, changes)
    };
    capture_diff(&mut builder, status, before, after, changes, true)?;
    Ok(builder.data)
}

fn patch_error(error: ArchiveError) -> pi_result::Error {
    let kind = match error {
        ArchiveError::Limit(_) => ErrorKind::ResourceExhausted,
        ArchiveError::Version(_) => ErrorKind::Unsupported,
        _ => ErrorKind::InvalidInput,
    };
    Report::new(error).change_context(kind)
}

fn snapshot_conflict(
    stage: &'static str,
    expected: &ArchiveFile,
    actual: &ArchiveFile,
) -> pi_result::Error {
    Report::new(ArchiveError::Source(0))
        .attach(Stage(stage))
        .attach(format!(
            "应为文件 {} 修订 {} Rust {:?}，实为文件 {} 修订 {} Rust {:?}",
            expected.file_id,
            expected.revision,
            expected.edition,
            actual.file_id,
            actual.revision,
            actual.edition,
        ))
        .attach_opaque((patch_file(expected), patch_file(actual)))
        .change_context(ErrorKind::Conflict)
}

fn digest_conflict(
    stage: &'static str,
    expected: &str,
    actual: String,
    kind: ErrorKind,
) -> pi_result::Error {
    Report::new(ArchiveError::Source(if stage == "base_digest" {
        0
    } else {
        1
    }))
    .attach(Stage(stage))
    .attach(format!("应为 SHA-256 {expected}，实为 {actual}"))
    .attach_opaque((expected.to_owned(), actual))
    .change_context(kind)
}

fn snapshot_source(
    archive: &Archive,
    kind: ArchiveKind,
) -> Result<SnapshotSource<'_>, ArchiveError> {
    if archive.kind != kind {
        return Err(ArchiveError::Kind(archive.kind));
    }
    let [file] = archive.files.as_slice() else {
        return Err(ArchiveError::File(0));
    };
    let text = file.text.as_deref().ok_or(ArchiveError::Source(0))?;
    let bytes = u32::try_from(text.len()).map_err(|_| ArchiveError::Source(0))?;
    let root = archive.records.first().ok_or(ArchiveError::Record(0))?;
    let full = match kind {
        ArchiveKind::Syntax => {
            root.kind == RecordKind::SyntaxNode && root.type_name == "SOURCE_FILE"
        }
        ArchiveKind::Outline => root.kind == RecordKind::File && root.type_name == "file_outline",
        _ => false,
    };
    if !full
        || root.span
            != Some(ArchiveSpan {
                file: 0,
                start: 0,
                end: bytes,
            })
    {
        return Err(ArchiveError::Record(0));
    }
    if file.path.is_some() || !file.edition.is_some_and(valid_edition) {
        return Err(ArchiveError::File(0));
    }
    let version = patch_file_version(file).ok_or(ArchiveError::File(0))?;
    Ok(SnapshotSource {
        file,
        version,
        text,
    })
}

fn patch_file_version(file: &ArchiveFile) -> Option<FileVersion> {
    Some(FileVersion {
        file_id: decimal(&file.file_id)?,
        revision: decimal(&file.revision)?,
    })
}

fn patch_file(file: &ArchiveFile) -> ArchiveFile {
    ArchiveFile {
        file_id: file.file_id.clone(),
        revision: file.revision.clone(),
        edition: file.edition,
        path: None,
        text: None,
    }
}

fn make_snapshot_patch(
    before: &Archive,
    after: &Archive,
    limits: ArchiveLimits,
) -> pi_result::Result<Archive> {
    let old = snapshot_source(before, before.kind).map_err(patch_error)?;
    let new = snapshot_source(after, before.kind).map_err(patch_error)?;
    if old.version.file_id != new.version.file_id {
        return Err(snapshot_conflict("file_identity", old.file, new.file));
    }
    let base_digest = snapshot_digest(before, old.file, old.text).map_err(patch_error)?;
    let target_digest = snapshot_digest(after, new.file, new.text).map_err(patch_error)?;
    if old.version == new.version && before != after {
        return Err(digest_conflict(
            "same_revision",
            &base_digest,
            target_digest,
            ErrorKind::Conflict,
        ));
    }
    build_snapshot_patch(
        before,
        after,
        &old,
        &new,
        &base_digest,
        &target_digest,
        limits,
    )
    .map_err(patch_error)
}

fn build_snapshot_patch(
    before: &Archive,
    after: &Archive,
    old: &SnapshotSource<'_>,
    new: &SnapshotSource<'_>,
    base_digest: &str,
    target_digest: &str,
    limits: ArchiveLimits,
) -> Result<Archive, ArchiveError> {
    let kind = if before.kind == ArchiveKind::Syntax {
        ArchiveKind::SyntaxPatch
    } else {
        ArchiveKind::OutlinePatch
    };
    let mut builder = ArchiveBuilder::new(kind, limits);
    builder
        .data
        .files
        .extend([patch_file(old.file), patch_file(new.file)]);
    let root = builder.row(None, RecordKind::File, "snapshot_patch", None, None)?;
    builder.text(root, "base_digest", base_digest)?;
    builder.text(root, "target_digest", target_digest)?;
    builder.field(
        root,
        "base_bytes",
        ArchiveValue::Count(old.text.len() as u32),
    )?;
    builder.field(
        root,
        "target_bytes",
        ArchiveValue::Count(new.text.len() as u32),
    )?;
    builder.field(
        root,
        "base_rows",
        ArchiveValue::Count(before.records.len() as u32),
    )?;
    builder.field(
        root,
        "target_rows",
        ArchiveValue::Count(after.records.len() as u32),
    )?;
    write_text_patches(&mut builder, old.text, new.text)?;
    if before.records != after.records {
        let before_keys = patch_record_keys(&before.records)?;
        let after_keys = patch_record_keys(&after.records)?;
        for hunk in patch_hunks(&before_keys, &after_keys)? {
            let id = builder.row(Some(root), RecordKind::Change, "record_edit", None, None)?;
            builder.field(id, "start", ArchiveValue::Count(hunk.before.start))?;
            builder.field(id, "end", ArchiveValue::Count(hunk.before.end))?;
            for record in &after.records[hunk.after.start as usize..hunk.after.end as usize] {
                builder.budget.entries(1)?;
                let mut record = record.clone();
                let parent = record.parent.replace(id);
                let value = parent.map_or(ArchiveValue::Flag(false), ArchiveValue::Count);
                record.fields.push(ArchiveField {
                    name: "target_parent".to_owned(),
                    value,
                });
                map_patch_row(&mut record, 1, 0, ArchiveError::Record(id))?;
                builder.data.records.push(record);
            }
        }
    }
    validate_snapshot_patch(&builder.data, limits)?;
    Ok(builder.data)
}

fn patch_hunks<T: Eq + Hash>(before: &[T], after: &[T]) -> Result<Vec<Hunk>, ArchiveError> {
    let error = ArchiveError::Limit(ArchiveLimit::Entries);
    if before.len() >= i32::MAX as usize || after.len() >= i32::MAX as usize {
        return Err(error);
    }
    let prefix = before.iter().zip(after).take_while(|(a, b)| a == b).count();
    let before = &before[prefix..];
    let after = &after[prefix..];
    let suffix = before
        .iter()
        .rev()
        .zip(after.iter().rev())
        .take_while(|(a, b)| a == b)
        .count();
    let before = &before[..before.len() - suffix];
    let after = &after[..after.len() - suffix];
    if before.is_empty() || after.is_empty() {
        if before.is_empty() && after.is_empty() {
            return Ok(Vec::new());
        }
        return Ok(vec![Hunk {
            before: prefix as u32..(prefix + before.len()) as u32,
            after: prefix as u32..(prefix + after.len()) as u32,
        }]);
    }
    let mut interner = Interner::new((before.len() + after.len()).min(4096));
    let before: Vec<_> = before.iter().map(|value| interner.intern(value)).collect();
    let after: Vec<_> = after.iter().map(|value| interner.intern(value)).collect();
    let mut diff = EditDiff::default();
    diff.compute_with(Algorithm::Histogram, &before, &after, interner.num_tokens());
    let prefix = prefix as u32;
    Ok(diff
        .hunks()
        .map(|hunk| Hunk {
            before: hunk.before.start + prefix..hunk.before.end + prefix,
            after: hunk.after.start + prefix..hunk.after.end + prefix,
        })
        .collect())
}

fn patch_offsets(lengths: impl Iterator<Item = usize>) -> Vec<usize> {
    std::iter::once(0)
        .chain(lengths.scan(0, |offset, len| {
            *offset += len;
            Some(*offset)
        }))
        .collect()
}

fn trim_text_edit<'a>(old: &'a str, new: &'a str) -> (usize, &'a str, &'a str) {
    let mut prefix = old
        .bytes()
        .zip(new.bytes())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
        prefix -= 1;
    }
    let old = &old[prefix..];
    let new = &new[prefix..];
    let mut suffix = old
        .bytes()
        .rev()
        .zip(new.bytes().rev())
        .take_while(|(a, b)| a == b)
        .count();
    while !old.is_char_boundary(old.len() - suffix) || !new.is_char_boundary(new.len() - suffix) {
        suffix -= 1;
    }
    (
        prefix,
        &old[..old.len() - suffix],
        &new[..new.len() - suffix],
    )
}

fn write_text_patches(
    builder: &mut ArchiveBuilder,
    before: &str,
    after: &str,
) -> Result<(), ArchiveError> {
    if before == after {
        return Ok(());
    }
    let (offset, before, after) = trim_text_edit(before, after);
    if before.is_empty() || after.is_empty() {
        return write_text_patch(builder, offset, offset + before.len(), after);
    }
    let old_lines: Vec<_> = before.split_inclusive('\n').collect();
    let new_lines: Vec<_> = after.split_inclusive('\n').collect();
    let old_offsets = patch_offsets(old_lines.iter().map(|line| line.len()));
    let new_offsets = patch_offsets(new_lines.iter().map(|line| line.len()));
    for hunk in patch_hunks(&old_lines, &new_lines)? {
        let start = old_offsets[hunk.before.start as usize];
        let end = old_offsets[hunk.before.end as usize];
        let old = &before[start..end];
        let new =
            &after[new_offsets[hunk.after.start as usize]..new_offsets[hunk.after.end as usize]];
        let (prefix, old, new) = trim_text_edit(old, new);
        let start = offset + start + prefix;
        if old.is_empty() || new.is_empty() {
            if old != new {
                write_text_patch(builder, start, start + old.len(), new)?;
            }
            continue;
        }
        let old_chars: Vec<_> = old.chars().collect();
        let new_chars: Vec<_> = new.chars().collect();
        let old_chars_offsets = patch_offsets(old_chars.iter().map(|value| value.len_utf8()));
        let new_chars_offsets = patch_offsets(new_chars.iter().map(|value| value.len_utf8()));
        for edit in patch_hunks(&old_chars, &new_chars)? {
            write_text_patch(
                builder,
                start + old_chars_offsets[edit.before.start as usize],
                start + old_chars_offsets[edit.before.end as usize],
                &new[new_chars_offsets[edit.after.start as usize]
                    ..new_chars_offsets[edit.after.end as usize]],
            )?;
        }
    }
    Ok(())
}

fn write_text_patch(
    builder: &mut ArchiveBuilder,
    start: usize,
    end: usize,
    replacement: &str,
) -> Result<(), ArchiveError> {
    let span = ArchiveSpan {
        file: 0,
        start: start as u32,
        end: end as u32,
    };
    let edit = builder.row(Some(0), RecordKind::Change, "text_edit", None, Some(span))?;
    builder.text(edit, "replacement", replacement)
}

fn patch_digest<'a>(patch: &'a Archive, name: &str) -> Result<&'a str, ArchiveError> {
    let error = ArchiveError::Record(0);
    match patch
        .records
        .first()
        .and_then(|root| field_value(root, name))
    {
        Some(ArchiveValue::Text(hash))
            if hash.len() == 64
                && hash
                    .bytes()
                    .all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c)) =>
        {
            Ok(hash)
        }
        _ => Err(error),
    }
}

fn patch_count(row: &ArchiveRecord, name: &str, error: ArchiveError) -> Result<u32, ArchiveError> {
    match field_value(row, name) {
        Some(ArchiveValue::Count(value)) => Ok(*value),
        _ => Err(error),
    }
}

fn validate_snapshot_patch(patch: &Archive, limits: ArchiveLimits) -> Result<(), ArchiveError> {
    read_snapshot_patch(patch, limits).map(|_| ())
}

fn read_snapshot_patch(
    patch: &Archive,
    limits: ArchiveLimits,
) -> Result<CheckedPatch<'_>, ArchiveError> {
    let kind = match patch.kind {
        ArchiveKind::SyntaxPatch => ArchiveKind::Syntax,
        ArchiveKind::OutlinePatch => ArchiveKind::Outline,
        other => return Err(ArchiveError::Kind(other)),
    };
    let [before, after] = patch.files.as_slice() else {
        return Err(ArchiveError::File(0));
    };
    let mut budget = Budget::new(limits);
    budget.entries(2)?;
    budget.entries(patch.records.len())?;
    for (index, file) in [before, after].into_iter().enumerate() {
        budget.text(&file.file_id)?;
        budget.text(&file.revision)?;
        if file.text.is_some()
            || file.path.is_some()
            || patch_file_version(file).is_none()
            || !file.edition.is_some_and(valid_edition)
        {
            return Err(ArchiveError::File(index as u32));
        }
    }
    let error = ArchiveError::Record(0);
    let root = patch.records.first().ok_or(error)?;
    if before.file_id != after.file_id
        || root.parent.is_some()
        || root.kind != RecordKind::File
        || root.type_name != "snapshot_patch"
        || root.name.is_some()
        || root.span.is_some()
        || root.fields.len() != 6
    {
        return Err(error);
    }
    let base_digest = patch_digest(patch, "base_digest")?;
    let target_digest = patch_digest(patch, "target_digest")?;
    let base_bytes = patch_count(root, "base_bytes", error)?;
    let target_bytes = patch_count(root, "target_bytes", error)?;
    let base_rows = patch_count(root, "base_rows", error)?;
    let target_rows = patch_count(root, "target_rows", error)?;
    if u64::from(base_bytes.max(target_bytes)) > limits.text_bytes {
        return Err(ArchiveError::Limit(ArchiveLimit::TextBytes));
    }
    if base_rows == 0 || target_rows == 0 {
        return Err(error);
    }
    if base_rows.max(target_rows) > limits.entries {
        return Err(ArchiveError::Limit(ArchiveLimit::Entries));
    }
    if before.revision == after.revision
        && (before != after || base_digest != target_digest || patch.records.len() != 1)
    {
        return Err(error);
    }
    for (id, row) in patch.records.iter().enumerate() {
        if row.owner.is_some() {
            return Err(ArchiveError::Record(id as u32));
        }
        budget.text(&row.type_name)?;
        if let Some(name) = &row.name {
            budget.text(name)?;
        }
        budget.entries(row.fields.len())?;
        for field in &row.fields {
            budget.text(&field.name)?;
            charge_value(&mut budget, &field.value, ArchiveError::Record(id as u32))?;
        }
    }
    let mut checked = CheckedPatch {
        kind,
        before,
        after,
        base_digest,
        target_digest,
        base_bytes,
        base_rows,
        target_bytes,
        target_rows,
        text: Vec::new(),
        records: Vec::new(),
    };
    read_patch_edits(patch, &mut checked)?;
    Ok(checked)
}

fn read_patch_edits<'a>(
    patch: &'a Archive,
    checked: &mut CheckedPatch<'a>,
) -> Result<(), ArchiveError> {
    let (base_bytes, base_rows) = (checked.base_bytes, checked.base_rows);
    let (mut bytes, mut rows) = (i128::from(base_bytes), i128::from(base_rows));
    let (mut text_end, mut rows_end) = (0, 0);
    let mut index = 1;
    while let Some(row) = patch.records.get(index) {
        let error = ArchiveError::Record(index as u32);
        if row.parent != Some(0) || row.kind != RecordKind::Change || row.name.is_some() {
            return Err(error);
        }
        index += 1;
        match row.type_name.as_str() {
            "text_edit" if checked.records.is_empty() && row.fields.len() == 1 => {
                let span = row.span.ok_or(error)?;
                let Some(ArchiveValue::Text(replacement)) = field_value(row, "replacement") else {
                    return Err(error);
                };
                if span.file != 0
                    || span.start < text_end
                    || span.start > span.end
                    || span.end > base_bytes
                {
                    return Err(error);
                }
                let length = u32::try_from(replacement.len()).map_err(|_| error)?;
                bytes += i128::from(length) - i128::from(span.end - span.start);
                text_end = span.end;
                checked.text.push(PatchText {
                    range: span.start as usize..span.end as usize,
                    replacement,
                });
            }
            "record_edit" if row.span.is_none() && row.fields.len() == 2 => {
                let lo = patch_count(row, "start", error)?;
                let hi = patch_count(row, "end", error)?;
                if lo < rows_end || lo > hi || hi > base_rows {
                    return Err(error);
                }
                let start = index;
                while let Some(record) = patch
                    .records
                    .get(index)
                    .filter(|row| row.parent == Some(start as u32 - 1))
                {
                    let target =
                        i128::from(lo) + rows - i128::from(base_rows) + (index - start) as i128;
                    validate_literal_patch_row(record, checked, index, target)?;
                    index += 1;
                }
                rows += (index - start) as i128 - i128::from(hi - lo);
                rows_end = hi;
                checked.records.push(PatchRows {
                    range: lo as usize..hi as usize,
                    replacement: &patch.records[start..index],
                });
            }
            _ => return Err(error),
        }
    }
    if bytes != i128::from(checked.target_bytes) || rows != i128::from(checked.target_rows) {
        return Err(ArchiveError::Record(0));
    }
    Ok(())
}

fn validate_literal_patch_row(
    row: &ArchiveRecord,
    patch: &CheckedPatch<'_>,
    index: usize,
    target: i128,
) -> Result<(), ArchiveError> {
    let error = ArchiveError::Record(index as u32);
    let legal = match patch.kind {
        ArchiveKind::Syntax => matches!(
            row.kind,
            RecordKind::SyntaxNode | RecordKind::SyntaxToken | RecordKind::Diagnostic
        ),
        ArchiveKind::Outline => matches!(
            row.kind,
            RecordKind::File | RecordKind::OutlineNode | RecordKind::Diagnostic
        ),
        _ => false,
    };
    let Some(parent) = row
        .fields
        .last()
        .filter(|field| field.name == "target_parent")
    else {
        return Err(error);
    };
    if !legal
        || !match parent.value {
            ArchiveValue::Count(parent) => i128::from(parent) < target,
            ArchiveValue::Flag(false) => target == 0,
            _ => false,
        }
    {
        return Err(error);
    }
    let span_ok = |span: &ArchiveSpan| {
        span.file == 1 && span.start <= span.end && span.end <= patch.target_bytes
    };
    if row.span.as_ref().is_some_and(|span| !span_ok(span))
        || row.fields[..row.fields.len() - 1].iter().any(|field| {
            field.name == "target_parent"
                || !match &field.value {
                    ArchiveValue::Span(span) => span_ok(span),
                    ArchiveValue::Spans(spans) => spans.iter().all(span_ok),
                    ArchiveValue::File(file) => *file == 1,
                    ArchiveValue::Text(_) | ArchiveValue::Count(_) => true,
                    _ => false,
                }
        })
    {
        return Err(error);
    }
    Ok(())
}

fn replay_snapshot(
    before: &Archive,
    old: &str,
    patch: CheckedPatch<'_>,
) -> Result<Archive, ArchiveError> {
    let mut text = String::new();
    text.try_reserve_exact(patch.target_bytes as usize)
        .map_err(|_| ArchiveError::Limit(ArchiveLimit::TextBytes))?;
    let mut cursor = 0;
    for edit in patch.text {
        let preserved = old
            .get(cursor..edit.range.start)
            .ok_or(ArchiveError::Source(0))?;
        let _ = old.get(edit.range.clone()).ok_or(ArchiveError::Source(0))?;
        text.push_str(preserved);
        text.push_str(edit.replacement);
        cursor = edit.range.end;
    }
    text.push_str(old.get(cursor..).ok_or(ArchiveError::Source(0))?);
    if text.len() != patch.target_bytes as usize {
        return Err(ArchiveError::Source(1));
    }

    let positions = patch_record_positions(&before.records)?;
    let mut replay = ReplayedRecords {
        rows: Vec::new(),
        ancestors: Vec::new(),
        previous_start: 0,
    };
    replay
        .rows
        .try_reserve_exact(patch.target_rows as usize)
        .map_err(|_| ArchiveError::Limit(ArchiveLimit::Entries))?;
    let mut cursor = 0;
    for edit in patch.records {
        let kept = cursor..edit.range.start;
        let rows = before
            .records
            .get(kept.clone())
            .ok_or(ArchiveError::Record(0))?;
        let positions = positions.get(kept).ok_or(ArchiveError::Record(0))?;
        replay.copy_range(rows, positions)?;
        replay.insert(edit.replacement)?;
        cursor = edit.range.end;
    }
    let tail = before
        .records
        .get(cursor..)
        .ok_or(ArchiveError::Record(0))?;
    replay.copy_range(tail, &positions[cursor..])?;
    if replay.rows.len() != patch.target_rows as usize {
        return Err(ArchiveError::Record(0));
    }
    let mut file = patch_file(patch.after);
    file.text = Some(text);
    Ok(Archive {
        version: ARCHIVE_VERSION,
        kind: patch.kind,
        files: vec![file],
        records: replay.rows,
    })
}

include!("serialization_patch_records.rs");
