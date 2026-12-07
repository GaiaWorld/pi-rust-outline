use sha2::{Digest as _, Sha256};

#[derive(Clone, Copy)]
struct PatchRecordPosition {
    depth: u32,
    previous_start: u32,
}

fn patch_record_positions(
    records: &[ArchiveRecord],
) -> Result<Vec<PatchRecordPosition>, ArchiveError> {
    let mut positions = Vec::with_capacity(records.len());
    let mut ancestors = Vec::new();
    let mut previous_start = 0;
    for (index, row) in records.iter().enumerate() {
        while ancestors.last().copied() != row.parent {
            ancestors.pop().ok_or(ArchiveError::Record(index as u32))?;
        }
        positions.push(PatchRecordPosition {
            depth: ancestors.len() as u32,
            previous_start,
        });
        ancestors.push(index as u32);
        previous_start = row.span.map_or(previous_start, |span| span.start);
    }
    Ok(positions)
}

// 以固定宽度及文本长度编码每个字段。摘要独立于编解码器和宿主机的整数布局。
struct SnapshotDigest(Sha256);

impl SnapshotDigest {
    fn count(&mut self, value: u32) {
        self.0.update(value.to_le_bytes());
    }

    fn text(&mut self, value: &str) {
        self.0.update((value.len() as u64).to_le_bytes());
        self.0.update(value.as_bytes());
    }

    fn optional_text(&mut self, value: Option<&str>) {
        self.0.update([u8::from(value.is_some())]);
        if let Some(value) = value {
            self.text(value);
        }
    }

    fn span(&mut self, span: ArchiveSpan, anchor: u32) {
        self.count(span.file);
        self.0
            .update((i64::from(span.start) - i64::from(anchor)).to_le_bytes());
        self.0
            .update((i64::from(span.end) - i64::from(anchor)).to_le_bytes());
    }

    fn record(
        &mut self,
        row: &ArchiveRecord,
        parent: Option<u32>,
        anchor: u32,
        error: ArchiveError,
    ) -> Result<(), ArchiveError> {
        self.0.update([match row.kind {
            RecordKind::File => 0,
            RecordKind::SyntaxNode => 1,
            RecordKind::SyntaxToken => 2,
            RecordKind::OutlineNode => 3,
            RecordKind::Diagnostic => 4,
            _ => return Err(error),
        }]);
        if row.owner.is_some() {
            return Err(error);
        }
        self.count(parent.unwrap_or(u32::MAX));
        self.text(&row.type_name);
        self.optional_text(row.name.as_deref());
        self.0.update([u8::from(row.span.is_some())]);
        if let Some(span) = row.span {
            self.span(span, anchor);
        }
        self.count(row.fields.len() as u32);
        for field in &row.fields {
            self.text(&field.name);
            match &field.value {
                ArchiveValue::Text(text) => {
                    self.0.update([0]);
                    self.text(text);
                }
                ArchiveValue::Count(count) => {
                    self.0.update([1]);
                    self.count(*count);
                }
                ArchiveValue::File(file) => {
                    self.0.update([2]);
                    self.count(*file);
                }
                ArchiveValue::Span(span) => {
                    self.0.update([3]);
                    self.span(*span, anchor);
                }
                ArchiveValue::Spans(spans) => {
                    self.0.update([4]);
                    self.count(spans.len() as u32);
                    for &span in spans {
                        self.span(span, anchor);
                    }
                }
                _ => return Err(error),
            }
        }
        Ok(())
    }
}

fn snapshot_digest(
    archive: &Archive,
    file: &ArchiveFile,
    text: &str,
) -> Result<String, ArchiveError> {
    let mut digest = SnapshotDigest(Sha256::new());
    digest.text("pi-rust-outline/snapshot");
    digest.count(archive.version);
    digest
        .0
        .update([u8::from(archive.kind == ArchiveKind::Outline)]);
    digest.text(&file.file_id);
    digest.text(&file.revision);
    digest.count(file.edition.ok_or(ArchiveError::File(0))?);
    digest.text(text);
    digest.count(archive.records.len() as u32);
    for (id, row) in archive.records.iter().enumerate() {
        digest.record(row, row.parent, 0, ArchiveError::Record(id as u32))?;
    }
    Ok(format!("{:x}", digest.0.finalize()))
}

fn patch_record_keys(records: &[ArchiveRecord]) -> Result<Vec<[u8; 32]>, ArchiveError> {
    let positions = patch_record_positions(records)?;
    records
        .iter()
        .zip(positions)
        .enumerate()
        .map(|(index, (row, position))| {
            let mut digest = SnapshotDigest(Sha256::new());
            digest.record(
                row,
                Some(position.depth),
                position.previous_start,
                ArchiveError::Record(index as u32),
            )?;
            Ok(digest.0.finalize().into())
        })
        .collect()
}

fn map_patch_row(
    row: &mut ArchiveRecord,
    file: u32,
    offset: i64,
    error: ArchiveError,
) -> Result<(), ArchiveError> {
    let map = |span: &mut ArchiveSpan| {
        span.file = file;
        span.start = u32::try_from(i64::from(span.start) + offset).map_err(|_| error)?;
        span.end = u32::try_from(i64::from(span.end) + offset).map_err(|_| error)?;
        Ok(())
    };
    if let Some(span) = &mut row.span {
        map(span)?;
    }
    for field in &mut row.fields {
        match &mut field.value {
            ArchiveValue::File(value) => *value = file,
            ArchiveValue::Span(span) => map(span)?,
            ArchiveValue::Spans(spans) => {
                for span in spans {
                    map(span)?;
                }
            }
            _ => {}
        }
    }
    Ok(())
}

struct ReplayedRecords {
    rows: Vec<ArchiveRecord>,
    ancestors: Vec<u32>,
    previous_start: u32,
}

impl ReplayedRecords {
    fn push(&mut self, row: ArchiveRecord) {
        self.previous_start = row.span.map_or(self.previous_start, |span| span.start);
        self.ancestors.push(self.rows.len() as u32);
        self.rows.push(row);
    }

    fn copy_range(
        &mut self,
        rows: &[ArchiveRecord],
        positions: &[PatchRecordPosition],
    ) -> Result<(), ArchiveError> {
        for (row, position) in rows.iter().zip(positions) {
            let error = ArchiveError::Record(self.rows.len() as u32);
            let depth = position.depth as usize;
            if depth > self.ancestors.len() {
                return Err(error);
            }
            self.ancestors.truncate(depth);
            let offset = i64::from(self.previous_start) - i64::from(position.previous_start);
            let mut row = row.clone();
            row.parent = self.ancestors.last().copied();
            map_patch_row(&mut row, 0, offset, error)?;
            self.push(row);
        }
        Ok(())
    }

    fn insert(&mut self, records: &[ArchiveRecord]) -> Result<(), ArchiveError> {
        for row in records {
            let error = ArchiveError::Record(self.rows.len() as u32);
            let mut row = row.clone();
            row.parent = match row.fields.pop() {
                Some(ArchiveField {
                    value: ArchiveValue::Count(parent),
                    ..
                }) => Some(parent),
                Some(ArchiveField {
                    value: ArchiveValue::Flag(false),
                    ..
                }) => None,
                _ => return Err(error),
            };
            while self.ancestors.last().copied() != row.parent {
                self.ancestors.pop().ok_or(error)?;
            }
            map_patch_row(&mut row, 0, 0, error)?;
            self.push(row);
        }
        Ok(())
    }
}
