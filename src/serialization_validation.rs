fn check_version(archive: &Archive) -> Result<(), ArchiveError> {
    if archive.version == ARCHIVE_VERSION {
        Ok(())
    } else {
        Err(ArchiveError::Version(archive.version))
    }
}

#[derive(Clone, Copy, Default)]
struct RecordScope {
    file: Option<u32>,
    side: Option<u8>,
}

fn validate_archive(archive: &Archive, limits: ArchiveLimits) -> Result<(), ArchiveError> {
    check_version(archive)?;
    let root = archive.records.first().ok_or(ArchiveError::Record(0))?;
    use RecordKind::*;
    let legal_root = match archive.kind {
        ArchiveKind::Syntax => {
            matches!(root.kind, SyntaxNode | SyntaxToken) && archive.files.len() == 1
        }
        ArchiveKind::Outline => matches!(root.kind, File | Directory | Module),
        ArchiveKind::SyntaxDiff | ArchiveKind::OutlineDiff => root.kind == Diff,
        ArchiveKind::CommentExtraction => root.kind == Extraction && archive.files.len() == 1,
    };
    if !legal_root || root.parent.is_some() {
        return Err(ArchiveError::Record(0));
    }

    let mut budget = Budget::new(limits);
    budget.entries(archive.files.len())?;
    budget.entries(archive.records.len())?;
    for (id, file) in archive.files.iter().enumerate() {
        let error = ArchiveError::File(id as u32);
        budget.text(&file.file_id)?;
        budget.text(&file.revision)?;
        if decimal(&file.file_id).is_none()
            || decimal(&file.revision).is_none()
            || file.edition.is_some_and(|edition| !valid_edition(edition))
            || (file.text.is_some() && file.edition.is_none())
            || (file.text.is_none() && (root.kind != Diff || file.path.is_some()))
        {
            return Err(error);
        }
        if let Some(path) = &file.path {
            check_path(&mut budget, path)?.ok_or(error)?;
        }
        if let Some(text) = &file.text {
            budget.text(text)?;
            u32::try_from(text.len()).map_err(|_| error)?;
        }
    }

    let mut scopes = Vec::<RecordScope>::new();
    let mut file_sides = vec![None; archive.files.len()];
    let mut change_children = BTreeMap::<u32, u8>::new();
    for (index, row) in archive.records.iter().enumerate() {
        let id = index as u32;
        let error = ArchiveError::Record(id);
        let parent = match row.parent {
            Some(parent) if parent < id => archive.records.get(parent as usize),
            None if index == 0 => None,
            _ => return Err(error),
        };
        if !legal_parent(archive.kind, id, row, parent) || row.type_name.is_empty() {
            return Err(error);
        }
        budget.text(&row.type_name)?;
        if let Some(name) = &row.name {
            budget.text(name)?;
        }
        if let Some(owner) = &row.owner {
            budget.text(&owner.syntax_kind)?;
            budget.text(&owner.ownership)?;
            if !matches!(row.kind, Comment | Extracted)
                || owner.syntax_kind.is_empty()
                || !matches!(
                    owner.ownership.as_str(),
                    "RustDoc" | "Lexical" | "AdjacentDeclaration"
                )
            {
                return Err(error);
            }
        }

        let rules = field_rules(row.kind);
        let mut seen = 0_u32;
        budget.entries(row.fields.len())?;
        for field in &row.fields {
            budget.text(&field.name)?;
            let (index, rule) = rules
                .iter()
                .enumerate()
                .find(|(_, rule)| rule.name == field.name)
                .ok_or(error)?;
            let flag = 1_u32 << index;
            if seen & flag != 0 || rule.tag != value_tag(&field.value) {
                return Err(error);
            }
            seen |= flag;
            charge_value(&mut budget, &field.value, error)?;
        }
        if rules
            .iter()
            .enumerate()
            .any(|(index, rule)| rule.required && seen & (1_u32 << index) == 0)
        {
            return Err(error);
        }

        let inherited = row
            .parent
            .map_or(RecordScope::default(), |id| scopes[id as usize]);
        let mut scope = inherited;
        if row.kind == Side {
            scope.side = Some((id - 1) as u8);
        }
        if row.kind == Subject {
            scope.side = match text_field(row, "side") {
                Some("before") => Some(0),
                Some("after") => Some(1),
                _ => return Err(error),
            };
            if parent.is_some_and(|parent| parent.kind == Change) {
                let children = change_children.entry(row.parent.ok_or(error)?).or_default();
                let bit = 1 << scope.side.ok_or(error)?;
                if *children & bit != 0 {
                    return Err(error);
                }
                *children |= bit;
            }
        }
        if row.kind == Uncertain {
            let children = change_children.entry(row.parent.ok_or(error)?).or_default();
            if *children & 4 != 0 {
                return Err(error);
            }
            *children |= 4;
        }
        if matches!(row.kind, File | Extraction) {
            scope.file = file_field(row);
            if matches!(
                row.type_name.as_str(),
                "file_outline" | "diff_file" | "diff_position_file" | "comment_extraction"
            ) && scope.file.is_none()
            {
                return Err(error);
            }
            if let Some(file) = scope.file {
                let original = archive.files.get(file as usize).ok_or(error)?;
                if (row.type_name == "diff_position_file") != original.text.is_none() {
                    return Err(error);
                }
                if let Some(side) = scope.side {
                    let membership = &mut file_sides[file as usize];
                    if membership.replace(side).is_some() {
                        return Err(error);
                    }
                }
                if let Some(ArchiveValue::Path(path)) = field_value(row, "path") {
                    if original.path.as_ref() != Some(path) {
                        return Err(error);
                    }
                }
            }
        }
        if archive.kind == ArchiveKind::Syntax {
            scope.file = Some(0);
        }
        validate_payload(archive, row, error)?;
        scopes.push(scope);
    }

    if root.kind == Diff {
        if archive.records.get(1).is_none_or(|row| row.kind != Side)
            || archive.records.get(2).is_none_or(|row| row.kind != Side)
            || file_sides.iter().any(Option::is_none)
        {
            return Err(ArchiveError::Record(0));
        }
        for (id, row) in archive
            .records
            .iter()
            .enumerate()
            .filter(|(_, row)| row.kind == Change)
        {
            let flags = change_children.get(&(id as u32)).copied().unwrap_or(0);
            if (row.type_name == "uncertain") != (flags & 4 != 0)
                || (archive.kind == ArchiveKind::SyntaxDiff
                    && ((row.type_name == "added" && flags != 2)
                        || (row.type_name == "removed" && flags != 1)))
            {
                return Err(ArchiveError::Record(id as u32));
            }
        }
    }

    for (id, (row, scope)) in archive.records.iter().zip(scopes).enumerate() {
        let error = ArchiveError::Record(id as u32);
        let valid = |span, scope| valid_span(archive, span, scope, &file_sides);
        if row.span.is_some_and(|span| !valid(span, scope))
            || row
                .owner
                .as_ref()
                .is_some_and(|owner| !valid(owner.span, scope))
        {
            return Err(error);
        }
        for field in &row.fields {
            let mut scope = scope;
            if row.kind == Uncertain {
                scope.side = match field.name.as_str() {
                    "before_scope" => Some(0),
                    "after_scope" => Some(1),
                    _ => None,
                };
            }
            match &field.value {
                ArchiveValue::Span(span) if !valid(*span, scope) => return Err(error),
                ArchiveValue::Spans(spans) if spans.iter().any(|&span| !valid(span, scope)) => {
                    return Err(error)
                }
                ArchiveValue::File(file) if *file as usize >= archive.files.len() => {
                    return Err(error)
                }
                ArchiveValue::Record(target) => {
                    let target = archive.records.get(*target as usize).ok_or(error)?;
                    if row.kind != Module
                        || target.kind != File
                        || target.type_name != "file_outline"
                        || target.parent != Some(0)
                        || file_field(row).is_none()
                        || file_field(row) != file_field(target)
                    {
                        return Err(error);
                    }
                }
                _ => {}
            }
        }
        if row.kind == Extracted {
            validate_extracted_text(archive, row, error)?;
        }
    }
    Ok(())
}

fn legal_parent(
    kind: ArchiveKind,
    id: u32,
    row: &ArchiveRecord,
    parent: Option<&ArchiveRecord>,
) -> bool {
    use RecordKind::*;
    let parent_is = |kind| parent.is_some_and(|parent| parent.kind == kind);
    match row.kind {
        SyntaxNode | SyntaxToken => {
            kind == ArchiveKind::Syntax && (id == 0 || parent_is(SyntaxNode))
        }
        OutlineNode => kind == ArchiveKind::Outline && (parent_is(File) || parent_is(OutlineNode)),
        Directory => {
            kind == ArchiveKind::Outline
                && match row.type_name.as_str() {
                    "directory_outline" => id == 0,
                    "directory" => parent_is(Directory),
                    _ => false,
                }
        }
        File => match row.type_name.as_str() {
            "file_outline" => {
                kind == ArchiveKind::Outline
                    && (id == 0 || (parent_is(Module) && row.parent == Some(0)))
            }
            "rust_file" | "other_file" => kind == ArchiveKind::Outline && parent_is(Directory),
            "diff_file" | "diff_position_file" => parent_is(Side),
            _ => false,
        },
        Module => {
            kind == ArchiveKind::Outline
                && row.type_name == "module"
                && (id == 0 || parent_is(Module))
        }
        ModuleCandidate => parent_is(Module) && row.type_name == "candidate",
        Dependency => {
            parent_is(Module) && matches!(row.type_name.as_str(), "package" | "toolchain")
        }
        Diagnostic => match row.type_name.as_str() {
            "syntax" => parent_is(File) || (kind == ArchiveKind::Syntax && row.parent == Some(0)),
            "comment" => parent_is(CommentRun),
            _ => false,
        },
        Diff => {
            id == 0
                && matches!(kind, ArchiveKind::SyntaxDiff | ArchiveKind::OutlineDiff)
                && matches!(
                    row.type_name.as_str(),
                    "complete" | "partial" | "limited_elements" | "limited_changes"
                )
        }
        Side => {
            parent_is(Diff) && matches!((id, row.type_name.as_str()), (1, "before") | (2, "after"))
        }
        Change => {
            parent_is(Diff)
                && matches!(
                    row.type_name.as_str(),
                    "added"
                        | "removed"
                        | "changed"
                        | "renamed"
                        | "moved"
                        | "replaced"
                        | "uncertain"
                )
        }
        Subject => parent_is(Change) || parent_is(Uncertain),
        Uncertain => {
            parent_is(Change)
                && matches!(
                    row.type_name.as_str(),
                    "ambiguous"
                        | "syntax_recovery"
                        | "configuration"
                        | "inventory"
                        | "source"
                        | "expansion"
                        | "module"
                )
        }
        PathStep => (parent_is(Side) || parent_is(Subject)) && row.type_name == "path_step",
        Build => {
            (parent_is(Side) || (parent_is(Module) && row.parent == Some(0)))
                && row.type_name == "build"
        }
        Cfg => parent_is(Build) && row.type_name == "cfg",
        PathMapping => parent_is(Build) && row.type_name == "path_mapping",
        Extraction => {
            id == 0
                && kind == ArchiveKind::CommentExtraction
                && row.type_name == "comment_extraction"
        }
        Extracted => {
            parent_is(Extraction)
                && matches!(row.type_name.as_str(), "design" | "mermaid" | "custom")
        }
        Comment => {
            parent_is(Extraction)
                && matches!(
                    row.type_name.as_str(),
                    "line"
                        | "block"
                        | "outer_line_doc"
                        | "outer_block_doc"
                        | "inner_line_doc"
                        | "inner_block_doc"
                )
        }
        CommentRun => {
            parent_is(Extraction)
                && matches!(
                    row.type_name.as_str(),
                    "not_run"
                        | "not_applicable"
                        | "passed"
                        | "violations"
                        | "skipped"
                        | "failed"
                        | "invalid_response"
                )
        }
    }
}

#[derive(Clone, Copy, Eq, PartialEq)]
enum FieldTag {
    Text,
    Id,
    Flag,
    Count,
    Span,
    Spans,
    Texts,
    Path,
    Pairs,
    Record,
    File,
}

struct FieldRule {
    name: &'static str,
    tag: FieldTag,
    required: bool,
}

fn field_rules(kind: RecordKind) -> &'static [FieldRule] {
    use RecordKind::*;
    macro_rules! rules {
        (required { $($required:literal: $type:ident),* } optional { $($optional:literal: $optional_type:ident),* }) => {
            &[
                $(FieldRule { name: $required, tag: FieldTag::$type, required: true },)*
                $(FieldRule { name: $optional, tag: FieldTag::$optional_type, required: false },)*
            ]
        };
    }
    macro_rules! with_content {
        (required { $($required:literal: $type:ident),* } optional { $($optional:literal: $optional_type:ident),* }) => {
            rules! {
                required { $($required: $type),* }
                optional {
                    $($optional: $optional_type,)*
                    "content": Text, "latest_file": Id, "latest_revision": Id,
                    "expected_bytes": Count, "received_bytes": Count, "valid_up_to": Count,
                    "error_len": Count, "content_reason": Text
                }
            }
        };
    }
    match kind {
        SyntaxNode | SyntaxToken | Dependency | Diff => &[],
        OutlineNode => rules! {
            required { "name_state": Text, "attributes": Spans }
            optional {
                "name_span": Span, "signature": Span, "visibility": Span, "body": Span,
                "form": Text, "path_span": Span, "alias_state": Text, "alias": Text,
                "alias_span": Span, "for": Span, "trait": Span, "self_type": Span
            }
        },
        Directory => rules! { required {} optional { "path": Path } },
        File => with_content! {
            required {}
            optional { "file": File, "file_id": Id, "path": Path, "rust": Flag, "rust_hint": Flag, "attributes": Spans }
        },
        Module => with_content! {
            required { "activity": Text, "resolution": Text }
            optional {
                "resolution_span": Span, "declaration_signature": Span, "lexical_scope": Span,
                "definition": Span, "path": Path, "file": File, "file_record": Record, "limit": Text, "limit_span": Span
            }
        },
        ModuleCandidate => rules! {
            required { "base": Path, "requested": Text }
            optional { "path": Path, "lookup": Text, "file_id": Id }
        },
        Diagnostic => rules! { required { "message": Text } optional {} },
        Side => rules! {
            required { "snapshot": Id }
            optional {
                "target": Text, "configuration": Text, "crate_instance_id": Id, "target_triple": Text,
                "compilation_mode": Text, "edition": Count, "descendants": Flag
            }
        },
        Change => rules! { required { "fields": Texts } optional {} },
        Subject => with_content! {
            required { "side": Text, "attributes": Spans, "docs": Spans }
            optional {
                "signature": Text, "visibility": Span, "generation_origin": Text, "expansion_call": Span,
                "path": Path, "definition": Span, "initializer": Span, "activity": Text,
                "resolution": Text, "resolution_span": Span, "module_path": Flag
            }
        },
        Uncertain => rules! {
            required {} optional { "before_scope": Span, "after_scope": Span, "resolution": Text, "resolution_span": Span }
        },
        PathStep => rules! { required {} optional { "lexical_scope": Span } },
        Build => rules! {
            required {
                "crate_instance_id": Id, "root": Path, "edition": Count, "target_triple": Text,
                "compilation_mode": Text, "cfg_source": Text, "cfg_complete": Flag
            }
            optional {}
        },
        Cfg => rules! { required { "enabled": Flag } optional { "value": Text } },
        PathMapping => {
            rules! { required { "base": Path, "requested": Text, "path": Path } optional {} }
        }
        Extraction => {
            rules! { required { "file": File } optional { "limit": Text, "limit_span": Span } }
        }
        Extracted => rules! {
            required { "text": Text, "parts": Spans, "members": Spans, "fields": Pairs }
            optional { "marker": Span }
        },
        Comment => rules! {
            required { "body": Span }
            optional { "issue": Text, "lexical_parent": Span, "lexical_depth": Count, "lexical_kind": Text }
        },
        CommentRun => rules! {
            required {} optional { "unclosed_mermaid": Span, "issue": Text, "issue_span": Span, "message": Text }
        },
    }
}

fn value_tag(value: &ArchiveValue) -> FieldTag {
    match value {
        ArchiveValue::Text(_) => FieldTag::Text,
        ArchiveValue::Id(_) => FieldTag::Id,
        ArchiveValue::Flag(_) => FieldTag::Flag,
        ArchiveValue::Count(_) => FieldTag::Count,
        ArchiveValue::Span(_) => FieldTag::Span,
        ArchiveValue::Spans(_) => FieldTag::Spans,
        ArchiveValue::Texts(_) => FieldTag::Texts,
        ArchiveValue::Path(_) => FieldTag::Path,
        ArchiveValue::Pairs(_) => FieldTag::Pairs,
        ArchiveValue::Record(_) => FieldTag::Record,
        ArchiveValue::File(_) => FieldTag::File,
    }
}

fn charge_value(
    budget: &mut Budget,
    value: &ArchiveValue,
    error: ArchiveError,
) -> Result<(), ArchiveError> {
    match value {
        ArchiveValue::Text(text) => budget.text(text)?,
        ArchiveValue::Id(id) => {
            budget.text(id)?;
            decimal(id).ok_or(error)?;
        }
        ArchiveValue::Path(path) => check_path(budget, path)?.ok_or(error)?,
        ArchiveValue::Spans(spans) => budget.entries(spans.len())?,
        ArchiveValue::Texts(texts) => {
            budget.entries(texts.len())?;
            for text in texts {
                budget.text(text)?;
            }
        }
        ArchiveValue::Pairs(pairs) => {
            budget.entries(pairs.len())?;
            for (name, text) in pairs {
                budget.text(name)?;
                budget.text(text)?;
            }
            if pairs.windows(2).any(|pair| pair[0].0 >= pair[1].0) {
                return Err(error);
            }
        }
        _ => {}
    }
    Ok(())
}

fn check_path(budget: &mut Budget, path: &ArchivePath) -> Result<Option<()>, ArchiveError> {
    budget.text(&path.root_id)?;
    budget.text(&path.relative)?;
    Ok(decimal(&path.root_id)
        .and_then(|root| VirtualPath::new(root, &path.relative).ok())
        .map(|_| ()))
}

fn valid_edition(edition: u32) -> bool {
    matches!(edition, 2015 | 2018 | 2021 | 2024)
}

fn valid_span(
    archive: &Archive,
    span: ArchiveSpan,
    scope: RecordScope,
    file_sides: &[Option<u8>],
) -> bool {
    span.start <= span.end
        && scope.file.is_none_or(|file| file == span.file)
        && scope
            .side
            .is_none_or(|side| file_sides.get(span.file as usize) == Some(&Some(side)))
        && archive
            .files
            .get(span.file as usize)
            .is_some_and(|file| file.text.is_none() || archive.source_text(span).is_some())
}

fn file_field(row: &ArchiveRecord) -> Option<u32> {
    match field_value(row, "file") {
        Some(ArchiveValue::File(file)) => Some(*file),
        _ => None,
    }
}

fn text_field<'a>(row: &'a ArchiveRecord, key: &str) -> Option<&'a str> {
    match field_value(row, key) {
        Some(ArchiveValue::Text(text)) => Some(text),
        _ => None,
    }
}

fn span_field(row: &ArchiveRecord, key: &str) -> Option<ArchiveSpan> {
    match field_value(row, key) {
        Some(ArchiveValue::Span(span)) => Some(*span),
        _ => None,
    }
}

fn count_field(row: &ArchiveRecord, key: &str) -> Option<u32> {
    match field_value(row, key) {
        Some(ArchiveValue::Count(value)) => Some(*value),
        _ => None,
    }
}

fn validate_payload(
    archive: &Archive,
    row: &ArchiveRecord,
    error: ArchiveError,
) -> Result<(), ArchiveError> {
    use RecordKind::*;
    let has = |key| field_value(row, key).is_some();
    let text = |key| text_field(row, key);
    if count_field(row, "edition").is_some_and(|edition| !valid_edition(edition)) {
        return Err(error);
    }
    if !valid_content_fields(row) {
        return Err(error);
    }
    if text("activity").is_some_and(|state| !matches!(state, "Active" | "Inactive" | "Pending")) {
        return Err(error);
    }
    if let Some(resolution) = text("resolution") {
        if !matches!(
            resolution,
            "NotEvaluated"
                | "Resolved"
                | "WaitingForInventory"
                | "Missing"
                | "OutsideRoots"
                | "AmbiguousPath"
                | "NeedsPathMapping"
                | "InvalidPath"
                | "InvalidAttribute"
                | "NotRustSource"
                | "WaitingForSource"
                | "SourceUnavailable"
                | "IncompleteSyntax"
                | "DuplicateName"
                | "Cycle"
                | "LimitReached"
        ) || (resolution == "InvalidAttribute") != has("resolution_span")
        {
            return Err(error);
        }
    } else if has("resolution_span") {
        return Err(error);
    }

    let good = match row.kind {
        OutlineNode => valid_outline_fields(row),
        Directory => (row.type_name == "directory") == has("path"),
        File if matches!(row.type_name.as_str(), "rust_file" | "other_file") => {
            let expected = ArchiveValue::Flag(row.type_name == "rust_file");
            has("file_id")
                && has("path")
                && field_value(row, "rust") == Some(&expected)
                && (row.type_name == "rust_file" || (!has("file") && !has("content")))
        }
        File => {
            !has("file_id")
                && !has("rust")
                && !has("rust_hint")
                && (row.type_name != "diff_position_file"
                    || (row.span.is_none()
                        && !has("path")
                        && !has("attributes")
                        && !has("content")))
        }
        Dependency | PathStep | Cfg => row.name.as_ref().is_some_and(|name| !name.is_empty()),
        Side => {
            const MODULE_FIELDS: [&str; 7] = [
                "target",
                "configuration",
                "crate_instance_id",
                "target_triple",
                "compilation_mode",
                "edition",
                "descendants",
            ];
            let count = MODULE_FIELDS.iter().filter(|&&key| has(key)).count();
            count == 0 || (count == MODULE_FIELDS.len() && archive.kind == ArchiveKind::OutlineDiff)
        }
        Subject => {
            !has("module_path")
                || field_value(row, "module_path") == Some(&ArchiveValue::Flag(true))
        }
        Uncertain => (row.type_name == "module") == has("resolution"),
        Extraction => {
            has("limit_span") == has("limit")
                && text("limit").is_none_or(|limit| {
                    matches!(limit, "Groups" | "Records" | "Bytes" | "Cancelled")
                })
        }
        Extracted => {
            if row.type_name == "custom" {
                row.name.as_ref().is_some_and(|name| !name.is_empty()) && !has("marker")
            } else {
                row.name.is_none() && has("marker")
            }
        }
        Comment => {
            row.span
                .zip(span_field(row, "body"))
                .is_some_and(|(outer, inner)| contains_span(outer, inner))
                && has("lexical_parent") == has("lexical_depth")
                && has("lexical_parent") == has("lexical_kind")
                && text("issue").is_none_or(valid_comment_issue)
        }
        CommentRun => {
            row.span.is_some()
                && match row.type_name.as_str() {
                    "skipped" => {
                        text("issue").is_some_and(valid_comment_issue)
                            && span_field(row, "issue_span")
                                .zip(row.span)
                                .is_some_and(|(inner, outer)| contains_span(outer, inner))
                            && !has("message")
                    }
                    "failed" => has("message") && !has("issue") && !has("issue_span"),
                    _ => !has("message") && !has("issue") && !has("issue_span"),
                }
        }
        _ => true,
    };
    if good {
        Ok(())
    } else {
        Err(error)
    }
}

fn valid_comment_issue(issue: &str) -> bool {
    matches!(
        issue,
        "InvalidToken"
            | "UnterminatedBlock"
            | "BareCarriageReturn"
            | "InvalidDocPlacement"
            | "UnresolvedDocPlacement"
    )
}

fn valid_outline_fields(row: &ArchiveRecord) -> bool {
    let has = |key| field_value(row, key).is_some();
    if !matches!(
        row.type_name.as_str(),
        "module"
            | "function"
            | "struct"
            | "enum"
            | "union"
            | "variant"
            | "field"
            | "trait"
            | "trait_alias"
            | "impl"
            | "type_alias"
            | "const"
            | "static"
            | "use"
            | "use_tree"
            | "extern_crate"
            | "extern_block"
            | "macro_definition"
            | "macro_call"
            | "block"
    ) {
        return false;
    }
    let named = row.name.is_some() && has("name_span");
    let unnamed = row.name.is_none() && !has("name_span");
    let valid_name = match text_field(row, "name_state") {
        Some("named") => named,
        Some("unnamed" | "missing") => unnamed,
        _ => false,
    };
    let valid_alias = match text_field(row, "alias_state") {
        Some("named") => has("alias") && has("alias_span"),
        Some("unnamed" | "missing") | None => !has("alias") && !has("alias_span"),
        _ => false,
    };
    let valid_form = match (row.type_name.as_str(), text_field(row, "form")) {
        ("module", Some("inline" | "out_of_line" | "incomplete"))
        | ("use_tree", Some("path" | "glob" | "group" | "incomplete")) => true,
        ("module" | "use_tree", _) => false,
        (_, form) => form.is_none(),
    };
    valid_name
        && valid_alias
        && valid_form
        && (!has("alias_state") || matches!(row.type_name.as_str(), "use_tree" | "extern_crate"))
        && (!has("path_span")
            || matches!(
                row.type_name.as_str(),
                "use_tree" | "extern_crate" | "macro_call"
            ))
        && (row.type_name == "impl" || !(has("for") || has("trait") || has("self_type")))
}

fn valid_content_fields(row: &ArchiveRecord) -> bool {
    let has = |key| field_value(row, key).is_some();
    let states = text_field(row, "content");
    let versioned = matches!(
        states,
        Some("Published" | "Receiving" | "InvalidUtf8" | "Unavailable")
    );
    if has("latest_file") != versioned || has("latest_revision") != versioned {
        return false;
    }
    if has("received_bytes") != (states == Some("Receiving"))
        || (has("expected_bytes") && states != Some("Receiving"))
        || has("valid_up_to") != (states == Some("InvalidUtf8"))
        || (has("error_len") && states != Some("InvalidUtf8"))
        || has("content_reason") != (states == Some("Unavailable"))
    {
        return false;
    }
    match states {
        None | Some("Declared" | "Published" | "Unavailable") => true,
        Some("Receiving") => count_field(row, "received_bytes")
            .zip(count_field(row, "expected_bytes"))
            .is_none_or(|(received, expected)| received <= expected),
        Some("InvalidUtf8") => {
            count_field(row, "error_len").is_none_or(|bytes| (1..=3).contains(&bytes))
        }
        _ => false,
    }
}

fn validate_extracted_text(
    archive: &Archive,
    row: &ArchiveRecord,
    error: ArchiveError,
) -> Result<(), ArchiveError> {
    let Some(ArchiveValue::Spans(parts)) = field_value(row, "parts") else {
        return Err(error);
    };
    let Some(ArchiveValue::Spans(members)) = field_value(row, "members") else {
        return Err(error);
    };
    if members.is_empty()
        || members.windows(2).any(|pair| pair[0].end > pair[1].start)
        || parts.windows(2).any(|pair| pair[0].end > pair[1].start)
        || members.iter().any(|span| span.start == span.end)
        || (row.type_name == "design" && (parts.len() != 1 || members.len() != 1))
        || (row.type_name == "custom" && parts.is_empty())
    {
        return Err(error);
    }
    if let Some(marker) = span_field(row, "marker") {
        if !members.iter().any(|&member| contains_span(member, marker)) {
            return Err(error);
        }
    }
    let mut text = text_field(row, "text").ok_or(error)?;
    let mut members = members.iter().peekable();
    for (index, &part) in parts.iter().enumerate() {
        while members.next_if(|member| member.end < part.end).is_some() {}
        if members
            .peek()
            .is_none_or(|member| !contains_span(**member, part))
        {
            return Err(error);
        }
        if index > 0 {
            text = text.strip_prefix('\n').ok_or(error)?;
        }
        text = text
            .strip_prefix(archive.source_text(part).ok_or(error)?)
            .ok_or(error)?;
    }
    if text.is_empty() {
        Ok(())
    } else {
        Err(error)
    }
}
