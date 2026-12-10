use crate::symbols::{
    IndexedSymbol, SymbolData, SymbolError, SymbolKind, SymbolLimits, SymbolLocation, SymbolModule,
    SymbolOccurrenceKind, SymbolRecord, SymbolRecordKey, SymbolReference, SymbolReferenceKind,
    TraitImplementation,
};

struct SymbolUpdateHeader<'a> {
    scope: u64,
    before: u64,
    after: u64,
    before_complete: bool,
    complete: bool,
    digests: Option<(&'a str, &'a str)>,
}

struct SymbolUpdateRow<'a> {
    key: SymbolRecordKey,
    remove: bool,
    record: &'a ArchiveRecord,
}

enum SymbolWireRecord {
    Module(SymbolModule),
    Symbol(IndexedSymbol),
    Reference(SymbolReference),
    Implementation(TraitImplementation),
}

impl<C: Codec> Serializer<C> {
    fn capture_symbol_index_inner(&self, index: &SymbolIndex) -> pi_result::Result<Archive> {
        write_symbol_index(index, self.limits).map_err(patch_error)
    }

    fn capture_symbol_update_inner(
        &self,
        diff: &SymbolDiff<'_>,
    ) -> pi_result::Result<SnapshotUpdate> {
        let base_digest = symbol_index_digest(diff.before()).map_err(patch_error)?;
        let target_digest = symbol_index_digest(diff.after()).map_err(patch_error)?;
        let header = SymbolUpdateHeader {
            scope: diff.before().scope(),
            before: diff.before().snapshot(),
            after: diff.after().snapshot(),
            before_complete: diff.before().is_complete(),
            complete: diff.after().is_complete(),
            digests: Some((&base_digest, &target_digest)),
        };
        let patch = write_symbol_update(diff, &header, self.limits).map_err(patch_error)?;
        let header = SymbolUpdateHeader {
            digests: None,
            ..header
        };
        let diff = write_symbol_update(diff, &header, self.limits).map_err(patch_error)?;
        Ok(SnapshotUpdate { diff, patch })
    }

    fn restore_symbol_index_inner(&self, archive: &Archive) -> pi_result::Result<SymbolIndex> {
        let data = read_symbol_index(archive, self.limits).map_err(patch_error)?;
        SymbolIndex::from_data(data, symbol_limits(self.limits)).map_err(symbol_archive_error)
    }

    fn apply_symbol_patch_inner(
        &self,
        before: &Archive,
        patch: &Archive,
    ) -> pi_result::Result<Archive> {
        let old = read_symbol_index(before, self.limits).map_err(patch_error)?;
        SymbolIndex::validate_data(&old, symbol_limits(self.limits))
            .map_err(symbol_archive_error)?;
        let (header, changes) = read_symbol_update(patch, self.limits).map_err(patch_error)?;
        let (base, target) = header
            .digests
            .ok_or_else(|| patch_error(ArchiveError::Kind(patch.kind)))?;
        if (old.scope, old.snapshot, old.complete)
            != (header.scope, header.before, header.before_complete)
        {
            return Err(symbol_update_error(
                ErrorKind::Conflict,
                "symbol_base",
                format!(
                    "补丁范围 {}、基础版本 {}，接收范围 {}、版本 {}",
                    header.scope, header.before, old.scope, old.snapshot,
                ),
            ));
        }
        let actual = symbol_archive_digest(before).map_err(patch_error)?;
        if actual != base {
            return Err(symbol_update_error(
                ErrorKind::Conflict,
                "symbol_base_digest",
                format!("应为 SHA-256 {base}，实为 {actual}"),
            ));
        }
        let mut rows: BTreeMap<_, _> = symbol_keys(&old).zip(&before.records[1..]).collect();
        for change in changes {
            if change.remove {
                if rows.remove(&change.key).is_none() {
                    return Err(symbol_update_error(
                        ErrorKind::Corrupted,
                        "symbol_replay",
                        format!("补丁删除了不存在的记录 {:?}", change.key),
                    ));
                }
            } else {
                rows.insert(change.key, change.record);
            }
        }
        let mut builder =
            symbol_index_builder(header.scope, header.after, header.complete, self.limits)
                .map_err(patch_error)?;
        for row in rows.into_values() {
            write_symbol_cells(
                &mut builder,
                &row.type_name,
                symbol_cells(row).map_err(patch_error)?,
            )
            .map_err(patch_error)?;
        }
        let archive = builder.data;
        let actual = symbol_archive_digest(&archive).map_err(patch_error)?;
        if actual != target {
            return Err(symbol_update_error(
                ErrorKind::Corrupted,
                "symbol_target_digest",
                format!("应为 SHA-256 {target}，实为 {actual}"),
            ));
        }
        let candidate = read_symbol_index(&archive, self.limits).map_err(patch_error)?;
        SymbolIndex::validate_data(&candidate, symbol_limits(self.limits))
            .map_err(symbol_archive_error)?;
        Ok(archive)
    }
}

fn symbol_archive_error(error: SymbolError) -> pi_result::Error {
    let kind = if error == SymbolError::Limit {
        ErrorKind::ResourceExhausted
    } else {
        ErrorKind::Corrupted
    };
    Report::new(error)
        .attach(Stage("symbol_archive"))
        .change_context(kind)
}

fn symbol_update_error(kind: ErrorKind, stage: &'static str, message: String) -> pi_result::Error {
    Report::new(ArchiveError::Record(0))
        .attach(Stage(stage))
        .attach(message)
        .change_context(kind)
}

fn symbol_limits(limits: ArchiveLimits) -> SymbolLimits {
    SymbolLimits {
        entries: limits.entries,
        text_bytes: limits.text_bytes,
    }
}

impl Archive {
    fn bind_symbols_inner<'a>(
        &'a self,
        index: &'a SymbolIndex,
    ) -> pi_result::Result<SymbolArchiveBinding<'a>> {
        check_version(self).map_err(patch_error)?;
        if !matches!(self.kind, ArchiveKind::Outline | ArchiveKind::Syntax) {
            return Err(patch_error(ArchiveError::Kind(self.kind)));
        }
        let mut sources = Vec::with_capacity(self.files.len());
        for (number, file) in self.files.iter().enumerate() {
            let invalid = || patch_error(ArchiveError::File(number as u32));
            let version = FileVersion {
                file_id: decimal(&file.file_id).ok_or_else(invalid)?,
                revision: decimal(&file.revision).ok_or_else(invalid)?,
            };
            let Some(text) = file.text.as_deref() else {
                sources.push(None);
                continue;
            };
            let edition = file.edition.and_then(symbol_edition).ok_or_else(invalid)?;
            sources.push(
                index
                    .verify_source(version, edition, text)?
                    .then_some((version, edition)),
            );
        }
        Ok(SymbolArchiveBinding {
            archive: self,
            index,
            sources,
        })
    }
}

impl<'a> SymbolArchiveBinding<'a> {
    fn in_record_inner(&self, record: u32) -> pi_result::Result<Vec<SymbolOccurrence<'a>>> {
        let invalid = || patch_error(ArchiveError::Record(record));
        let row = self
            .archive
            .records
            .get(record as usize)
            .ok_or_else(invalid)?;
        let (site, outline) = match (self.archive.kind, row.kind) {
            (ArchiveKind::Outline, RecordKind::OutlineNode) => {
                let name = span_field(row, "name_span");
                let Some(mut site) = span_field(row, "signature").or(name) else {
                    return Ok(Vec::new());
                };
                let container = row.span.ok_or_else(invalid)?;
                if !contains_span(container, site)
                    || self.archive.source_text(container).is_none()
                    || name.is_some_and(|name| {
                        !contains_span(site, name)
                            || self.archive.source_text(name).is_none_or(|text| {
                                text.is_empty() || Some(text) != row.name.as_deref()
                            })
                    })
                {
                    return Err(invalid());
                }
                let mut name_only = false;
                if let Some(body) = span_field(row, "body") {
                    let body_text = self.archive.source_text(body).ok_or_else(invalid)?;
                    if !contains_span(container, body)
                        || site.end > body.start
                        || (row.type_name == "function"
                            && (!body_text.starts_with('{') || body.end != container.end))
                    {
                        return Err(invalid());
                    }
                } else if row.type_name == "function" {
                    let suffix = ArchiveSpan {
                        start: site.end,
                        ..container
                    };
                    // 无主体证据时，分号确认仅声明。残缺的函数仅查已校对的名称。
                    // 参见 test_symbol_archives_reject_bad_relations_and_wrong_sources。
                    if self.archive.source_text(suffix).ok_or_else(invalid)?.trim() != ";" {
                        let Some(name) = name else {
                            return Ok(Vec::new());
                        };
                        site = name;
                        name_only = true;
                    }
                }
                (site, Some((container, name, name_only)))
            }
            (ArchiveKind::Syntax, RecordKind::SyntaxNode | RecordKind::SyntaxToken) => {
                let Some(site) = row.span else {
                    return Ok(Vec::new());
                };
                (site, None)
            }
            _ => return Err(invalid()),
        };
        if self.archive.source_text(site).is_none() {
            return Err(invalid());
        }
        let source = self.sources.get(site.file as usize).ok_or_else(invalid)?;
        match (source, outline) {
            (Some((file, edition)), Some((item, name, name_only))) => {
                let mut hits = self.index.in_verified_outline(
                    *file,
                    *edition,
                    site.start..site.end,
                    item.start..item.end,
                    name.map(|name| name.start..name.end),
                )?;
                if name_only {
                    hits.retain(|hit| {
                        matches!(
                            hit.kind,
                            SymbolOccurrenceKind::Declaration | SymbolOccurrenceKind::Definition
                        )
                    });
                }
                Ok(hits)
            }
            (Some((file, edition)), None) => {
                self.index
                    .in_verified_range(*file, *edition, site.start..site.end)
            }
            (None, _) => Ok(Vec::new()),
        }
    }
}

fn validate_symbol_archive(archive: &Archive, limits: ArchiveLimits) -> Result<(), ArchiveError> {
    match archive.kind {
        ArchiveKind::SymbolIndex => {
            let data = read_symbol_index(archive, limits)?;
            SymbolIndex::validate_data(&data, symbol_limits(limits)).map_err(|error| {
                if error == SymbolError::Limit {
                    ArchiveError::Limit(ArchiveLimit::Entries)
                } else {
                    ArchiveError::Record(0)
                }
            })
        }
        ArchiveKind::SymbolDiff | ArchiveKind::SymbolPatch => {
            read_symbol_update(archive, limits).map(|_| ())
        }
        kind => Err(ArchiveError::Kind(kind)),
    }
}

fn symbol_index_builder(
    scope: u64,
    number: u64,
    complete: bool,
    limits: ArchiveLimits,
) -> Result<ArchiveBuilder, ArchiveError> {
    let mut builder = ArchiveBuilder::new(ArchiveKind::SymbolIndex, limits);
    let root = builder.row(None, RecordKind::Build, "symbol_index", None, None)?;
    builder.id(root, "scope", scope)?;
    builder.id(root, "snapshot", number)?;
    builder.field(root, "complete", ArchiveValue::Flag(complete))?;
    Ok(builder)
}

fn write_symbol_index(index: &SymbolIndex, limits: ArchiveLimits) -> Result<Archive, ArchiveError> {
    let mut builder =
        symbol_index_builder(index.scope(), index.snapshot(), index.is_complete(), limits)?;
    for record in index.records() {
        write_live_symbol_record(&mut builder, record, false, false)?;
    }
    Ok(builder.data)
}

fn write_symbol_update(
    diff: &SymbolDiff<'_>,
    head: &SymbolUpdateHeader<'_>,
    limits: ArchiveLimits,
) -> Result<Archive, ArchiveError> {
    let is_patch = head.digests.is_some();
    let (kind, name) = if is_patch {
        (ArchiveKind::SymbolPatch, "symbol_patch")
    } else {
        (ArchiveKind::SymbolDiff, "symbol_diff")
    };
    let mut builder = ArchiveBuilder::new(kind, limits);
    let root = builder.row(None, RecordKind::Diff, name, None, None)?;
    builder.id(root, "scope", head.scope)?;
    builder.id(root, "before", head.before)?;
    builder.id(root, "after", head.after)?;
    builder.field(
        root,
        "before_complete",
        ArchiveValue::Flag(head.before_complete),
    )?;
    builder.field(root, "complete", ArchiveValue::Flag(head.complete))?;
    if let Some((base, target)) = head.digests {
        builder.text(root, "base_digest", base)?;
        builder.text(root, "target_digest", target)?;
    }
    for change in diff.replay_changes() {
        if !is_patch && !change.is_semantic() {
            continue;
        }
        if let Some(record) = change
            .before
            .filter(|_| !is_patch || change.after.is_none())
        {
            write_live_symbol_record(&mut builder, record, true, is_patch)?;
        }
        if let Some(record) = change.after {
            write_live_symbol_record(&mut builder, record, false, false)?;
        }
    }
    Ok(builder.data)
}

fn write_symbol_cells(
    builder: &mut ArchiveBuilder,
    name: &str,
    cells: &[String],
) -> Result<(), ArchiveError> {
    let row = builder.row(Some(0), RecordKind::Subject, name, None, None)?;
    builder.budget.entries(cells.len())?;
    for cell in cells {
        builder.budget.text(cell)?;
    }
    builder.field(row, "data", ArchiveValue::Texts(cells.to_vec()))
}

fn write_live_symbol_record(
    builder: &mut ArchiveBuilder,
    record: SymbolRecord<'_>,
    remove: bool,
    key_only: bool,
) -> Result<(), ArchiveError> {
    let name = symbol_record_name(record);
    let row = if remove {
        builder.row(
            Some(0),
            RecordKind::Subject,
            &format!("remove_{name}"),
            None,
            None,
        )?
    } else {
        builder.row(Some(0), RecordKind::Subject, name, None, None)?
    };
    let mut cells = Vec::new();
    let mut write = |value: &str| {
        builder.budget.entries(1)?;
        builder.budget.text(value)?;
        cells.push(value.to_owned());
        Ok(())
    };
    match (key_only, record.key()) {
        (true, SymbolRecordKey::Module(id) | SymbolRecordKey::Symbol(id)) => {
            write(&id.to_string())?
        }
        _ => visit_symbol_cells(record, write)?,
    }
    builder.field(row, "data", ArchiveValue::Texts(cells))
}

fn symbol_record_name(record: SymbolRecord<'_>) -> &'static str {
    match record {
        SymbolRecord::Module(_) => "symbol_module",
        SymbolRecord::Symbol(_) => "symbol",
        SymbolRecord::Reference(_) => "symbol_reference",
        SymbolRecord::Implementation(_) => "trait_implementation",
    }
}

fn symbol_cell_count(record: SymbolRecord<'_>) -> Result<u32, ArchiveError> {
    let count = match record {
        SymbolRecord::Module(module) => 13 + module.module_path.len() as u64,
        SymbolRecord::Symbol(symbol) => {
            let locations = symbol.declarations().len() as u64
                + symbol.definitions().len() as u64
                + u64::from(symbol.static_type().is_some());
            5 + 3 * locations
        }
        SymbolRecord::Reference(_) => 6,
        SymbolRecord::Implementation(_) => 5,
    };
    u32::try_from(count).map_err(|_| ArchiveError::Limit(ArchiveLimit::Entries))
}

fn visit_symbol_cells(
    record: SymbolRecord<'_>,
    mut write: impl FnMut(&str) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    match record {
        SymbolRecord::Module(module) => {
            write(&module.id.to_string())?;
            write(&module.crate_instance_id.to_string())?;
            write(&edition_number(module.edition).to_string())?;
            write(&module.path.root_id().to_string())?;
            write(module.path.relative())?;
            write(&module.file.file_id.to_string())?;
            write(&module.file.revision.to_string())?;
            write(&module.source_len.to_string())?;
            write(&hex_symbol_digest(&module.source_digest))?;
            write(&module.range.start.to_string())?;
            write(&module.range.end.to_string())?;
            write(if module.complete { "1" } else { "0" })?;
            write(&hex_symbol_digest(&module.build_digest))?;
            for segment in &module.module_path {
                write(segment)?;
            }
        }
        SymbolRecord::Symbol(symbol) => {
            write(&symbol.id().to_string())?;
            write(symbol_kind_name(symbol.kind()))?;
            write(symbol.name())?;
            for group in [symbol.declarations(), symbol.definitions()] {
                write(&group.len().to_string())?;
                for &site in group {
                    visit_symbol_location(site, &mut write)?;
                }
            }
            if let Some(site) = symbol.static_type() {
                visit_symbol_location(site, &mut write)?;
            }
        }
        SymbolRecord::Reference(reference) => {
            write(&reference.target.to_string())?;
            visit_symbol_location(reference.location, &mut write)?;
            write(symbol_reference_name(reference.kind))?;
            write(&reference.owner.map(|id| id.to_string()).unwrap_or_default())?;
        }
        SymbolRecord::Implementation(implementation) => {
            write(&implementation.trait_symbol.to_string())?;
            visit_symbol_location(implementation.location, &mut write)?;
            write(
                &implementation
                    .self_type
                    .map(|id| id.to_string())
                    .unwrap_or_default(),
            )?;
        }
    }
    Ok(())
}

fn visit_symbol_location(
    site: SymbolLocation,
    write: &mut impl FnMut(&str) -> Result<(), ArchiveError>,
) -> Result<(), ArchiveError> {
    write(&site.module.to_string())?;
    write(&site.start.to_string())?;
    write(&site.end.to_string())
}

fn read_symbol_index(archive: &Archive, limits: ArchiveLimits) -> Result<SymbolData, ArchiveError> {
    if archive.kind != ArchiveKind::SymbolIndex {
        return Err(ArchiveError::Kind(archive.kind));
    }
    let (root, rows, mut budget) = module_archive_rows(archive, limits)?;
    check_symbol_root(
        root,
        RecordKind::Build,
        "symbol_index",
        &["scope", "snapshot", "complete"],
        &mut budget,
    )?;
    let error = ArchiveError::Record(0);
    let mut data = SymbolData {
        scope: module_id_field(root, "scope").ok_or(error)?,
        snapshot: module_id_field(root, "snapshot").ok_or(error)?,
        complete: symbol_flag(root, "complete").ok_or(error)?,
        modules: Vec::new(),
        symbols: Vec::new(),
        references: Vec::new(),
        implementations: Vec::new(),
    };
    let mut last = None;
    for (i, row) in rows.iter().enumerate() {
        let error = ArchiveError::Record(i as u32 + 1);
        let cells = check_symbol_cells(row, &mut budget, error)?;
        let record = read_symbol_record(&row.type_name, cells, error)?;
        let key = record.key();
        if last.is_some_and(|previous| previous >= key) {
            return Err(error);
        }
        last = Some(key);
        match record {
            SymbolWireRecord::Module(module) => data.modules.push(module),
            SymbolWireRecord::Symbol(symbol) => data.symbols.push(symbol),
            SymbolWireRecord::Reference(reference) => data.references.push(reference),
            SymbolWireRecord::Implementation(implementation) => {
                data.implementations.push(implementation)
            }
        }
    }
    Ok(data)
}

fn read_symbol_update(
    archive: &Archive,
    limits: ArchiveLimits,
) -> Result<(SymbolUpdateHeader<'_>, Vec<SymbolUpdateRow<'_>>), ArchiveError> {
    let is_patch = match archive.kind {
        ArchiveKind::SymbolPatch => true,
        ArchiveKind::SymbolDiff => false,
        kind => return Err(ArchiveError::Kind(kind)),
    };
    let (root, rows, mut budget) = module_archive_rows(archive, limits)?;
    let names = [
        "scope",
        "before",
        "after",
        "before_complete",
        "complete",
        "base_digest",
        "target_digest",
    ];
    let name = if is_patch {
        "symbol_patch"
    } else {
        "symbol_diff"
    };
    check_symbol_root(
        root,
        RecordKind::Diff,
        name,
        &names[..if is_patch { 7 } else { 5 }],
        &mut budget,
    )?;
    let error = ArchiveError::Record(0);
    let digests = if is_patch {
        Some((
            patch_digest(archive, "base_digest")?,
            patch_digest(archive, "target_digest")?,
        ))
    } else {
        None
    };
    let head = SymbolUpdateHeader {
        scope: module_id_field(root, "scope").ok_or(error)?,
        before: module_id_field(root, "before").ok_or(error)?,
        after: module_id_field(root, "after").ok_or(error)?,
        before_complete: symbol_flag(root, "before_complete").ok_or(error)?,
        complete: symbol_flag(root, "complete").ok_or(error)?,
        digests,
    };
    if head.before == head.after
        && (!rows.is_empty()
            || head.before_complete != head.complete
            || digests.is_some_and(|(a, b)| a != b))
    {
        return Err(error);
    }
    let mut last = None;
    let mut changes = Vec::with_capacity(rows.len());
    for (i, row) in rows.iter().enumerate() {
        let error = ArchiveError::Record(i as u32 + 1);
        let cells = check_symbol_cells(row, &mut budget, error)?;
        let remove_name = row.type_name.strip_prefix("remove_");
        let name = remove_name.unwrap_or(&row.type_name);
        let remove = remove_name.is_some();
        let key = match (is_patch && remove, name, cells) {
            (true, "symbol_module", [id]) => SymbolRecordKey::Module(decimal(id).ok_or(error)?),
            (true, "symbol", [id]) => SymbolRecordKey::Symbol(decimal(id).ok_or(error)?),
            (true, "symbol_module" | "symbol", _) => return Err(error),
            _ => read_symbol_record(name, cells, error)?.key(),
        };
        let current = (key, !is_patch && !remove);
        if last.is_some_and(|previous| previous >= current) {
            return Err(error);
        }
        last = Some(current);
        changes.push(SymbolUpdateRow {
            key,
            remove,
            record: row,
        });
    }
    Ok((head, changes))
}

fn check_symbol_root(
    row: &ArchiveRecord,
    kind: RecordKind,
    name: &str,
    fields: &[&str],
    budget: &mut Budget,
) -> Result<(), ArchiveError> {
    let error = ArchiveError::Record(0);
    check_module_fields(row, fields.len(), budget, error)?;
    if row.kind != kind
        || row.type_name != name
        || !row
            .fields
            .iter()
            .map(|field| field.name.as_str())
            .eq(fields.iter().copied())
    {
        return Err(error);
    }
    Ok(())
}

fn check_symbol_cells<'a>(
    row: &'a ArchiveRecord,
    budget: &mut Budget,
    error: ArchiveError,
) -> Result<&'a [String], ArchiveError> {
    check_module_fields(row, 1, budget, error)?;
    if row.parent != Some(0) || row.kind != RecordKind::Subject {
        return Err(error);
    }
    symbol_cells(row).map_err(|_| error)
}

fn symbol_cells(row: &ArchiveRecord) -> Result<&[String], ArchiveError> {
    match field_value(row, "data") {
        Some(ArchiveValue::Texts(values)) => Ok(values),
        _ => Err(ArchiveError::Record(0)),
    }
}

fn symbol_flag(row: &ArchiveRecord, name: &str) -> Option<bool> {
    match field_value(row, name) {
        Some(ArchiveValue::Flag(flag)) => Some(*flag),
        _ => None,
    }
}

impl SymbolWireRecord {
    fn key(&self) -> SymbolRecordKey {
        match self {
            Self::Module(module) => SymbolRecordKey::Module(module.id),
            Self::Symbol(symbol) => SymbolRecordKey::Symbol(symbol.id),
            Self::Reference(reference) => SymbolRecordKey::Reference(*reference),
            Self::Implementation(implementation) => {
                SymbolRecordKey::Implementation(*implementation)
            }
        }
    }
}

fn symbol_keys(data: &SymbolData) -> impl Iterator<Item = SymbolRecordKey> + '_ {
    data.modules
        .iter()
        .map(|module| SymbolRecordKey::Module(module.id))
        .chain(
            data.symbols
                .iter()
                .map(|symbol| SymbolRecordKey::Symbol(symbol.id)),
        )
        .chain(
            data.references
                .iter()
                .copied()
                .map(SymbolRecordKey::Reference),
        )
        .chain(
            data.implementations
                .iter()
                .copied()
                .map(SymbolRecordKey::Implementation),
        )
}

fn read_symbol_record(
    name: &str,
    values: &[String],
    error: ArchiveError,
) -> Result<SymbolWireRecord, ArchiveError> {
    let mut fields = SymbolCells {
        remaining: values.iter(),
        error,
    };
    let key = fields.id()?;
    let record = match name {
        "symbol_module" => {
            let crate_instance_id = fields.id()?;
            let edition = symbol_edition(fields.count()?).ok_or(error)?;
            let path = VirtualPath::new(fields.id()?, fields.text()?).map_err(|_| error)?;
            let file = FileVersion {
                file_id: fields.id()?,
                revision: fields.id()?,
            };
            let source_len = fields.count()?;
            let source_digest = read_symbol_digest(fields.text()?).ok_or(error)?;
            let range = fields.count()?..fields.count()?;
            let complete = match fields.text()? {
                "0" => false,
                "1" => true,
                _ => return Err(error),
            };
            let build_digest = read_symbol_digest(fields.text()?).ok_or(error)?;
            let module_path: Vec<_> = fields.remaining.by_ref().cloned().collect();
            if path.relative().is_empty()
                || range.start > range.end
                || range.end > source_len
                || module_path
                    .iter()
                    .any(|segment| segment.is_empty() || segment.contains('\0'))
            {
                return Err(error);
            }
            SymbolWireRecord::Module(SymbolModule {
                id: key,
                crate_instance_id,
                module_path,
                path,
                file,
                edition,
                source_len,
                source_digest,
                build_digest,
                range,
                complete,
            })
        }
        "symbol" => {
            let kind = match fields.text()? {
                "type" => SymbolKind::Type,
                "static" => SymbolKind::Static,
                "function" => SymbolKind::Function,
                "trait" => SymbolKind::Trait,
                _ => return Err(error),
            };
            let name = fields.text()?.to_owned();
            let declarations = fields.locations()?;
            let definitions = fields.locations()?;
            let static_type = if fields.remaining.len() == 0 {
                None
            } else {
                Some(fields.location()?)
            };
            if name.is_empty()
                || name.contains('\0')
                || (static_type.is_some() && kind != SymbolKind::Static)
            {
                return Err(error);
            }
            SymbolWireRecord::Symbol(IndexedSymbol {
                id: key,
                name,
                kind,
                declarations,
                definitions,
                static_type,
            })
        }
        "symbol_reference" => {
            let location = fields.location()?;
            let kind = match fields.text()? {
                "value" => SymbolReferenceKind::Value,
                "type" => SymbolReferenceKind::Type,
                "static_type" => SymbolReferenceKind::StaticType,
                "call" => SymbolReferenceKind::Call,
                "import" => SymbolReferenceKind::Import,
                _ => return Err(error),
            };
            let owner = fields.optional_id()?;
            if kind == SymbolReferenceKind::StaticType && owner.is_none() {
                return Err(error);
            }
            SymbolWireRecord::Reference(SymbolReference {
                target: key,
                location,
                kind,
                owner,
            })
        }
        "trait_implementation" => SymbolWireRecord::Implementation(TraitImplementation {
            trait_symbol: key,
            location: fields.location()?,
            self_type: fields.optional_id()?,
        }),
        _ => return Err(error),
    };
    if fields.remaining.len() != 0 {
        return Err(error);
    }
    Ok(record)
}

struct SymbolCells<'a> {
    remaining: std::slice::Iter<'a, String>,
    error: ArchiveError,
}

impl<'a> SymbolCells<'a> {
    fn text(&mut self) -> Result<&'a str, ArchiveError> {
        self.remaining.next().map(String::as_str).ok_or(self.error)
    }

    fn id(&mut self) -> Result<u64, ArchiveError> {
        decimal(self.text()?).ok_or(self.error)
    }

    fn count(&mut self) -> Result<u32, ArchiveError> {
        u32::try_from(self.id()?).map_err(|_| self.error)
    }

    fn optional_id(&mut self) -> Result<Option<u64>, ArchiveError> {
        match self.text()? {
            "" => Ok(None),
            text => Ok(Some(decimal(text).ok_or(self.error)?)),
        }
    }

    fn location(&mut self) -> Result<SymbolLocation, ArchiveError> {
        let value = SymbolLocation {
            module: self.id()?,
            start: self.count()?,
            end: self.count()?,
        };
        if value.start >= value.end {
            return Err(self.error);
        }
        Ok(value)
    }

    fn locations(&mut self) -> Result<Vec<SymbolLocation>, ArchiveError> {
        let count = self.count()? as usize;
        if count > self.remaining.len() / 3 {
            return Err(self.error);
        }
        let mut locations = Vec::with_capacity(count);
        for _ in 0..count {
            let site = self.location()?;
            if locations.last().is_some_and(|previous| *previous >= site) {
                return Err(self.error);
            }
            locations.push(site);
        }
        Ok(locations)
    }
}

fn symbol_kind_name(kind: SymbolKind) -> &'static str {
    match kind {
        SymbolKind::Type => "type",
        SymbolKind::Static => "static",
        SymbolKind::Function => "function",
        SymbolKind::Trait => "trait",
    }
}

fn symbol_reference_name(kind: SymbolReferenceKind) -> &'static str {
    match kind {
        SymbolReferenceKind::Value => "value",
        SymbolReferenceKind::Type => "type",
        SymbolReferenceKind::StaticType => "static_type",
        SymbolReferenceKind::Call => "call",
        SymbolReferenceKind::Import => "import",
    }
}

fn symbol_edition(edition: u32) -> Option<RustEdition> {
    match edition {
        2015 => Some(RustEdition::Rust2015),
        2018 => Some(RustEdition::Rust2018),
        2021 => Some(RustEdition::Rust2021),
        2024 => Some(RustEdition::Rust2024),
        _ => None,
    }
}

fn hex_symbol_digest(hash: &[u8; 32]) -> String {
    use std::fmt::Write as _;
    let mut result = String::with_capacity(64);
    for byte in hash {
        write!(&mut result, "{byte:02x}").expect("写入字符串");
    }
    result
}

fn read_symbol_digest(text: &str) -> Option<[u8; 32]> {
    if text.len() != 64
        || !text
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return None;
    }
    let mut bytes = [0; 32];
    for (i, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&text[i * 2..i * 2 + 2], 16).ok()?;
    }
    Some(bytes)
}

// 摘要按已校验的快照根字段与正文计算，独立于外部编解码器和目标字节序。
fn symbol_archive_digest(archive: &Archive) -> Result<String, ArchiveError> {
    let root = archive.records.first().ok_or(ArchiveError::Record(0))?;
    let scope = module_id_field(root, "scope").ok_or(ArchiveError::Record(0))?;
    let snapshot = module_id_field(root, "snapshot").ok_or(ArchiveError::Record(0))?;
    let complete = symbol_flag(root, "complete").ok_or(ArchiveError::Record(0))?;
    let count = u32::try_from(archive.records.len() - 1)
        .map_err(|_| ArchiveError::Limit(ArchiveLimit::Entries))?;
    let mut digest = symbol_digest_header(scope, snapshot, complete, count);
    for row in &archive.records[1..] {
        symbol_digest_row(&mut digest, &row.type_name, symbol_cells(row)?)?;
    }
    Ok(format!("{:x}", digest.0.finalize()))
}

fn symbol_index_digest(index: &SymbolIndex) -> Result<String, ArchiveError> {
    let count = u32::try_from(index.records().count())
        .map_err(|_| ArchiveError::Limit(ArchiveLimit::Entries))?;
    let mut digest =
        symbol_digest_header(index.scope(), index.snapshot(), index.is_complete(), count);
    for record in index.records() {
        digest.text(symbol_record_name(record));
        digest.count(symbol_cell_count(record)?);
        visit_symbol_cells(record, |cell| {
            digest.text(cell);
            Ok(())
        })?;
    }
    Ok(format!("{:x}", digest.0.finalize()))
}

fn symbol_digest_header(scope: u64, number: u64, complete: bool, count: u32) -> SnapshotDigest {
    let mut digest = SnapshotDigest(Sha256::new());
    digest.text("pi-rust-outline/symbol-index");
    digest.count(SYMBOL_ARCHIVE_VERSION);
    digest.0.update(scope.to_le_bytes());
    digest.0.update(number.to_le_bytes());
    digest.0.update([u8::from(complete)]);
    digest.count(count);
    digest
}

fn symbol_digest_row(
    digest: &mut SnapshotDigest,
    name: &str,
    cells: &[String],
) -> Result<(), ArchiveError> {
    digest.text(name);
    digest
        .count(u32::try_from(cells.len()).map_err(|_| ArchiveError::Limit(ArchiveLimit::Entries))?);
    for cell in cells {
        digest.text(cell);
    }
    Ok(())
}
