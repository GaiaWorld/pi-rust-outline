use crate::comments::{CommentKind, CommentLimit, CommentStatus, ExtractedKind};
use crate::dependencies::ExternalCrate;
use crate::diff::{
    ChangeSubject, DiffLimit, DiffSide, DiffStatus, ModulePathStep, UncertainReason,
};
use crate::inventory::{InventoryEntry, InventoryLookup};
use crate::module_tree::{BuildContext, ModuleActivity, ModuleLimit, ModuleResolution};
use crate::outline::{ModuleForm, OutlineName, OutlineNodeKind, UseTreeForm};
use crate::submission::FileContentStatus;
use crate::syntax::SyntaxDiagnostic;
use crate::views::syntax_walk;
use std::collections::BTreeMap;

fn capture_archive(
    input: ArchiveInput<'_>,
    limits: ArchiveLimits,
) -> Result<Archive, ArchiveError> {
    let kind = match input {
        ArchiveInput::Syntax(_) => ArchiveKind::Syntax,
        ArchiveInput::FileOutline(_)
        | ArchiveInput::Directory { .. }
        | ArchiveInput::Modules { .. } => ArchiveKind::Outline,
        ArchiveInput::SyntaxDiff(_) => ArchiveKind::SyntaxDiff,
        ArchiveInput::OutlineDiff(_) => ArchiveKind::OutlineDiff,
        ArchiveInput::CommentExtraction(_) => ArchiveKind::CommentExtraction,
    };
    let mut builder = ArchiveBuilder::new(kind, limits);
    match input {
        ArchiveInput::Syntax(root) => capture_syntax(&mut builder, root)?,
        ArchiveInput::FileOutline(outline) => {
            let file = builder.source(outline.source(), outline.key().edition, None)?;
            let root = builder.row(
                None,
                RecordKind::File,
                "file_outline",
                None,
                whole_file(file, outline.source()),
            )?;
            capture_file_outline(&mut builder, root, file, outline)?;
        }
        ArchiveInput::Directory { directory, edition } => {
            capture_directory(&mut builder, directory, edition)?
        }
        ArchiveInput::Modules { tree, dependencies } => {
            capture_modules(&mut builder, tree, dependencies)?
        }
        ArchiveInput::SyntaxDiff(diff) => capture_diff(
            &mut builder,
            diff.status(),
            diff.before(),
            diff.after(),
            diff.changes(),
            false,
        )?,
        ArchiveInput::OutlineDiff(diff) => capture_diff(
            &mut builder,
            diff.status(),
            diff.before(),
            diff.after(),
            diff.changes(),
            false,
        )?,
        ArchiveInput::CommentExtraction(extraction) => capture_comments(&mut builder, extraction)?,
    }
    Ok(builder.data)
}

struct ArchiveBuilder {
    data: Archive,
    budget: Budget,
}

impl ArchiveBuilder {
    fn new(kind: ArchiveKind, limits: ArchiveLimits) -> Self {
        Self {
            data: Archive {
                version: kind.format_version(),
                kind,
                files: Vec::new(),
                records: Vec::new(),
            },
            budget: Budget::new(limits),
        }
    }

    fn file(
        &mut self,
        version: FileVersion,
        edition: Option<RustEdition>,
        path: Option<&VirtualPath>,
        text: Option<&str>,
    ) -> Result<u32, ArchiveError> {
        self.budget.entries(1)?;
        let file_id = version.file_id.to_string();
        let revision = version.revision.to_string();
        self.budget.text(&file_id)?;
        self.budget.text(&revision)?;
        if let Some(text) = text {
            self.budget.text(text)?;
        }
        let path = path.map(|path| self.path(path)).transpose()?;
        let id = self.data.files.len() as u32;
        self.data.files.push(ArchiveFile {
            file_id,
            revision,
            edition: edition.map(edition_number),
            path,
            text: text.map(str::to_owned),
        });
        Ok(id)
    }

    fn source(
        &mut self,
        source: &SourceText,
        edition: RustEdition,
        path: Option<&VirtualPath>,
    ) -> Result<u32, ArchiveError> {
        self.file(source.version(), Some(edition), path, Some(source.text()))
    }

    fn row(
        &mut self,
        parent: Option<u32>,
        kind: RecordKind,
        type_name: &str,
        name: Option<&str>,
        span: Option<ArchiveSpan>,
    ) -> Result<u32, ArchiveError> {
        self.budget.entries(1)?;
        self.budget.text(type_name)?;
        if let Some(name) = name {
            self.budget.text(name)?;
        }
        let id = self.data.records.len() as u32;
        self.data.records.push(ArchiveRecord {
            parent,
            kind,
            type_name: type_name.to_owned(),
            name: name.map(str::to_owned),
            span,
            owner: None,
            fields: Vec::new(),
        });
        Ok(id)
    }

    fn field(
        &mut self,
        id: u32,
        key: &'static str,
        value: ArchiveValue,
    ) -> Result<(), ArchiveError> {
        self.budget.entries(1)?;
        self.budget.text(key)?;
        self.data.records[id as usize].fields.push(ArchiveField {
            name: key.to_owned(),
            value,
        });
        Ok(())
    }

    fn text(&mut self, id: u32, key: &'static str, text: &str) -> Result<(), ArchiveError> {
        self.budget.text(text)?;
        self.field(id, key, ArchiveValue::Text(text.to_owned()))
    }

    fn opt_text(
        &mut self,
        id: u32,
        key: &'static str,
        text: Option<&str>,
    ) -> Result<(), ArchiveError> {
        if let Some(text) = text {
            self.text(id, key, text)?;
        }
        Ok(())
    }

    fn id(&mut self, row: u32, key: &'static str, id: u64) -> Result<(), ArchiveError> {
        let id = id.to_string();
        self.budget.text(&id)?;
        self.field(row, key, ArchiveValue::Id(id))
    }

    fn path(&mut self, path: &VirtualPath) -> Result<ArchivePath, ArchiveError> {
        self.path_parts(path.root_id(), path.relative())
    }

    fn path_parts(&mut self, root_id: u64, relative: &str) -> Result<ArchivePath, ArchiveError> {
        let root_id = root_id.to_string();
        self.budget.text(&root_id)?;
        self.budget.text(relative)?;
        Ok(ArchivePath {
            root_id,
            relative: relative.to_owned(),
        })
    }

    fn path_field(
        &mut self,
        row: u32,
        key: &'static str,
        path: &VirtualPath,
    ) -> Result<(), ArchiveError> {
        let value = self.path(path)?;
        self.field(row, key, ArchiveValue::Path(value))
    }

    fn spot(
        &mut self,
        id: u32,
        key: &'static str,
        span: Option<ArchiveSpan>,
    ) -> Result<(), ArchiveError> {
        if let Some(span) = span {
            self.field(id, key, ArchiveValue::Span(span))?;
        }
        Ok(())
    }

    fn spans(
        &mut self,
        id: u32,
        key: &'static str,
        spans: impl IntoIterator<Item = ArchiveSpan>,
    ) -> Result<(), ArchiveError> {
        let mut values = Vec::new();
        for span in spans {
            self.budget.entries(1)?;
            values.push(span);
        }
        self.field(id, key, ArchiveValue::Spans(values))
    }

    fn owner(
        &mut self,
        row: u32,
        file: u32,
        owner: Option<CommentOwner<'_>>,
    ) -> Result<(), ArchiveError> {
        if let Some(owner) = owner {
            let location = owner.archive_location();
            let depth = u32::try_from(location.depth).map_err(|_| ArchiveError::Record(row))?;
            let syntax_kind = format!("{:?}", location.kind);
            let ownership = ownership_name(owner.ownership());
            self.budget.text(&syntax_kind)?;
            self.budget.text(ownership)?;
            self.data.records[row as usize].owner = Some(ArchiveAnchor {
                span: archive_span(file, location.span),
                depth,
                syntax_kind,
                ownership: ownership.to_owned(),
            });
        }
        Ok(())
    }

    fn content(&mut self, row: u32, status: FileContentStatus<'_>) -> Result<(), ArchiveError> {
        let (name, version) = match status {
            FileContentStatus::Declared => return self.text(row, "content", "Declared"),
            FileContentStatus::Receiving {
                version,
                expected_bytes,
                received_bytes,
            } => {
                if let Some(bytes) = expected_bytes {
                    self.field(row, "expected_bytes", ArchiveValue::Count(bytes))?;
                }
                self.field(row, "received_bytes", ArchiveValue::Count(received_bytes))?;
                ("Receiving", version)
            }
            FileContentStatus::Published { version } => ("Published", version),
            FileContentStatus::InvalidUtf8 {
                version,
                valid_up_to,
                error_len,
            } => {
                self.field(row, "valid_up_to", ArchiveValue::Count(valid_up_to))?;
                if let Some(bytes) = error_len {
                    self.field(row, "error_len", ArchiveValue::Count(u32::from(bytes)))?;
                }
                ("InvalidUtf8", version)
            }
            FileContentStatus::Unavailable { version, reason } => {
                self.text(row, "content_reason", reason)?;
                ("Unavailable", version)
            }
        };
        self.text(row, "content", name)?;
        self.id(row, "latest_file", version.file_id)?;
        self.id(row, "latest_revision", version.revision)
    }
}

fn whole_file(file: u32, source: &SourceText) -> Option<ArchiveSpan> {
    source
        .span(0, source.text().len() as u32)
        .map(|span| archive_span(file, span))
}

fn capture_syntax(
    builder: &mut ArchiveBuilder,
    root: SyntaxElement<'_>,
) -> Result<(), ArchiveError> {
    let parsed = root.parsed();
    let file = builder.source(parsed.source(), parsed.key().edition, None)?;
    let all = root.syntax_kind() == parsed.root().syntax_kind();
    let span = root.span();
    let mut parents = Vec::new();
    for (depth, node) in syntax_walk(root) {
        parents.truncate(depth);
        let kind = if node.is_token() {
            RecordKind::SyntaxToken
        } else {
            RecordKind::SyntaxNode
        };
        let node = builder.row(
            parents.last().copied(),
            kind,
            &node.kind_name(),
            None,
            node.span().map(|span| archive_span(file, span)),
        )?;
        parents.push(node);
    }
    capture_syntax_diagnostics(builder, 0, file, parsed.diagnostics(), |position| {
        all || span.zip(position).is_some_and(|(scope, pos)| {
            scope.start_byte() < scope.end_byte()
                && pos.start_byte() < scope.end_byte()
                && if pos.start_byte() == pos.end_byte() {
                    scope.start_byte() <= pos.start_byte()
                } else {
                    scope.start_byte() < pos.end_byte()
                }
        })
    })
}

fn capture_syntax_diagnostics(
    builder: &mut ArchiveBuilder,
    parent: u32,
    file: u32,
    diagnostics: &[SyntaxDiagnostic],
    includes: impl Fn(Option<SourceSpan>) -> bool,
) -> Result<(), ArchiveError> {
    for diagnostic in diagnostics {
        if includes(diagnostic.span()) {
            let row = builder.row(
                Some(parent),
                RecordKind::Diagnostic,
                "syntax",
                None,
                diagnostic.span().map(|span| archive_span(file, span)),
            )?;
            builder.text(row, "message", diagnostic.message())?;
        }
    }
    Ok(())
}

fn capture_file_outline(
    builder: &mut ArchiveBuilder,
    root: u32,
    file: u32,
    outline: &FileOutline,
) -> Result<(), ArchiveError> {
    builder.field(root, "file", ArchiveValue::File(file))?;
    builder.spans(
        root,
        "attributes",
        outline.attributes().map(|span| archive_span(file, span)),
    )?;
    let first = builder.data.records.len() as u32;
    for node in outline.nodes() {
        let parent = node
            .parent()
            .and_then(|node| node.index_in(outline))
            .map_or(root, |index| first + index as u32);
        capture_outline_node(builder, parent, file, node)?;
    }
    capture_syntax_diagnostics(builder, root, file, outline.diagnostics(), |_| true)
}

fn capture_outline_node(
    builder: &mut ArchiveBuilder,
    parent: u32,
    file: u32,
    node: OutlineNode<'_>,
) -> Result<(), ArchiveError> {
    let details = node.kind();
    let kind = match &details {
        OutlineNodeKind::Module(_) => "module",
        OutlineNodeKind::Function => "function",
        OutlineNodeKind::Struct => "struct",
        OutlineNodeKind::Enum => "enum",
        OutlineNodeKind::Union => "union",
        OutlineNodeKind::Variant => "variant",
        OutlineNodeKind::Field => "field",
        OutlineNodeKind::Trait => "trait",
        OutlineNodeKind::TraitAlias => "trait_alias",
        OutlineNodeKind::Impl { .. } => "impl",
        OutlineNodeKind::TypeAlias => "type_alias",
        OutlineNodeKind::Const => "const",
        OutlineNodeKind::Static => "static",
        OutlineNodeKind::Use => "use",
        OutlineNodeKind::UseTree { .. } => "use_tree",
        OutlineNodeKind::ExternCrate { .. } => "extern_crate",
        OutlineNodeKind::ExternBlock => "extern_block",
        OutlineNodeKind::MacroDefinition => "macro_definition",
        OutlineNodeKind::MacroCall { .. } => "macro_call",
        OutlineNodeKind::Block => "block",
    };
    let (state, name, name_span) = outline_name(node.name());
    let local = |span: Option<SourceSpan>| span.map(|span| archive_span(file, span));
    let row = builder.row(
        Some(parent),
        RecordKind::OutlineNode,
        kind,
        name,
        local(node.span()),
    )?;
    builder.text(row, "name_state", state)?;
    builder.spot(row, "name_span", local(name_span))?;
    builder.spot(row, "signature", local(node.signature_span()))?;
    builder.spot(row, "visibility", local(node.visibility_span()))?;
    builder.spot(row, "body", local(node.body_span()))?;
    builder.spans(
        row,
        "attributes",
        node.attributes().map(|span| archive_span(file, span)),
    )?;
    let (path, alias) = match details {
        OutlineNodeKind::Module(form) => {
            builder.text(
                row,
                "form",
                match form {
                    ModuleForm::Inline => "inline",
                    ModuleForm::OutOfLine => "out_of_line",
                    ModuleForm::Incomplete => "incomplete",
                },
            )?;
            (None, None)
        }
        OutlineNodeKind::Impl {
            for_span,
            trait_span,
            self_type_span,
        } => {
            builder.spot(row, "for", local(for_span))?;
            builder.spot(row, "trait", local(trait_span))?;
            builder.spot(row, "self_type", local(self_type_span))?;
            (None, None)
        }
        OutlineNodeKind::UseTree {
            form,
            path_span,
            alias,
        } => {
            builder.text(
                row,
                "form",
                match form {
                    UseTreeForm::Path => "path",
                    UseTreeForm::Group => "group",
                    UseTreeForm::Glob => "glob",
                    UseTreeForm::Incomplete => "incomplete",
                },
            )?;
            (path_span, alias)
        }
        OutlineNodeKind::ExternCrate {
            crate_name_span,
            alias,
        } => (crate_name_span, alias),
        OutlineNodeKind::MacroCall { path_span } => (path_span, None),
        _ => (None, None),
    };
    builder.spot(row, "path_span", local(path))?;
    if let Some(alias) = alias {
        let (state, name, span) = outline_name(alias);
        builder.text(row, "alias_state", state)?;
        builder.opt_text(row, "alias", name)?;
        builder.spot(row, "alias_span", local(span))?;
    }
    Ok(())
}

fn outline_name(name: OutlineName<'_>) -> (&'static str, Option<&str>, Option<SourceSpan>) {
    match name {
        OutlineName::Named { text, span } => ("named", Some(text), Some(span)),
        OutlineName::Unnamed => ("unnamed", None, None),
        OutlineName::Missing => ("missing", None, None),
    }
}

fn capture_directory(
    builder: &mut ArchiveBuilder,
    directory: &DirectoryOutline<'_>,
    edition: RustEdition,
) -> Result<(), ArchiveError> {
    let root = builder.row(None, RecordKind::Directory, "directory_outline", None, None)?;
    let mut paths = BTreeMap::new();
    for virtual_root in directory.roots() {
        for node in std::iter::once(virtual_root).chain(virtual_root.descendants()) {
            let parent = node
                .parent()
                .map_or(root, |parent| paths[parent.entry().path()]);
            let entry = node.entry();
            let path = entry.path();
            let name = path
                .relative()
                .rsplit('/')
                .next()
                .filter(|name| !name.is_empty());
            let (kind, type_name) = match entry {
                InventoryEntry::Directory { .. } => (RecordKind::Directory, "directory"),
                InventoryEntry::File { .. } if entry.is_rust_source() => {
                    (RecordKind::File, "rust_file")
                }
                InventoryEntry::File { .. } => (RecordKind::File, "other_file"),
            };
            let content = node.content();
            let source = content
                .as_ref()
                .and_then(|content| content.published)
                .map(Arc::as_ref);
            let file = source
                .map(|source| builder.source(source, edition, Some(path)))
                .transpose()?;
            let span = file
                .zip(source)
                .and_then(|(file, source)| whole_file(file, source));
            let row = builder.row(Some(parent), kind, type_name, name, span)?;
            paths.insert(path, row);
            builder.path_field(row, "path", path)?;
            if let InventoryEntry::File { file_id, rust, .. } = entry {
                builder.id(row, "file_id", *file_id)?;
                builder.field(row, "rust", ArchiveValue::Flag(entry.is_rust_source()))?;
                if let Some(hint) = rust {
                    builder.field(row, "rust_hint", ArchiveValue::Flag(*hint))?;
                }
            }
            if let Some(content) = content {
                builder.content(row, content.latest)?;
            }
            if let Some(file) = file {
                if let Some(outline) = node.file_outline(edition) {
                    capture_file_outline(builder, row, file, outline)?;
                } else {
                    builder.field(row, "file", ArchiveValue::File(file))?;
                }
            }
        }
    }
    Ok(())
}

fn capture_build(
    builder: &mut ArchiveBuilder,
    parent: u32,
    context: &BuildContext<'_>,
) -> Result<(), ArchiveError> {
    let root = builder.row(Some(parent), RecordKind::Build, "build", None, None)?;
    builder.id(root, "crate_instance_id", context.crate_instance_id)?;
    builder.path_field(root, "root", context.root)?;
    builder.field(
        root,
        "edition",
        ArchiveValue::Count(edition_number(context.edition)),
    )?;
    builder.text(root, "target_triple", context.target_triple)?;
    builder.text(root, "compilation_mode", context.compilation_mode)?;
    builder.text(root, "cfg_source", context.cfg_source)?;
    builder.field(
        root,
        "cfg_complete",
        ArchiveValue::Flag(context.cfg_complete),
    )?;
    for cfg in context.cfg {
        let row = builder.row(Some(root), RecordKind::Cfg, "cfg", Some(cfg.name), None)?;
        builder.opt_text(row, "value", cfg.value)?;
        builder.field(row, "enabled", ArchiveValue::Flag(cfg.enabled))?;
    }
    for mapping in context.path_mappings {
        let row = builder.row(
            Some(root),
            RecordKind::PathMapping,
            "path_mapping",
            None,
            None,
        )?;
        builder.path_field(row, "base", mapping.base)?;
        builder.path_field(row, "path", mapping.path)?;
        builder.text(row, "requested", mapping.requested)?;
    }
    Ok(())
}

fn activity_name(activity: ModuleActivity) -> &'static str {
    match activity {
        ModuleActivity::Active => "Active",
        ModuleActivity::Inactive => "Inactive",
        ModuleActivity::Pending => "Pending",
    }
}

fn resolution_value(resolution: ModuleResolution) -> (&'static str, Option<SourceSpan>) {
    let label = match resolution {
        ModuleResolution::NotEvaluated => "NotEvaluated",
        ModuleResolution::Resolved => "Resolved",
        ModuleResolution::WaitingForInventory => "WaitingForInventory",
        ModuleResolution::Missing => "Missing",
        ModuleResolution::OutsideRoots => "OutsideRoots",
        ModuleResolution::AmbiguousPath => "AmbiguousPath",
        ModuleResolution::NeedsPathMapping => "NeedsPathMapping",
        ModuleResolution::InvalidPath => "InvalidPath",
        ModuleResolution::InvalidAttribute { span } => return ("InvalidAttribute", Some(span)),
        ModuleResolution::NotRustSource => "NotRustSource",
        ModuleResolution::WaitingForSource => "WaitingForSource",
        ModuleResolution::SourceUnavailable => "SourceUnavailable",
        ModuleResolution::IncompleteSyntax => "IncompleteSyntax",
        ModuleResolution::DuplicateName => "DuplicateName",
        ModuleResolution::Cycle => "Cycle",
        ModuleResolution::LimitReached => "LimitReached",
    };
    (label, None)
}

fn version_key(version: FileVersion) -> (u64, u64) {
    (version.file_id, version.revision)
}

fn capture_modules(
    builder: &mut ArchiveBuilder,
    tree: &ModuleTree<'_>,
    dependencies: Option<&CrateDependencies<'_>>,
) -> Result<(), ArchiveError> {
    if dependencies.is_some_and(|dependencies| !dependencies.is_for(tree)) {
        return Err(ArchiveError::Dependencies);
    }
    let mut modules = Vec::new();
    let mut files = BTreeMap::<_, (u32, Option<u32>)>::new();
    for node in tree.nodes() {
        let parent = node
            .parent()
            .and_then(|parent| parent.index_in(tree))
            .map(|index| modules[index]);
        let declaration = node.declaration();
        let declared_at = declaration.as_ref().and_then(OutlineNode::span);
        let archived = |span: SourceSpan| {
            files
                .get(&version_key(span.version()))
                .map(|entry| archive_span(entry.0, span))
        };
        let row = builder.row(
            parent,
            RecordKind::Module,
            "module",
            node.name(),
            declared_at.and_then(archived),
        )?;
        modules.push(row);
        builder.spot(
            row,
            "declaration_signature",
            declaration
                .and_then(|node| node.signature_span())
                .and_then(archived),
        )?;
        builder.spot(
            row,
            "lexical_scope",
            node.lexical_scope().and_then(archived),
        )?;

        let definition = node.definition();
        let content = node.content();
        if let Some(source) = definition
            .as_ref()
            .map(|def| def.outline.source())
            .or_else(|| {
                content
                    .as_ref()
                    .and_then(|content| content.published)
                    .map(Arc::as_ref)
            })
        {
            let version = version_key(source.version());
            let path = definition.as_ref().map(|def| def.path);
            let (file, mut file_row) = match files.get(&version).copied() {
                Some(entry) => entry,
                None => (builder.source(source, tree.context().edition, path)?, None),
            };
            builder.field(row, "file", ArchiveValue::File(file))?;
            if let Some(definition) = definition.as_ref() {
                if builder.data.files[file as usize].path.is_none() {
                    builder.data.files[file as usize].path = Some(builder.path(definition.path)?);
                }
                if file_row.is_none() {
                    let name = definition.path.relative().rsplit('/').next();
                    let record = builder.row(
                        Some(0),
                        RecordKind::File,
                        "file_outline",
                        name,
                        whole_file(file, source),
                    )?;
                    builder.path_field(record, "path", definition.path)?;
                    capture_file_outline(builder, record, file, definition.outline)?;
                    file_row = Some(record);
                }
                builder.spot(row, "definition", Some(archive_span(file, definition.span)))?;
                builder.path_field(row, "path", definition.path)?;
                builder.field(
                    row,
                    "file_record",
                    ArchiveValue::Record(file_row.expect("定义已经写入文件大纲")),
                )?;
            }
            files.insert(version, (file, file_row));
        }
        if let Some(content) = content {
            builder.content(row, content.latest)?;
        }
        let activity = node.activity();
        let resolution = node.resolution();
        let (name, at) = resolution_value(resolution);
        builder.text(row, "activity", activity_name(activity))?;
        builder.text(row, "resolution", name)?;
        builder.spot(
            row,
            "resolution_span",
            at.and_then(|span| {
                files
                    .get(&version_key(span.version()))
                    .map(|entry| archive_span(entry.0, span))
            }),
        )?;
        for candidate in node.candidates() {
            let row = builder.row(
                Some(row),
                RecordKind::ModuleCandidate,
                "candidate",
                None,
                None,
            )?;
            builder.path_field(row, "base", candidate.base)?;
            builder.text(row, "requested", candidate.requested)?;
            if let Some(path) = candidate.path {
                builder.path_field(row, "path", path)?;
            }
            if let Some(lookup) = candidate.lookup {
                let name = match lookup {
                    InventoryLookup::Listed(entry) => {
                        if let InventoryEntry::File { file_id, .. } = entry {
                            builder.id(row, "file_id", *file_id)?;
                        }
                        "Listed"
                    }
                    InventoryLookup::Missing => "Missing",
                    InventoryLookup::Unknown => "Unknown",
                    InventoryLookup::OutsideRoots => "OutsideRoots",
                };
                builder.text(row, "lookup", name)?;
            }
        }
        if let Some(dependencies) = dependencies.filter(|_| {
            activity == ModuleActivity::Active
                && resolution == ModuleResolution::Resolved
                && definition.is_some()
        }) {
            for external in dependencies
                .external_crates(node)
                .map_err(|_| ArchiveError::Dependencies)?
            {
                let (kind, id) = match external {
                    ExternalCrate::Package(id) => ("package", id),
                    ExternalCrate::Toolchain(id) => ("toolchain", id),
                };
                builder.row(Some(row), RecordKind::Dependency, kind, Some(id), None)?;
            }
        }
    }
    capture_build(builder, 0, tree.context())?;
    if let Some(limit) = tree.limit_reached() {
        let (kind, at) = match limit {
            ModuleLimit::Files { at } => ("Files", at),
            ModuleLimit::Nodes { at } => ("Nodes", at),
            ModuleLimit::Candidates { at } => ("Candidates", at),
        };
        builder.text(0, "limit", kind)?;
        builder.spot(
            0,
            "limit_span",
            at.and_then(|span| {
                files
                    .get(&version_key(span.version()))
                    .map(|entry| archive_span(entry.0, span))
            }),
        )?;
    }
    Ok(())
}

// 比较端各有独立文件表映射。相同数值版本在不同端可保存不同文本，见 tests/serialization.rs #2。
struct SideFiles {
    row: u32,
    edition: Option<RustEdition>,
    files: BTreeMap<(u64, u64), u32>,
}

impl SideFiles {
    fn span(
        &mut self,
        builder: &mut ArchiveBuilder,
        span: SourceSpan,
    ) -> Result<ArchiveSpan, ArchiveError> {
        let number = match self.files.entry(version_key(span.version())) {
            std::collections::btree_map::Entry::Occupied(entry) => *entry.get(),
            std::collections::btree_map::Entry::Vacant(entry) => {
                // 低预算和待定路径仍可公开位置。没有原文字节时只保存该侧已确认的身份。
                let file = builder.file(span.version(), self.edition, None, None)?;
                let row = builder.row(
                    Some(self.row),
                    RecordKind::File,
                    "diff_position_file",
                    None,
                    None,
                )?;
                builder.field(row, "file", ArchiveValue::File(file))?;
                *entry.insert(file)
            }
        };
        Ok(archive_span(number, span))
    }

    fn optional(
        &mut self,
        builder: &mut ArchiveBuilder,
        span: Option<SourceSpan>,
    ) -> Result<Option<ArchiveSpan>, ArchiveError> {
        span.map(|span| self.span(builder, span)).transpose()
    }

    fn spot(
        &mut self,
        builder: &mut ArchiveBuilder,
        row: u32,
        key: &'static str,
        span: Option<SourceSpan>,
    ) -> Result<(), ArchiveError> {
        let span = self.optional(builder, span)?;
        builder.spot(row, key, span)
    }

    fn spans(
        &mut self,
        builder: &mut ArchiveBuilder,
        row: u32,
        key: &'static str,
        spans: &[SourceSpan],
    ) -> Result<(), ArchiveError> {
        let mut archived = Vec::new();
        for &span in spans {
            builder.budget.entries(1)?;
            archived.push(self.span(builder, span)?);
        }
        builder.field(row, key, ArchiveValue::Spans(archived))
    }

    fn path(
        &mut self,
        builder: &mut ArchiveBuilder,
        parent: u32,
        path: &[ModulePathStep<'_>],
    ) -> Result<(), ArchiveError> {
        for step in path {
            let row = builder.row(
                Some(parent),
                RecordKind::PathStep,
                "path_step",
                Some(step.name),
                None,
            )?;
            self.spot(builder, row, "lexical_scope", step.lexical_scope)?;
        }
        Ok(())
    }
}

fn capture_side(
    builder: &mut ArchiveBuilder,
    row: u32,
    side: &DiffSide<'_>,
    positions_only: bool,
) -> Result<SideFiles, ArchiveError> {
    let mut files = SideFiles {
        row,
        edition: side
            .context
            .map(|ctx| ctx.edition)
            .or_else(|| side.files.first().map(|file| file.edition)),
        files: BTreeMap::new(),
    };
    builder.id(row, "snapshot", side.snapshot)?;
    for source in &side.files {
        if positions_only {
            files.span(
                builder,
                source.source.span(0, 0).ok_or(ArchiveError::Record(row))?,
            )?;
            continue;
        }
        let file = builder.source(source.source, source.edition, source.path)?;
        files
            .files
            .entry(version_key(source.source.version()))
            .or_insert(file);
        let name = source
            .path
            .and_then(|path| path.relative().rsplit('/').next());
        let record = builder.row(
            Some(row),
            RecordKind::File,
            "diff_file",
            name,
            whole_file(file, source.source),
        )?;
        builder.field(record, "file", ArchiveValue::File(file))?;
        if let Some(path) = source.path {
            builder.path_field(record, "path", path)?;
        }
        if let Some(content) = source.content {
            builder.content(record, content)?;
        }
        capture_syntax_diagnostics(builder, record, file, source.diagnostics, |_| true)?;
    }
    builder.data.records[row as usize].span = files.optional(builder, side.span)?;
    if let Some(context) = &side.context {
        capture_build(builder, row, context)?;
    }
    if let Some(module) = &side.module {
        builder.text(row, "target", module.target)?;
        builder.text(row, "configuration", module.configuration)?;
        builder.id(row, "crate_instance_id", module.crate_instance_id)?;
        builder.text(row, "target_triple", module.target_triple)?;
        builder.text(row, "compilation_mode", module.compilation_mode)?;
        builder.field(
            row,
            "edition",
            ArchiveValue::Count(edition_number(module.edition)),
        )?;
        builder.field(row, "descendants", ArchiveValue::Flag(module.descendants))?;
        files.path(builder, row, module.path)?;
    }
    Ok(files)
}

fn capture_diff(
    builder: &mut ArchiveBuilder,
    status: DiffStatus,
    before: &DiffSide<'_>,
    after: &DiffSide<'_>,
    changes: &[crate::diff::Change<'_>],
    positions_only: bool,
) -> Result<(), ArchiveError> {
    use crate::diff::ChangeKind;
    let status = match status {
        DiffStatus::Complete => "complete",
        DiffStatus::Partial => "partial",
        DiffStatus::Limited(DiffLimit::Elements) => "limited_elements",
        DiffStatus::Limited(DiffLimit::Changes) => "limited_changes",
    };
    let root = builder.row(None, RecordKind::Diff, status, None, None)?;
    let before_row = builder.row(Some(root), RecordKind::Side, "before", None, None)?;
    let after_row = builder.row(Some(root), RecordKind::Side, "after", None, None)?;
    let mut before = capture_side(builder, before_row, before, positions_only)?;
    let mut after = capture_side(builder, after_row, after, positions_only)?;
    for change in changes {
        let kind = match change.kind {
            ChangeKind::Added => "added",
            ChangeKind::Removed => "removed",
            ChangeKind::Changed => "changed",
            ChangeKind::Renamed => "renamed",
            ChangeKind::Moved => "moved",
            ChangeKind::Replaced => "replaced",
            ChangeKind::Uncertain => "uncertain",
        };
        let row = builder.row(Some(root), RecordKind::Change, kind, None, None)?;
        builder.budget.entries(change.fields.len())?;
        let mut fields = Vec::new();
        for field in &change.fields {
            let name = format!("{field:?}");
            builder.budget.text(&name)?;
            fields.push(name);
        }
        builder.field(row, "fields", ArchiveValue::Texts(fields))?;
        if let Some(subject) = &change.before {
            capture_subject(builder, row, "before", &mut before, subject)?;
        }
        if let Some(subject) = &change.after {
            capture_subject(builder, row, "after", &mut after, subject)?;
        }
        if let Some(uncertain) = &change.uncertainty {
            let kind = match uncertain.reason {
                UncertainReason::Ambiguous => "ambiguous",
                UncertainReason::SyntaxRecovery => "syntax_recovery",
                UncertainReason::Configuration => "configuration",
                UncertainReason::Inventory => "inventory",
                UncertainReason::Source => "source",
                UncertainReason::Expansion => "expansion",
                UncertainReason::Module(_) => "module",
            };
            let row = builder.row(Some(row), RecordKind::Uncertain, kind, None, None)?;
            before.spot(builder, row, "before_scope", uncertain.before_scope)?;
            after.spot(builder, row, "after_scope", uncertain.after_scope)?;
            if let UncertainReason::Module(resolution) = uncertain.reason {
                // 无效控制属性先使所属模块待定。比较结果在对应变化实体上保留属性位置。
                let (name, _) = resolution_value(resolution);
                builder.text(row, "resolution", name)?;
            }
            for subject in &uncertain.before_candidates {
                capture_subject(builder, row, "before", &mut before, subject)?;
            }
            for subject in &uncertain.after_candidates {
                capture_subject(builder, row, "after", &mut after, subject)?;
            }
        }
    }
    Ok(())
}

fn capture_subject(
    builder: &mut ArchiveBuilder,
    parent: u32,
    side: &str,
    files: &mut SideFiles,
    subject: &ChangeSubject<'_>,
) -> Result<(), ArchiveError> {
    let span = files.optional(builder, subject.span)?;
    let row = builder.row(
        Some(parent),
        RecordKind::Subject,
        &subject.kind,
        subject.name,
        span,
    )?;
    builder.text(row, "side", side)?;
    builder.opt_text(row, "signature", subject.signature)?;
    files.spot(builder, row, "visibility", subject.visibility)?;
    builder.opt_text(row, "generation_origin", subject.generation_origin)?;
    files.spot(builder, row, "expansion_call", subject.expansion_call)?;
    if let Some(path) = subject.path {
        builder.path_field(row, "path", path)?;
    }
    files.spot(builder, row, "definition", subject.definition)?;
    files.spans(builder, row, "attributes", &subject.attributes)?;
    files.spans(builder, row, "docs", &subject.docs)?;
    files.spot(builder, row, "initializer", subject.initializer)?;
    if let Some(activity) = subject.activity {
        builder.text(row, "activity", activity_name(activity))?;
    }
    if let Some(resolution) = subject.resolution {
        let (name, at) = resolution_value(resolution);
        builder.text(row, "resolution", name)?;
        files.spot(builder, row, "resolution_span", at)?;
    }
    if let Some(content) = subject.content {
        builder.content(row, content)?;
    }
    if let Some(path) = &subject.module_path {
        builder.field(row, "module_path", ArchiveValue::Flag(true))?;
        files.path(builder, row, path)?;
    }
    Ok(())
}

fn comment_name(kind: CommentKind) -> &'static str {
    match kind {
        CommentKind::Line => "line",
        CommentKind::Block => "block",
        CommentKind::OuterLineDoc => "outer_line_doc",
        CommentKind::OuterBlockDoc => "outer_block_doc",
        CommentKind::InnerLineDoc => "inner_line_doc",
        CommentKind::InnerBlockDoc => "inner_block_doc",
    }
}

fn capture_comments(
    builder: &mut ArchiveBuilder,
    extraction: &CommentExtraction,
) -> Result<(), ArchiveError> {
    let index = extraction.index();
    let file = builder.source(index.source(), index.key().edition, None)?;
    let root = builder.row(
        None,
        RecordKind::Extraction,
        "comment_extraction",
        None,
        whole_file(file, index.source()),
    )?;
    builder.field(root, "file", ArchiveValue::File(file))?;
    let span = |span| archive_span(file, span);
    if let Some(limit) = extraction.limit_reached() {
        let (name, at) = match limit {
            CommentLimit::Groups(at) => ("Groups", at),
            CommentLimit::Records(at) => ("Records", at),
            CommentLimit::Bytes(at) => ("Bytes", at),
            CommentLimit::Cancelled(at) => ("Cancelled", at),
        };
        builder.text(root, "limit", name)?;
        builder.spot(root, "limit_span", Some(span(at)))?;
    }
    for comment in index.comments() {
        let row = builder.row(
            Some(root),
            RecordKind::Comment,
            comment_name(comment.kind()),
            None,
            Some(span(comment.span())),
        )?;
        builder.spot(row, "body", Some(span(comment.body_span())))?;
        if let Some(issue) = comment.issue() {
            builder.text(row, "issue", &format!("{issue:?}"))?;
        }
        if let Some(parent) = comment.lexical_parent() {
            let location = parent.archive_location();
            let depth = u32::try_from(location.depth).map_err(|_| ArchiveError::Record(row))?;
            builder.spot(row, "lexical_parent", Some(span(location.span)))?;
            builder.field(row, "lexical_depth", ArchiveValue::Count(depth))?;
            builder.text(row, "lexical_kind", &format!("{:?}", location.kind))?;
        }
        builder.owner(row, file, comment.owner())?;
    }
    for entry in extraction.records() {
        let (kind, name) = match entry.kind() {
            ExtractedKind::Design => ("design", None),
            ExtractedKind::Mermaid => ("mermaid", None),
            ExtractedKind::Custom(name) => ("custom", Some(name.as_str())),
        };
        let row = builder.row(
            Some(root),
            RecordKind::Extracted,
            kind,
            name,
            entry
                .marker()
                .or_else(|| entry.parts().first().copied())
                .map(span),
        )?;
        builder.text(row, "text", entry.text())?;
        builder.spans(row, "parts", entry.parts().iter().copied().map(span))?;
        builder.spans(
            row,
            "members",
            entry.comments().map(|comment| span(comment.span())),
        )?;
        builder.spot(row, "marker", entry.marker().map(span))?;
        builder.budget.entries(entry.fields().len())?;
        let mut fields = Vec::new();
        for (name, value) in entry.fields() {
            builder.budget.text(name)?;
            builder.budget.text(value)?;
            fields.push((name.clone(), value.clone()));
        }
        builder.field(row, "fields", ArchiveValue::Pairs(fields))?;
        builder.owner(row, file, entry.owner())?;
    }
    for run in extraction.runs() {
        let kind = match run.status {
            CommentStatus::NotRun => "not_run",
            CommentStatus::NotApplicable => "not_applicable",
            CommentStatus::Passed => "passed",
            CommentStatus::Violations => "violations",
            CommentStatus::Skipped { .. } => "skipped",
            CommentStatus::Failed(_) => "failed",
            CommentStatus::InvalidResponse => "invalid_response",
        };
        let row = builder.row(
            Some(root),
            RecordKind::CommentRun,
            kind,
            None,
            Some(span(run.span)),
        )?;
        builder.spot(row, "unclosed_mermaid", run.unclosed_mermaid.map(span))?;
        match &run.status {
            CommentStatus::Skipped { span: at, issue } => {
                builder.spot(row, "issue_span", Some(span(*at)))?;
                builder.text(row, "issue", &format!("{issue:?}"))?;
            }
            CommentStatus::Failed(message) => builder.text(row, "message", message)?,
            _ => {}
        }
        for diagnostic in &run.diagnostics {
            let row = builder.row(
                Some(row),
                RecordKind::Diagnostic,
                "comment",
                None,
                Some(span(diagnostic.span)),
            )?;
            builder.text(row, "message", &diagnostic.message)?;
        }
    }
    Ok(())
}
