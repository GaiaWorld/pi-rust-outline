use crate::comments::{Comment, CommentLookupError, CommentOwner, CommentOwnership};
use crate::inventory::VirtualPath;
use crate::source::{FileVersion, SourceSpan, SourceText};
use crate::syntax::ParseKey;

impl<C: Codec> Serializer<C> {
    fn capture_inner(&self, input: ArchiveInput<'_>) -> Result<Archive, ArchiveError> {
        capture_archive(input, self.limits)
    }

    fn encode_inner(&self, archive: &Archive) -> Result<Vec<u8>, CodecError<C::Error>> {
        validate_archive(archive, self.limits).map_err(CodecError::Archive)?;
        let mut output = BoundedOutput {
            bytes: Vec::new(),
            limit: self.limits.encoded_bytes as usize,
            exceeded: false,
        };
        let result = self.codec.encode(archive, &mut output);
        // 一次越界令本次输出失效，即使编解码器忽略写入错误。见 tests/serialization.rs #5。
        if output.exceeded {
            return Err(CodecError::Archive(ArchiveError::Limit(
                ArchiveLimit::EncodedBytes,
            )));
        }
        result.map_err(CodecError::Codec)?;
        Ok(output.bytes)
    }

    fn decode_inner(
        &self,
        input: &[u8],
        expected: Option<ArchiveKind>,
    ) -> Result<Archive, CodecError<C::Error>> {
        if input.len() > self.limits.encoded_bytes as usize {
            return Err(CodecError::Archive(ArchiveError::Limit(
                ArchiveLimit::EncodedBytes,
            )));
        }
        let archive = self.codec.decode(input).map_err(CodecError::Codec)?;
        check_version(&archive).map_err(CodecError::Archive)?;
        if expected.is_some_and(|kind| kind != archive.kind) {
            return Err(CodecError::Archive(ArchiveError::Kind(archive.kind)));
        }
        validate_archive(&archive, self.limits).map_err(CodecError::Archive)?;
        Ok(archive)
    }
}

struct BoundedOutput {
    bytes: Vec<u8>,
    limit: usize,
    exceeded: bool,
}

impl io::Write for BoundedOutput {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        if self.exceeded || bytes.len() > self.limit - self.bytes.len() {
            self.exceeded = true;
            return Err(io::Error::other("档案的编码字节数超出限额"));
        }
        self.bytes.extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Archive {
    fn source_text_inner(&self, span: ArchiveSpan) -> Option<&str> {
        let text = self.files.get(span.file as usize)?.text.as_deref()?;
        text.get(span.start as usize..span.end as usize)
    }

    fn module_paths_for_file_inner(&self, file_id: u64) -> pi_result::Result<Vec<ArchiveModulePath<'_>>> {
        read_module_paths(self, file_id).map_err(|error| {
            let kind = match error {
                ArchiveError::Version(_) => pi_result::ErrorKind::Unsupported,
                ArchiveError::Limit(_) => pi_result::ErrorKind::ResourceExhausted,
                _ => pi_result::ErrorKind::InvalidInput,
            };
            pi_result::Report::new(error)
                .attach(pi_result::Stage("module_paths_for_file"))
                .attach("模块路径查询需要由 ArchiveInput::Modules 捕获的档案")
                .change_context(kind)
        })
    }

    fn bind_syntax_inner<'a>(
        &'a self,
        file: u32,
        parsed: &'a ParsedFile,
        index: &'a CommentIndex,
    ) -> Result<ArchiveBinding<'a, ParsedFile>, ArchiveError> {
        check_binding(self, file, parsed.key(), parsed.source(), index)?;
        Ok(ArchiveBinding {
            archive: self,
            file,
            view: parsed,
            index,
        })
    }

    fn bind_outline_inner<'a>(
        &'a self,
        file: u32,
        outline: &'a FileOutline,
        index: &'a CommentIndex,
    ) -> Result<ArchiveBinding<'a, FileOutline>, ArchiveError> {
        check_binding(self, file, outline.key(), outline.source(), index)?;
        Ok(ArchiveBinding {
            archive: self,
            file,
            view: outline,
            index,
        })
    }
}

// 档案成员可由调用方组装。仅核对查询相关记录，原文字节和其它视图记录由编解码入口校验。
// 见 tests/serialization.rs #9、#10、#11。
fn read_module_paths(
    archive: &Archive,
    requested: u64,
) -> Result<Vec<ArchiveModulePath<'_>>, ArchiveError> {
    check_version(archive)?;
    if archive.kind != ArchiveKind::Outline {
        return Err(ArchiveError::Kind(archive.kind));
    }
    if archive
        .records
        .first()
        .is_none_or(|row| row.kind != RecordKind::Module)
    {
        return Err(ArchiveError::Record(0));
    }
    u32::try_from(archive.records.len()).map_err(|_| ArchiveError::Limit(ArchiveLimit::Entries))?;

    let mut matched = Vec::new();
    let mut pending = BTreeMap::new();
    let mut build_root = None;
    for (index, row) in archive.records.iter().enumerate() {
        use RecordKind::{Build, Module, ModuleCandidate};
        if !matches!(row.kind, Module | ModuleCandidate | Build) {
            continue;
        }
        let id = index as u32;
        let error = ArchiveError::Record(id);
        let parent = match row.parent {
            Some(parent) if parent < id => archive.records.get(parent as usize),
            None if id == 0 => None,
            _ => return Err(error),
        };
        if !legal_parent(archive.kind, id, row, parent) {
            return Err(error);
        }
        match row.kind {
            Module => {
                if let Some((file, path)) = module_path_evidence(archive, row, error)? {
                    match path {
                        Some(path) if file == Some(requested) => matched.push((id, path)),
                        // 内容状态证明文件已选中。此处只暂存缺少原文表项路径的模块。
                        None => {
                            // 首项是已有的文件标识，后项保存候选核对后的标识和路径。
                            pending.insert(id, (file, None));
                        }
                        _ => {}
                    }
                }
            }
            ModuleCandidate => {
                let module = row.parent.ok_or(error)?;
                if let Some((known, selection)) = pending.get_mut(&module) {
                    if let Some((file, path)) = module_candidate_file(archive, row, error)? {
                        if known.is_some_and(|known| known != file)
                            || selection.replace((file, path)).is_some()
                        {
                            return Err(ArchiveError::Record(module));
                        }
                    }
                }
            }
            Build => {
                let Some(ArchiveValue::Path(root)) = module_query_field(row, "root", error)? else {
                    return Err(error);
                };
                if row.parent != Some(0) || build_root.replace(root).is_some() {
                    return Err(error);
                }
            }
            _ => {}
        }
    }
    let build_root = build_root.ok_or(ArchiveError::Record(0))?;

    if !pending.is_empty() {
        for (module, (_, selection)) in pending {
            let (file, path) = selection.ok_or(ArchiveError::Record(module))?;
            if file == requested {
                matched.push((module, path));
            }
        }
        matched.sort_unstable_by_key(|(id, _)| *id);
    }
    // 根模块的文件路径与构建上下文（build context）中的根是同一条虚拟路径。
    if matched.first().is_some_and(|&(id, path)| id == 0 && path != build_root) {
        return Err(ArchiveError::Record(0));
    }
    collect_module_paths(archive, matched)
}

fn module_path_evidence<'a>(
    archive: &'a Archive,
    row: &ArchiveRecord,
    error: ArchiveError,
) -> Result<Option<(Option<u64>, Option<&'a ArchivePath>)>, ArchiveError> {
    let original = match module_query_field(row, "file", error)? {
        Some(ArchiveValue::File(index)) => {
            let file = archive.files.get(*index as usize).ok_or(error)?;
            let id = decimal(&file.file_id).ok_or(ArchiveError::File(*index))?;
            Some((id, file.path.as_ref()))
        }
        None => None,
        _ => return Err(error),
    };
    let latest_file = match module_query_field(row, "latest_file", error)? {
        Some(ArchiveValue::Id(id)) => Some(decimal(id).ok_or(error)?),
        None => None,
        _ => return Err(error),
    };
    let content = match module_query_field(row, "content", error)? {
        Some(ArchiveValue::Text(_)) => true,
        None => false,
        _ => return Err(error),
    };
    module_query_field(row, "path", error)?;
    validate_payload(archive, row, error)?;
    Ok(match original {
        Some((file, path)) => Some((Some(file), path)),
        None if content => Some((latest_file, None)),
        None => None,
    })
}

fn module_candidate_file<'a>(
    archive: &Archive,
    row: &'a ArchiveRecord,
    error: ArchiveError,
) -> Result<Option<(u64, &'a ArchivePath)>, ArchiveError> {
    validate_payload(archive, row, error)?;
    match module_query_field(row, "lookup", error)? {
        Some(ArchiveValue::Text(lookup)) if lookup == "Listed" => {
            let Some(ArchiveValue::Id(file)) = module_query_field(row, "file_id", error)? else {
                return Err(error);
            };
            let Some(ArchiveValue::Path(path)) = module_query_field(row, "path", error)? else {
                return Err(error);
            };
            Ok(Some((decimal(file).ok_or(error)?, path)))
        }
        Some(ArchiveValue::Text(_)) | None => Ok(None),
        _ => Err(error),
    }
}

fn module_query_field<'a>(
    row: &'a ArchiveRecord,
    name: &str,
    error: ArchiveError,
) -> Result<Option<&'a ArchiveValue>, ArchiveError> {
    let mut fields = row.fields.iter().filter(|field| field.name == name);
    let value = fields.next().map(|field| &field.value);
    if fields.next().is_some() {
        return Err(error);
    }
    Ok(value)
}

fn collect_module_paths<'a>(
    archive: &'a Archive,
    matched: Vec<(u32, &'a ArchivePath)>,
) -> Result<Vec<ArchiveModulePath<'a>>, ArchiveError> {
    let mut paths = Vec::new();
    if let Some(&(record, path)) = matched.first() {
        let root = decimal(&path.root_id).ok_or(ArchiveError::Record(record))?;
        if path.relative.is_empty() || VirtualPath::new(root, &path.relative).is_err() {
            return Err(ArchiveError::Record(record));
        }
        // 一个文件标识在同一逻辑模块树（logical module tree）中只有一条虚拟路径。
        if let Some(&(record, _)) = matched.iter().find(|(_, other)| *other != path) {
            return Err(ArchiveError::Record(record));
        }
    }
    for (module_record, file_path) in matched {
        let mut segments = Vec::new();
        let mut current = module_record;
        while current != 0 {
            let row = &archive.records[current as usize];
            // 恢复条目可能缺少模块名。只有名称链完整时才交付路径。
            let Some(name) = row.name.as_deref() else {
                break;
            };
            if name.is_empty() {
                return Err(ArchiveError::Record(current));
            }
            segments.push(name);
            current = row.parent.ok_or(ArchiveError::Record(current))?;
        }
        if current == 0 {
            segments.reverse();
            paths.push(ArchiveModulePath {
                module_record,
                file_path,
                segments,
            });
        }
    }
    Ok(paths)
}

fn check_binding(
    archive: &Archive,
    file: u32,
    key: ParseKey,
    source: &SourceText,
    index: &CommentIndex,
) -> Result<(), ArchiveError> {
    check_version(archive)?;
    if archive.kind != ArchiveKind::CommentExtraction {
        return Err(ArchiveError::Kind(archive.kind));
    }
    let saved = archive
        .files
        .get(file as usize)
        .ok_or(ArchiveError::File(file))?;
    let root = archive.records.first().ok_or(ArchiveError::Record(0))?;
    if root.kind != RecordKind::Extraction
        || root.parent.is_some()
        || field_value(root, "file") != Some(&ArchiveValue::File(file))
    {
        return Err(ArchiveError::Record(0));
    }
    if key != index.key()
        || !std::ptr::eq(source, index.source())
        || decimal(&saved.file_id) != Some(key.version.file_id)
        || decimal(&saved.revision) != Some(key.version.revision)
        || saved.edition != Some(edition_number(key.edition))
        || saved.text.as_deref() != Some(source.text())
    {
        return Err(ArchiveError::Source(file));
    }
    Ok(())
}

impl<'a> ArchiveBinding<'a, ParsedFile> {
    fn syntax_owner_inner(&self, record: u32) -> Result<Option<SyntaxElement<'a>>, ArchiveError> {
        match checked_owner(self.archive, self.file, self.index, record)? {
            Some(owner) => owner
                .syntax(self.view)
                .map(Some)
                .map_err(|_| ArchiveError::Association(record)),
            None => Ok(None),
        }
    }
}

impl<'a> ArchiveBinding<'a, FileOutline> {
    fn outline_owner_inner(&self, record: u32) -> Result<Option<OutlineNode<'a>>, ArchiveError> {
        match checked_owner(self.archive, self.file, self.index, record)? {
            Some(owner) => owner
                .outline(self.view)
                .map(Some)
                .map_err(|error| match error {
                    CommentLookupError::NoOutlineNode => ArchiveError::Projection(record),
                    _ => ArchiveError::Association(record),
                }),
            None => Ok(None),
        }
    }
}

fn known_comment(index: &CommentIndex, file: u32, span: ArchiveSpan) -> Option<Comment<'_>> {
    if span.file != file {
        return None;
    }
    let original = index.source().span(span.start, span.end)?;
    // 不相交的词元只有首个相交项可能与整个给定区间相符。
    index
        .comments_in(original)
        .ok()?
        .next()
        .filter(|comment| comment.span() == original)
}

fn matching_owner(
    claimed: Option<&ArchiveAnchor>,
    actual: Option<&CommentOwner<'_>>,
    file: u32,
) -> bool {
    match (claimed, actual) {
        (None, None) => true,
        (Some(claimed), Some(actual)) => {
            let location = actual.archive_location();
            claimed.span == archive_span(file, location.span)
                && usize::try_from(claimed.depth) == Ok(location.depth)
                && claimed.syntax_kind == format!("{:?}", location.kind)
                && claimed.ownership == ownership_name(actual.ownership())
        }
        _ => false,
    }
}

fn checked_owner<'a>(
    archive: &Archive,
    file: u32,
    index: &'a CommentIndex,
    id: u32,
) -> Result<Option<CommentOwner<'a>>, ArchiveError> {
    let row = archive
        .records
        .get(id as usize)
        .ok_or(ArchiveError::Record(id))?;
    let mismatch = ArchiveError::Association(id);
    if row.parent != Some(0) {
        return Err(ArchiveError::Record(id));
    }
    let owner = match row.kind {
        RecordKind::Comment => {
            let span = row.span.ok_or(ArchiveError::Record(id))?;
            let comment = known_comment(index, file, span).ok_or(mismatch)?;
            if row.type_name != comment_name(comment.kind())
                || field_value(row, "body")
                    != Some(&ArchiveValue::Span(archive_span(file, comment.body_span())))
            {
                return Err(mismatch);
            }
            comment.owner()
        }
        RecordKind::Extracted => {
            let Some(ArchiveValue::Spans(members)) = field_value(row, "members") else {
                return Err(ArchiveError::Record(id));
            };
            let Some(ArchiveValue::Spans(parts)) = field_value(row, "parts") else {
                return Err(ArchiveError::Record(id));
            };
            let required = match row.type_name.as_str() {
                "design" => Some(CommentOwnership::AdjacentDeclaration),
                "mermaid" => Some(CommentOwnership::RustDoc),
                "custom" => None,
                _ => return Err(ArchiveError::Record(id)),
            };
            let mut marker = match field_value(row, "marker") {
                Some(ArchiveValue::Span(span)) if required.is_some() => Some(*span),
                None if required.is_none() => None,
                _ => return Err(ArchiveError::Record(id)),
            };
            if members.is_empty() || (row.type_name == "design" && members.len() != 1) {
                return Err(mismatch);
            }
            let mut owner = None;
            let mut parts = parts.iter().peekable();
            let mut previous_end = 0;
            let mut group = None;
            for member in members {
                let comment = known_comment(index, file, *member).ok_or(mismatch)?;
                let body = archive_span(file, comment.body_span());
                let current_group = comment.archive_group();
                if comment.issue().is_some()
                    || member.start < previous_end
                    || group.is_some_and(|group| group != current_group)
                {
                    return Err(mismatch);
                }
                group = Some(current_group);
                previous_end = member.end;
                let actual = comment
                    .owner()
                    .filter(|owner| required.is_none_or(|kind| owner.ownership() == kind));
                if !matching_owner(row.owner.as_ref(), actual.as_ref(), file)
                    || (row.type_name == "mermaid" && actual.is_none())
                {
                    return Err(mismatch);
                }
                owner = actual;
                if marker.is_some_and(|span| contains_span(body, span)) {
                    if row.type_name == "design"
                        && marker.and_then(|span| archive.source_text(span)) != Some("@to_design")
                    {
                        return Err(mismatch);
                    }
                    marker = None;
                }
                while parts.next_if(|span| contains_span(body, **span)).is_some() {}
            }
            if marker.is_some() || parts.peek().is_some() {
                return Err(mismatch);
            }
            owner
        }
        _ => return Err(ArchiveError::Record(id)),
    };
    if !matching_owner(row.owner.as_ref(), owner.as_ref(), file) {
        return Err(mismatch);
    }
    Ok(owner)
}

impl ArchiveError {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Version(version) => write!(formatter, "不支持档案格式 {version}"),
            Self::Kind(kind) => write!(formatter, "档案实际类别为 {kind:?}"),
            Self::File(file) => write!(formatter, "档案文件 {file} 无效"),
            Self::Record(record) => write!(formatter, "档案记录 {record} 无效"),
            Self::Source(file) => write!(formatter, "档案文件 {file} 与所给源码或索引不匹配"),
            Self::Association(record) => {
                write!(formatter, "档案记录 {record} 的注释归属证据不匹配")
            }
            Self::Projection(record) => write!(formatter, "档案记录 {record} 的归属没有大纲投影"),
            Self::Dependencies => formatter.write_str("依赖证据来自另一棵逻辑模块树"),
            Self::Limit(limit) => write!(formatter, "超出档案的 {limit:?} 限额"),
        }
    }
}

impl<E: fmt::Display> CodecError<E> {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Archive(error) => fmt::Display::fmt(error, formatter),
            Self::Codec(error) => error.fmt(formatter),
        }
    }
}

impl<E: std::error::Error + 'static> CodecError<E> {
    fn source_inner(&self) -> Option<&(dyn std::error::Error + 'static)> {
        Some(match self {
            Self::Archive(error) => error,
            Self::Codec(error) => error,
        })
    }
}

#[cfg(feature = "json")]
fn json_encode_inner(
    archive: &Archive,
    output: &mut dyn io::Write,
) -> Result<(), serde_json::Error> {
    serde_json::to_writer(output, archive)
}

#[cfg(feature = "json")]
fn json_decode_inner(input: &[u8]) -> Result<Archive, serde_json::Error> {
    serde_json::from_slice(input)
}

fn edition_number(edition: RustEdition) -> u32 {
    match edition {
        RustEdition::Rust2015 => 2015,
        RustEdition::Rust2018 => 2018,
        RustEdition::Rust2021 => 2021,
        RustEdition::Rust2024 => 2024,
    }
}

fn archive_span(file: u32, span: SourceSpan) -> ArchiveSpan {
    ArchiveSpan {
        file,
        start: span.start_byte(),
        end: span.end_byte(),
    }
}

fn contains_span(outer: ArchiveSpan, inner: ArchiveSpan) -> bool {
    outer.file == inner.file
        && outer.start <= inner.start
        && inner.end <= outer.end
        && inner.start <= inner.end
}

fn field_value<'a>(row: &'a ArchiveRecord, name: &str) -> Option<&'a ArchiveValue> {
    row.fields
        .iter()
        .find(|field| field.name == name)
        .map(|field| &field.value)
}

fn decimal(text: &str) -> Option<u64> {
    if text.is_empty()
        || text.len() > 20
        || (text.len() > 1 && text.starts_with('0'))
        || !text.bytes().all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    text.parse().ok()
}

fn ownership_name(ownership: CommentOwnership) -> &'static str {
    match ownership {
        CommentOwnership::RustDoc => "RustDoc",
        CommentOwnership::Lexical => "Lexical",
        CommentOwnership::AdjacentDeclaration => "AdjacentDeclaration",
    }
}

struct Budget {
    entries: u32,
    text: u64,
}

impl Budget {
    fn new(limits: ArchiveLimits) -> Self {
        Self {
            entries: limits.entries,
            text: limits.text_bytes,
        }
    }

    fn entries(&mut self, count: usize) -> Result<(), ArchiveError> {
        let error = ArchiveError::Limit(ArchiveLimit::Entries);
        let count = u32::try_from(count).map_err(|_| error)?;
        self.entries = self.entries.checked_sub(count).ok_or(error)?;
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), ArchiveError> {
        self.text = self
            .text
            .checked_sub(text.len() as u64)
            .ok_or(ArchiveError::Limit(ArchiveLimit::TextBytes))?;
        Ok(())
    }
}

include!("serialization_capture.rs");
include!("serialization_validation.rs");
include!("serialization_patch.rs");
include!("serialization_module_patch.rs");
include!("serialization_symbols.rs");
