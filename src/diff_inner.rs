use crate::views::syntax_walk;

struct WorkBudget {
    remaining: u32,
}

impl WorkBudget {
    fn take(&mut self) -> bool {
        if self.remaining == 0 {
            return false;
        }
        self.remaining -= 1;
        true
    }
}

struct CstEntry<'a> {
    depth: usize,
    element: SyntaxElement<'a>,
    text: Option<&'a str>,
}

impl CstEntry<'_> {
    fn role_eq(&self, other: &Self) -> bool {
        self.depth == other.depth
            && self.element.syntax_kind() == other.element.syntax_kind()
            && self.element.is_token() == other.element.is_token()
    }

    fn equal(&self, other: &Self) -> bool {
        self.role_eq(other) && self.text == other.text
    }

    fn subject<'a>(&self) -> ChangeSubject<'a> {
        empty_subject(self.element.kind_name(), self.element.span())
    }
}

impl<'a> SyntaxDiff<'a> {
    fn compare_inner(
        before: DiffInput<SyntaxElement<'a>>,
        after: DiffInput<SyntaxElement<'a>>,
        options: DiffOptions,
    ) -> Self {
        let mut result = Compared {
            before: syntax_side(before.snapshot, &before.view),
            after: syntax_side(after.snapshot, &after.view),
            changes: Vec::new(),
            status: DiffStatus::Complete,
        };
        if same_syntax_position(&before.view, &after.view) {
            return Self { result };
        }
        let replacement = Change {
            kind: ChangeKind::Replaced,
            before: Some(empty_subject(before.view.kind_name(), before.view.span())),
            after: Some(empty_subject(after.view.kind_name(), after.view.span())),
            fields: vec![ChangeField::Structure],
            uncertainty: None,
        };
        let mut work = WorkBudget {
            remaining: options.elements,
        };
        let sequences = collect_syntax(before.view, &mut work, options.trivia).and_then(|before| {
            let after = collect_syntax(after.view, &mut work, options.trivia)?;
            Some((before, after))
        });
        if let Some((before, after)) = sequences {
            compare_syntax_sequences(&mut result, &before, &after, replacement, options.changes);
        } else {
            result.status = DiffStatus::Limited(DiffLimit::Elements);
            if options.changes > 0 {
                result.changes.push(replacement);
            }
        }
        Self { result }
    }
}

fn syntax_side<'a>(snapshot: u64, view: &SyntaxElement<'a>) -> DiffSide<'a> {
    let parsed = view.parsed();
    DiffSide {
        snapshot,
        span: view.span(),
        files: vec![DiffFile {
            source: parsed.source(),
            edition: parsed.key().edition,
            diagnostics: parsed.diagnostics(),
            content: None,
            path: None,
        }],
        context: None,
        module: None,
    }
}

fn same_syntax_position(before: &SyntaxElement<'_>, after: &SyntaxElement<'_>) -> bool {
    let original = before.parsed();
    let later = after.parsed();
    if original.key() != later.key() || !std::ptr::eq(original.source(), later.source()) {
        return false;
    }
    if let (Some(before), Some(after)) = (before.location(), after.location()) {
        return before == after && before.span.start_byte() != before.span.end_byte();
    }
    before.is_token()
        && after.is_token()
        && before.syntax_kind() == after.syntax_kind()
        && before
            .span()
            .is_some_and(|span| span.start_byte() != span.end_byte() && Some(span) == after.span())
}

fn collect_syntax<'a>(
    root: SyntaxElement<'a>,
    work: &mut WorkBudget,
    trivia: bool,
) -> Option<Vec<CstEntry<'a>>> {
    let source = root.parsed().source();
    let mut entries = Vec::new();
    for (depth, element) in syntax_walk(root) {
        if !work.take() {
            return None;
        }
        if !trivia && element.syntax_kind().is_trivia() {
            continue;
        }
        let text = if element.is_token() {
            element.span().and_then(|span| source.slice(span))
        } else {
            None
        };
        entries.push(CstEntry {
            depth,
            element,
            text,
        });
    }
    Some(entries)
}

fn compare_syntax_sequences<'a>(
    result: &mut Compared<'a>,
    before: &[CstEntry<'_>],
    after: &[CstEntry<'_>],
    replacement: Change<'a>,
    limit: u32,
) {
    let prefix = before
        .iter()
        .zip(after)
        .take_while(|(before, after)| before.equal(after))
        .count();
    let before = &before[prefix..];
    let after = &after[prefix..];
    let suffix = before
        .iter()
        .rev()
        .zip(after.iter().rev())
        .take_while(|(before, after)| before.equal(after))
        .count();
    let before = &before[..before.len() - suffix];
    let after = &after[..after.len() - suffix];
    if before.is_empty() || after.is_empty() {
        let (side, kind) = if before.is_empty() {
            (after, ChangeKind::Added)
        } else {
            (before, ChangeKind::Removed)
        };
        for row in side {
            let (before, after) = if kind == ChangeKind::Added {
                (None, Some(row.subject()))
            } else {
                (Some(row.subject()), None)
            };
            if !save_change(
                result,
                limit,
                Change {
                    kind,
                    before,
                    after,
                    fields: vec![ChangeField::Structure],
                    uncertainty: None,
                },
            ) {
                break;
            }
        }
    } else if before.len() == after.len()
        && before
            .iter()
            .zip(after)
            .all(|(before, after)| before.role_eq(after))
    {
        for (before, after) in before
            .iter()
            .zip(after)
            .filter(|(before, after)| !before.equal(after))
        {
            if !save_change(
                result,
                limit,
                Change {
                    kind: ChangeKind::Changed,
                    before: Some(before.subject()),
                    after: Some(after.subject()),
                    fields: vec![ChangeField::Structure],
                    uncertainty: None,
                },
            ) {
                break;
            }
        }
    } else {
        save_change(result, limit, replacement);
    }
}

fn save_change<'a>(result: &mut Compared<'a>, limit: u32, change: Change<'a>) -> bool {
    if result.changes.len() == limit as usize {
        result.status = DiffStatus::Limited(DiffLimit::Changes);
        return false;
    }
    if change.uncertainty.is_some() && result.status == DiffStatus::Complete {
        result.status = DiffStatus::Partial;
    }
    result.changes.push(change);
    true
}

fn empty_subject(kind: String, span: Option<SourceSpan>) -> ChangeSubject<'static> {
    ChangeSubject {
        kind,
        span,
        name: None,
        signature: None,
        visibility: None,
        module_path: None,
        generation_origin: None,
        expansion_call: None,
        path: None,
        definition: None,
        attributes: Vec::new(),
        docs: Vec::new(),
        initializer: None,
        activity: None,
        resolution: None,
        content: None,
    }
}

impl<'a> TextPatch<'a> {
    fn between_inner(before: &'a SourceText, after: &'a SourceText) -> Self {
        let old = before.text();
        let new = after.text();
        let edit = if old == new {
            None
        } else {
            let mut prefix = old
                .bytes()
                .zip(new.bytes())
                .take_while(|(a, b)| a == b)
                .count();
            // 共享的 UTF-8 字节可能停在字符中间。端点逐步退回完整字符。
            while !old.is_char_boundary(prefix) || !new.is_char_boundary(prefix) {
                prefix -= 1;
            }
            let mut suffix = old[prefix..]
                .bytes()
                .rev()
                .zip(new[prefix..].bytes().rev())
                .take_while(|(a, b)| a == b)
                .count();
            while !old.is_char_boundary(old.len() - suffix)
                || !new.is_char_boundary(new.len() - suffix)
            {
                suffix -= 1;
            }
            let old_end = old.len() - suffix;
            let delete = before
                .span(prefix as u32, old_end as u32)
                .expect("已验证的原始 UTF-8 字节范围");
            Some(TextEdit {
                delete,
                replacement: &new[prefix..new.len() - suffix],
            })
        };
        Self {
            before,
            after,
            edit,
        }
    }

    fn apply_inner(
        &self,
        source: &SourceText,
        byte_limit: u32,
    ) -> Result<String, DiffError<'static>> {
        if !std::ptr::eq(source, self.before) {
            return Err(DiffError::TextBase);
        }
        let bytes = self.after.text().len() as u32;
        if bytes > byte_limit {
            return Err(DiffError::TextLimit {
                bytes,
                limit: byte_limit,
            });
        }
        let old = source.text();
        let Some(edit) = self.edit else {
            return Ok(old.to_owned());
        };
        let mut text = String::with_capacity(bytes as usize);
        text.push_str(&old[..edit.delete.start_byte() as usize]);
        text.push_str(edit.replacement);
        text.push_str(&old[edit.delete.end_byte() as usize..]);
        Ok(text)
    }
}

impl DiffError<'_> {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Selection(scopes) => write!(
                formatter,
                "快照 {} 与 {} 的比较选区无法配对",
                scopes[0].snapshot, scopes[1].snapshot
            ),
            Self::Configuration { mismatch, scopes } => write!(
                formatter,
                "快照 {} 与 {} 的配置不一致（{mismatch:?}）",
                scopes[0].snapshot, scopes[1].snapshot
            ),
            Self::Dependencies { scope } => write!(
                formatter,
                "快照 {} 的生成证据不属于所选逻辑模块树",
                scope.snapshot
            ),
            Self::Mapping(index) => write!(formatter, "第 {index} 条映射越界、重复或归属不明确"),
            Self::TextBase => write!(formatter, "编辑的旧原文对象不匹配"),
            Self::TextLimit { bytes, limit } => {
                write!(formatter, "重放结果为 {bytes} 字节，超过上限 {limit}")
            }
        }
    }
}

use crate::dependencies::{ExpansionEvidence, ReferenceKind};
use crate::module_tree::ModuleLimit;
use crate::outline::{ModuleForm, OutlineName, OutlineNodeKind, UseTreeForm};
use ra_ap_rustc_lexer::{tokenize, FrontmatterAllowed, TokenKind};
use std::collections::{BTreeMap, BTreeSet, VecDeque};
use unicode_normalization::{is_nfc, UnicodeNormalization};

type Tokens<'a> = Vec<&'a str>;

#[derive(Default)]
struct OutlineFields<'a> {
    signature: Tokens<'a>,
    visibility: Tokens<'a>,
    attributes: Vec<Tokens<'a>>,
    docs: Vec<&'a str>,
    initializer: Tokens<'a>,
    identity: Tokens<'a>,
}

struct OutlineRow<'a> {
    subject: ChangeSubject<'a>,
    fields: OutlineFields<'a>,
    name_key: Option<std::borrow::Cow<'a, str>>,
    role: &'static str,
    form: &'static str,
    parent: usize,
    children: Vec<usize>,
    // 大纲条目的下标只能由原视图对象解释。模块归属另由实际树核验。
    original: Option<(*const FileOutline, usize)>,
    module: Option<usize>,
    coverage: Option<UncertainReason>,
    issue: Option<UncertainReason>,
    ordered: bool,
}

impl<'a> OutlineRow<'a> {
    fn new(role: &'static str, span: Option<SourceSpan>, parent: usize) -> Self {
        Self {
            subject: empty_subject(role.to_owned(), span),
            fields: OutlineFields::default(),
            name_key: None,
            role,
            form: "",
            parent,
            children: Vec::new(),
            original: None,
            module: None,
            coverage: None,
            issue: None,
            ordered: false,
        }
    }

    fn subject(&self) -> ChangeSubject<'a> {
        let entry = &self.subject;
        ChangeSubject {
            kind: entry.kind.clone(),
            name: entry.name,
            span: entry.span,
            signature: entry.signature,
            visibility: entry.visibility,
            module_path: entry.module_path.clone(),
            generation_origin: entry.generation_origin,
            expansion_call: entry.expansion_call,
            path: entry.path,
            definition: entry.definition,
            attributes: entry.attributes.clone(),
            docs: entry.docs.clone(),
            initializer: entry.initializer,
            activity: entry.activity,
            resolution: entry.resolution,
            content: entry.content,
        }
    }
}

struct OutlineSide<'a> {
    side: DiffSide<'a>,
    rows: Vec<OutlineRow<'a>>,
    files: BTreeSet<(*const SourceText, Option<&'a VirtualPath>)>,
}

impl<'a> OutlineSide<'a> {
    fn new(input: &DiffInput<OutlineSelection<'a>>) -> Self {
        let mut context = None;
        let mut module = None;
        let span = match &input.view {
            OutlineSelection::File(file) => {
                file.source().span(0, file.source().text().len() as u32)
            }
            OutlineSelection::Subtree(node) => node.span(),
            OutlineSelection::Module(selection) => {
                context = Some(*selection.tree.context());
                module = Some(module_identity(*selection));
                None
            }
        };
        Self {
            side: DiffSide {
                snapshot: input.snapshot,
                span,
                files: Vec::new(),
                context,
                module,
            },
            rows: vec![OutlineRow::new("", span, 0)],
            files: BTreeSet::new(),
        }
    }

    fn scope(&self) -> DiffScope<'a> {
        DiffScope {
            snapshot: self.side.snapshot,
            span: self.side.span,
            module: self.side.module,
        }
    }

    fn push(&mut self, row: OutlineRow<'a>) -> usize {
        let index = self.rows.len();
        self.rows[row.parent].children.push(index);
        self.rows.push(row);
        index
    }

    fn file(&mut self, file: DiffFile<'a>) {
        if self.files.insert((file.source, file.path)) {
            self.side.files.push(file);
        }
    }
}

fn module_identity(selection: ModuleSelection<'_>) -> ModuleIdentity<'_> {
    let context = selection.tree.context();
    ModuleIdentity {
        target: selection.target,
        configuration: selection.configuration,
        crate_instance_id: context.crate_instance_id,
        target_triple: context.target_triple,
        compilation_mode: context.compilation_mode,
        edition: context.edition,
        path: selection.path,
        descendants: selection.descendants,
    }
}

fn check_selection<'a>(
    before: &OutlineSide<'a>,
    after: &OutlineSide<'a>,
    old_view: &OutlineSelection<'a>,
    new_view: &OutlineSelection<'a>,
    options: DiffOptions,
) -> Result<(), DiffError<'a>> {
    let scopes = || Box::new([before.scope(), after.scope()]);
    let (old, new) = match (old_view, new_view) {
        (OutlineSelection::Module(old), OutlineSelection::Module(new)) => (old, new),
        (OutlineSelection::Module(_), _) | (_, OutlineSelection::Module(_)) => {
            return Err(DiffError::Selection(scopes()));
        }
        _ => return Ok(()),
    };
    if old.descendants != new.descendants
        || old
            .path
            .iter()
            .map(|step| step.name)
            .ne(new.path.iter().map(|step| step.name))
        || old.path.iter().any(|step| step.name.is_empty())
        || [old, new]
            .iter()
            .any(|selection| selection.target.is_empty() || selection.configuration.is_empty())
    {
        return Err(DiffError::Selection(scopes()));
    }
    if !options.different_configuration {
        let old_context = old.tree.context();
        let new_context = new.tree.context();
        let mismatches = [
            (old.target != new.target, ConfigurationMismatch::Target),
            (
                old.configuration != new.configuration,
                ConfigurationMismatch::Request,
            ),
            (
                old_context.target_triple != new_context.target_triple,
                ConfigurationMismatch::Triple,
            ),
            (
                old_context.compilation_mode != new_context.compilation_mode,
                ConfigurationMismatch::Mode,
            ),
            (
                old_context.edition != new_context.edition,
                ConfigurationMismatch::Edition,
            ),
        ];
        if let Some((_, mismatch)) = mismatches.into_iter().find(|(differs, _)| *differs) {
            return Err(DiffError::Configuration {
                mismatch,
                scopes: scopes(),
            });
        }
    }
    for (selection, side) in [(old, before), (new, after)] {
        if selection
            .dependencies
            .is_some_and(|evidence| !evidence.is_for(selection.tree))
        {
            return Err(DiffError::Dependencies {
                scope: Box::new(side.scope()),
            });
        }
    }
    Ok(())
}

fn lex<'a, 'work>(
    text: &'a str,
    work: &'work mut WorkBudget,
) -> impl Iterator<Item = Result<(TokenKind, &'a str, u32, u32), ()>> + use<'a, 'work> {
    let mut start = 0_u32;
    let mut work = Some(work);
    tokenize(text, FrontmatterAllowed::No).map_while(move |token| {
        if !work.as_mut()?.take() {
            work = None;
            return Some(Err(()));
        }
        let end = start + token.len;
        let result = (token.kind, &text[start as usize..end as usize], start, end);
        start = end;
        Some(Ok(result))
    })
}

fn normalized<'a>(text: Option<&'a str>, work: &mut WorkBudget) -> Result<Tokens<'a>, ()> {
    let mut tokens = Vec::new();
    for token in lex(text.unwrap_or_default(), work) {
        let (kind, word, _, _) = token?;
        if !matches!(
            kind,
            TokenKind::Whitespace | TokenKind::LineComment { .. } | TokenKind::BlockComment { .. }
        ) {
            tokens.push(word);
        }
    }
    Ok(tokens)
}

fn normalized_name(name: &str) -> std::borrow::Cow<'_, str> {
    let name = name.strip_prefix("r#").unwrap_or(name);
    if is_nfc(name) {
        name.into()
    } else {
        name.nfc().collect::<String>().into()
    }
}

fn role(kind: &OutlineNodeKind<'_>) -> (&'static str, &'static str) {
    match kind {
        OutlineNodeKind::Module(form) => (
            "module",
            match form {
                ModuleForm::Inline => "inline",
                ModuleForm::OutOfLine => "out_of_line",
                ModuleForm::Incomplete => "incomplete",
            },
        ),
        OutlineNodeKind::Function => ("function", ""),
        OutlineNodeKind::Struct => ("struct", ""),
        OutlineNodeKind::Enum => ("enum", ""),
        OutlineNodeKind::Union => ("union", ""),
        OutlineNodeKind::Variant => ("variant", ""),
        OutlineNodeKind::Field => ("field", ""),
        OutlineNodeKind::Trait => ("trait", ""),
        OutlineNodeKind::TraitAlias => ("trait_alias", ""),
        OutlineNodeKind::Impl { .. } => ("impl", ""),
        OutlineNodeKind::TypeAlias => ("type_alias", ""),
        OutlineNodeKind::Const => ("const", ""),
        OutlineNodeKind::Static => ("static", ""),
        OutlineNodeKind::Use => ("use", ""),
        OutlineNodeKind::UseTree { form, .. } => (
            "use_tree",
            match form {
                UseTreeForm::Path => "path",
                UseTreeForm::Group => "group",
                UseTreeForm::Glob => "glob",
                UseTreeForm::Incomplete => "incomplete",
            },
        ),
        OutlineNodeKind::ExternCrate { .. } => ("extern_crate", ""),
        OutlineNodeKind::ExternBlock => ("extern_block", ""),
        OutlineNodeKind::MacroDefinition => ("macro_definition", ""),
        OutlineNodeKind::MacroCall { .. } => ("macro_call", ""),
        OutlineNodeKind::Block => ("block", ""),
    }
}

fn physical_row<'a>(
    node: &OutlineNode<'a>,
    parent: usize,
    options: DiffOptions,
    work: &mut WorkBudget,
) -> Result<OutlineRow<'a>, ()> {
    if !work.take() {
        return Err(());
    }
    let kind = node.kind();
    let (role, form) = role(&kind);
    let file = node.file();
    let source = file.source();
    let mut row = OutlineRow::new(role, node.span(), parent);
    row.form = form;
    row.original = node
        .index_in(file)
        .map(|index| (file as *const FileOutline, index));
    match node.name() {
        OutlineName::Named { text, .. } => {
            row.subject.name = Some(text);
            row.name_key = Some(normalized_name(text));
        }
        OutlineName::Missing => row.issue = Some(UncertainReason::SyntaxRecovery),
        OutlineName::Unnamed => {}
    }
    row.ordered = matches!(kind, OutlineNodeKind::Variant | OutlineNodeKind::Field);
    row.subject.visibility = node.visibility_span();
    row.subject.attributes.extend(node.attributes());
    row.subject.signature = node.signature_span().and_then(|span| source.slice(span));
    row.fields.visibility = normalized(
        row.subject.visibility.and_then(|span| source.slice(span)),
        work,
    )?;
    row.fields.signature = normalized(
        node.signature_span().and_then(|span| {
            let start = row
                .subject
                .visibility
                .filter(|vis| vis.start_byte() == span.start_byte())
                .map_or(span.start_byte(), |vis| vis.end_byte());
            source.slice(source.span(start, span.end_byte())?)
        }),
        work,
    )?;
    for &attribute in &row.subject.attributes {
        row.fields
            .attributes
            .push(normalized(source.slice(attribute), work)?);
    }
    if options.docs {
        if let (Some(span), Some(signature)) = (node.span(), node.signature_span()) {
            if let Some(prefix) = source
                .span(span.start_byte(), signature.start_byte())
                .and_then(|s| source.slice(s))
            {
                for item in lex(prefix, work) {
                    let (kind, word, start, end) = item?;
                    if matches!(
                        kind,
                        TokenKind::LineComment { doc_style: Some(_) }
                            | TokenKind::BlockComment {
                                doc_style: Some(_),
                                ..
                            }
                    ) {
                        if let Some(doc) =
                            source.span(span.start_byte() + start, span.start_byte() + end)
                        {
                            row.subject.docs.push(doc);
                            row.fields.docs.push(word);
                        }
                    }
                }
            }
        }
    }
    if options.initializers && matches!(kind, OutlineNodeKind::Const | OutlineNodeKind::Static) {
        row.subject.initializer = node.body_span();
        row.fields.initializer = normalized(
            row.subject.initializer.and_then(|span| source.slice(span)),
            work,
        )?;
    }
    row.fields.identity = match kind {
        OutlineNodeKind::Impl {
            trait_span,
            self_type_span,
            ..
        } => {
            let mut identity = normalized(trait_span.and_then(|span| source.slice(span)), work)?;
            identity.push(" for ");
            identity.extend(normalized(
                self_type_span.and_then(|span| source.slice(span)),
                work,
            )?);
            identity
        }
        OutlineNodeKind::UseTree { path_span, .. } | OutlineNodeKind::MacroCall { path_span } => {
            normalized(path_span.and_then(|span| source.slice(span)), work)?
        }
        OutlineNodeKind::ExternCrate {
            crate_name_span, ..
        } => normalized(crate_name_span.and_then(|span| source.slice(span)), work)?,
        _ => Vec::new(),
    };
    if matches!(form, "incomplete") {
        row.issue = Some(UncertainReason::SyntaxRecovery);
    }
    Ok(row)
}

#[derive(Clone, Copy)]
struct PhysicalSelection<'a> {
    file: &'a FileOutline,
    owner: Option<ModuleNode<'a>>,
    tree: Option<&'a ModuleTree<'a>>,
    path: Option<&'a VirtualPath>,
    content: Option<FileContentStatus<'a>>,
    bounds: Option<SourceSpan>,
}

fn collect_physical<'a>(
    side: &mut OutlineSide<'a>,
    selection: PhysicalSelection<'a>,
    nodes: impl Iterator<Item = OutlineNode<'a>>,
    parent: usize,
    options: DiffOptions,
    work: &mut WorkBudget,
) -> Result<(), ()> {
    let file = selection.file;
    side.file(DiffFile {
        source: file.source(),
        edition: file.key().edition,
        diagnostics: file.diagnostics(),
        content: selection.content,
        path: selection.path,
    });
    let mut indices = BTreeMap::new();
    let mut omitted_parents = BTreeSet::new();
    let module = selection
        .owner
        .and_then(|module| module.index_in(selection.tree?));
    for node in nodes {
        let original_parent = node.parent().and_then(|node| node.index_in(file));
        if selection.owner.is_some()
            && original_parent.is_some_and(|index| omitted_parents.contains(&index))
        {
            if !work.take() {
                return Err(());
            }
            omitted_parents.extend(node.index_in(file));
            continue;
        }
        let container = original_parent
            .and_then(|index| indices.get(&index).copied())
            .unwrap_or(parent);
        let mut row = physical_row(&node, container, options, work)?;
        row.module = module;
        row.subject.path = selection.path;
        row.subject.module_path = side.rows[parent].subject.module_path.clone();
        if let Some(index) = node.index_in(file) {
            indices.insert(index, side.rows.len());
            if selection.owner.is_some() && matches!(node.kind(), OutlineNodeKind::Module(_)) {
                omitted_parents.insert(index);
            }
        }
        side.push(row);
    }
    for diagnostic in file.diagnostics() {
        if !work.take() {
            return Err(());
        }
        let span = diagnostic.span();
        if let (Some(bounds), Some(span)) = (selection.bounds, span) {
            if span.end_byte() < bounds.start_byte() || span.start_byte() > bounds.end_byte() {
                continue;
            }
        }
        let row = span.and_then(|span| file.containing_node(span));
        let index = row
            .as_ref()
            .and_then(|node| node.index_in(file))
            .and_then(|index| indices.get(&index).copied());
        let Some(index) = index else {
            // 诊断落在另一内联模块的实体内，由该模块独立读取。
            if row
                .as_ref()
                .and_then(|node| node.index_in(file))
                .is_some_and(|index| omitted_parents.contains(&index))
            {
                continue;
            }
            side.rows[parent].coverage = Some(UncertainReason::SyntaxRecovery);
            continue;
        };
        let reason = Some(UncertainReason::SyntaxRecovery);
        side.rows[index].coverage = reason;
        side.rows[index].issue = reason;
        // 主体之外的错误可能使后续同级声明无法识别。
        let inside_body =
            row.and_then(|node| node.body_span())
                .zip(span)
                .is_some_and(|(body, error)| {
                    error.start_byte() > body.start_byte() && error.end_byte() < body.end_byte()
                });
        if !inside_body {
            let parent = side.rows[index].parent;
            side.rows[parent].coverage = reason;
        }
    }
    Ok(())
}

fn module_issue(module: ModuleNode<'_>) -> Option<UncertainReason> {
    if module.activity() == ModuleActivity::Pending {
        return Some(UncertainReason::Configuration);
    }
    if module.activity() == ModuleActivity::Inactive {
        return None;
    }
    if let Some(content) = module.content() {
        if !matches!(content.latest, FileContentStatus::Published { version }
            if content.published.is_some_and(|source| source.version() == version))
        {
            return Some(UncertainReason::Source);
        }
    }
    match module.resolution() {
        ModuleResolution::Resolved | ModuleResolution::Missing => None,
        ModuleResolution::WaitingForInventory => Some(UncertainReason::Inventory),
        ModuleResolution::WaitingForSource | ModuleResolution::SourceUnavailable => {
            Some(UncertainReason::Source)
        }
        ModuleResolution::IncompleteSyntax => Some(UncertainReason::SyntaxRecovery),
        ModuleResolution::DuplicateName | ModuleResolution::AmbiguousPath => {
            Some(UncertainReason::Ambiguous)
        }
        state => Some(UncertainReason::Module(state)),
    }
}

fn module_limit_at(tree: &ModuleTree<'_>, scope: Option<SourceSpan>) -> Option<UncertainReason> {
    let limit = tree.limit_reached()?;
    let at = match limit {
        ModuleLimit::Files { at } | ModuleLimit::Nodes { at } | ModuleLimit::Candidates { at } => {
            at
        }
    };
    if let (Some(at), Some(scope)) = (at, scope) {
        if at.version() != scope.version()
            || at.start_byte() < scope.start_byte()
            || at.end_byte() > scope.end_byte()
        {
            return None;
        }
    }
    Some(UncertainReason::Module(ModuleResolution::LimitReached))
}

fn selected_module<'a>(
    selection: ModuleSelection<'a>,
    work: &mut WorkBudget,
) -> Result<
    (
        Option<ModuleNode<'a>>,
        Option<UncertainReason>,
        Option<SourceSpan>,
    ),
    (),
> {
    let mut module = selection.tree.root();
    for step in selection.path {
        if let Some(reason) = module_issue(module) {
            return Ok((
                None,
                Some(reason),
                module.definition().map(|definition| definition.span),
            ));
        }
        let mut matched = None;
        for candidate in module.children() {
            if !work.take() {
                return Err(());
            }
            if candidate.name() == Some(step.name)
                && candidate.lexical_scope() == step.lexical_scope
            {
                if matched.is_some() {
                    return Ok((
                        None,
                        Some(UncertainReason::Ambiguous),
                        module.definition().map(|entry| entry.span),
                    ));
                }
                matched = Some(candidate);
            }
        }
        let Some(next) = matched else {
            let definition = module.definition();
            let scope = definition.as_ref().map(|entry| entry.span);
            let recovery = definition.and_then(|entry| {
                entry
                    .outline
                    .diagnostics()
                    .iter()
                    .any(|diag| {
                        diag.span().is_none_or(|span| {
                            span.start_byte() >= entry.span.start_byte()
                                && span.start_byte() <= entry.span.end_byte()
                        })
                    })
                    .then_some(UncertainReason::SyntaxRecovery)
            });
            return Ok((
                None,
                module_limit_at(selection.tree, scope).or(recovery),
                scope,
            ));
        };
        module = next;
    }
    Ok((Some(module), None, None))
}

fn module_path(mut module: ModuleNode<'_>) -> Vec<ModulePathStep<'_>> {
    let mut path = Vec::new();
    loop {
        let Some(parent) = module.parent() else { break };
        if let Some(name) = module.name() {
            path.push(ModulePathStep {
                name,
                lexical_scope: module.lexical_scope(),
            });
        }
        module = parent;
    }
    path.reverse();
    path
}

fn module_row<'a>(
    side: &mut OutlineSide<'a>,
    module: ModuleNode<'a>,
    parent: usize,
    options: DiffOptions,
    work: &mut WorkBudget,
) -> Result<OutlineRow<'a>, ()> {
    let mut row = if let Some(declaration) = module.declaration() {
        if let Some(parent) = module.parent() {
            if let Some(definition) = parent.definition() {
                side.file(DiffFile {
                    source: definition.outline.source(),
                    edition: definition.outline.key().edition,
                    diagnostics: definition.outline.diagnostics(),
                    content: parent.content().map(|content| content.latest),
                    path: Some(definition.path),
                });
            }
        }
        let mut row = physical_row(&declaration, parent, options, work)?;
        // 逻辑模块与原声明分别保留其身份。显式条目配对使用原声明。
        row.original = None;
        row
    } else {
        if !work.take() {
            return Err(());
        }
        OutlineRow::new(
            "logical_module",
            module.definition().map(|entry| entry.span),
            parent,
        )
    };
    row.role = "logical_module";
    row.subject.kind = row.role.to_owned();
    row.subject.name = module.name();
    row.name_key = row.subject.name.map(std::borrow::Cow::Borrowed);
    row.subject.module_path = Some(module_path(module));
    row.subject.activity = Some(module.activity());
    row.subject.resolution = Some(module.resolution());
    row.subject.content = module.content().map(|content| content.latest);
    row.issue = module_issue(module).or(row.issue);
    row.coverage = row.issue;
    if let Some(definition) = module.definition() {
        row.subject.path = Some(definition.path);
        row.subject.definition = Some(definition.span);
        side.file(DiffFile {
            source: definition.outline.source(),
            edition: definition.outline.key().edition,
            diagnostics: definition.outline.diagnostics(),
            content: row.subject.content,
            path: Some(definition.path),
        });
    } else {
        // 定义尚待发布时，保留已选用的登记路径。
        for candidate in module.candidates() {
            if !work.take() {
                return Err(());
            }
            if matches!(
                candidate.lookup,
                Some(crate::inventory::InventoryLookup::Listed(
                    crate::inventory::InventoryEntry::File { .. }
                ))
            ) && module.content().is_some()
            {
                row.subject.path = candidate.path;
                break;
            }
        }
    }
    Ok(row)
}

fn generated_row<'a>(
    side: &mut OutlineSide<'a>,
    entry: ExpansionEvidence<'a>,
    parent: usize,
    edition: RustEdition,
    work: &mut WorkBudget,
) -> Result<OutlineRow<'a>, ()> {
    let mut row = OutlineRow::new("expansion", Some(entry.generated_span), parent);
    row.subject.expansion_call = Some(entry.call.span());
    row.subject.definition = Some(entry.generated_span);
    row.subject.path = Some(entry.generated_path);
    row.subject.generation_origin = Some(entry.origin);
    row.subject.module_path = side.rows[parent].subject.module_path.clone();
    row.subject.signature = entry.generated_source.slice(entry.generated_span);
    row.fields.signature = normalized(row.subject.signature, work)?;
    row.form = match entry.fragment {
        crate::dependencies::ExpansionFragment::Items => "items",
        crate::dependencies::ExpansionFragment::Expression => "expression",
        crate::dependencies::ExpansionFragment::Other => "other",
    };
    side.file(DiffFile {
        source: entry.generated_source,
        edition,
        diagnostics: &[],
        content: Some(FileContentStatus::Published {
            version: entry.generated_span.version(),
        }),
        path: Some(entry.generated_path),
    });
    Ok(row)
}

fn collect_expansions<'a>(
    side: &mut OutlineSide<'a>,
    dependencies: &CrateDependencies<'a>,
    module: ModuleNode<'a>,
    parent: usize,
    edition: RustEdition,
    work: &mut WorkBudget,
) -> Result<(), ()> {
    if let Ok(references) = dependencies.references(module) {
        for entry in references {
            if !work.take() {
                return Err(());
            }
            let reference = entry.reference;
            let macro_call = matches!(reference.kind(), ReferenceKind::MacroCall(_));
            if !macro_call && reference.kind() != ReferenceKind::AttributePath {
                continue;
            }
            let expansion = dependencies.expansion(module, reference).ok().flatten();
            let mut row = if let Some(expansion) = expansion {
                generated_row(side, expansion, parent, edition, work)?
            } else if macro_call {
                let mut row = OutlineRow::new("expansion", None, parent);
                row.subject.expansion_call = Some(reference.span());
                row.subject.module_path = side.rows[parent].subject.module_path.clone();
                row.issue = Some(UncertainReason::Expansion);
                row
            } else {
                continue;
            };
            let source = reference.file().source();
            row.fields.identity.extend(
                reference
                    .path_parts()
                    .iter()
                    .filter_map(|span| source.slice(*span)),
            );
            row.subject.name = reference
                .path_parts()
                .last()
                .and_then(|&span| source.slice(span));
            row.name_key = row.subject.name.map(normalized_name);
            side.push(row);
        }
    }
    if module.parent().is_none() {
        for entry in dependencies.generated_files() {
            if !work.take() {
                return Err(());
            }
            let span = entry.source.span(0, entry.source.text().len() as u32);
            let mut row = OutlineRow::new("generated_file", span, parent);
            row.subject.definition = span;
            row.subject.path = Some(entry.path);
            row.subject.generation_origin = Some(entry.origin);
            row.subject.module_path = side.rows[parent].subject.module_path.clone();
            row.fields.identity.push(entry.path.relative());
            row.subject.signature = Some(entry.source.text());
            row.fields.signature = normalized(row.subject.signature, work)?;
            side.file(DiffFile {
                source: entry.source,
                edition,
                diagnostics: &[],
                content: Some(FileContentStatus::Published {
                    version: entry.source.version(),
                }),
                path: Some(entry.path),
            });
            side.push(row);
        }
    }
    Ok(())
}

fn collect_module<'a>(
    side: &mut OutlineSide<'a>,
    selection: ModuleSelection<'a>,
    options: DiffOptions,
    work: &mut WorkBudget,
) -> Result<(), ()> {
    let (module, reason, scope) = selected_module(selection, work)?;
    side.rows[0].coverage = reason;
    side.rows[0].subject.span = scope;
    let Some(root) = module else { return Ok(()) };
    let mut pending = vec![(root, 0)];
    while let Some((module, parent)) = pending.pop() {
        let row = module_row(side, module, parent, options, work)?;
        let can_inspect = row.issue.is_none()
            && module.activity() == ModuleActivity::Active
            && module.resolution() == ModuleResolution::Resolved;
        let index = side.push(row);
        if !can_inspect {
            continue;
        }
        if let Some(definition) = module.definition() {
            let file = definition.outline;
            let physical = PhysicalSelection {
                file,
                owner: Some(module),
                tree: Some(selection.tree),
                path: Some(definition.path),
                content: module.content().map(|content| content.latest),
                bounds: Some(definition.span),
            };
            match module
                .declaration()
                .filter(|node| matches!(node.kind(), OutlineNodeKind::Module(ModuleForm::Inline)))
            {
                Some(node) => {
                    collect_physical(side, physical, node.descendants(), index, options, work)?
                }
                None => collect_physical(side, physical, file.nodes(), index, options, work)?,
            }
            if selection.descendants {
                let at = module_limit_at(selection.tree, Some(definition.span));
                if side.rows[index].coverage.is_none() {
                    side.rows[index].coverage = at;
                }
            }
        }
        if let Some(dependencies) = selection.dependencies {
            collect_expansions(
                side,
                dependencies,
                module,
                index,
                selection.tree.context().edition,
                work,
            )?;
        }
        if selection.descendants {
            let start = pending.len();
            for child in module.children() {
                if !work.take() {
                    return Err(());
                }
                pending.push((child, index));
            }
            pending[start..].reverse();
        }
    }
    Ok(())
}

fn collect_outline<'a>(
    side: &mut OutlineSide<'a>,
    view: OutlineSelection<'a>,
    options: DiffOptions,
    work: &mut WorkBudget,
) -> Result<(), ()> {
    match view {
        OutlineSelection::Module(selection) => collect_module(side, selection, options, work),
        OutlineSelection::File(file) => {
            let selection = PhysicalSelection {
                file,
                owner: None,
                tree: None,
                path: None,
                content: None,
                bounds: None,
            };
            collect_physical(side, selection, file.nodes(), 0, options, work)
        }
        OutlineSelection::Subtree(node) => {
            let selection = PhysicalSelection {
                file: node.file(),
                owner: None,
                tree: None,
                path: None,
                content: None,
                bounds: node.span(),
            };
            let descendants = node.descendants();
            collect_physical(
                side,
                selection,
                std::iter::once(node).chain(descendants),
                0,
                options,
                work,
            )
        }
    }
}

struct OutlinePairs {
    before: Vec<Option<usize>>,
    after: Vec<Option<usize>>,
    pending: VecDeque<(usize, usize)>,
}

impl OutlinePairs {
    fn new(before: usize, after: usize) -> Self {
        let mut pairs = Self {
            before: vec![None; before],
            after: vec![None; after],
            pending: VecDeque::new(),
        };
        pairs.insert(0, 0);
        pairs
    }

    fn insert(&mut self, before: usize, after: usize) {
        self.before[before] = Some(after);
        self.after[after] = Some(before);
        self.pending.push_back((before, after));
    }
}

type OriginalNode = (*const FileOutline, usize);
type MappingIndex = BTreeMap<OriginalNode, Vec<(Option<usize>, usize)>>;

fn mapping_index(rows: &[OutlineRow<'_>]) -> MappingIndex {
    let mut index: MappingIndex = BTreeMap::new();
    for (position, row) in rows.iter().enumerate() {
        if let Some(original) = row.original {
            index
                .entry(original)
                .or_default()
                .push((row.module, position));
        }
    }
    index
}

fn mapped_node(
    index: &MappingIndex,
    node: &OutlineNode<'_>,
    module: Option<ModuleNode<'_>>,
    tree: Option<&ModuleTree<'_>>,
) -> Option<usize> {
    let file = node.file();
    let entries = index.get(&(file as *const FileOutline, node.index_in(file)?))?;
    let owner = match module {
        Some(module) => Some(module.index_in(tree?)?),
        None => None,
    };
    let mut matches = entries
        .iter()
        .filter(|(module, _)| owner.is_none() || *module == owner);
    let &(_, first) = matches.next()?;
    matches.next().is_none().then_some(first)
}

fn explicit_pairs<'a>(
    pairs: &mut OutlinePairs,
    before: &[OutlineRow<'a>],
    after: &[OutlineRow<'a>],
    mapping: &[OutlineMapping<'a>],
    trees: [Option<&ModuleTree<'_>>; 2],
    work: &mut WorkBudget,
) -> Result<bool, DiffError<'a>> {
    if mapping.is_empty() {
        return Ok(true);
    }
    let old_index = mapping_index(before);
    let new_index = mapping_index(after);
    for (position, mapping) in mapping.iter().enumerate() {
        if !work.take() {
            return Ok(false);
        }
        let Some(old) = mapped_node(&old_index, &mapping.before, mapping.before_module, trees[0])
        else {
            return Err(DiffError::Mapping(position));
        };
        let Some(new) = mapped_node(&new_index, &mapping.after, mapping.after_module, trees[1])
        else {
            return Err(DiffError::Mapping(position));
        };
        if pairs.before[old].is_some() || pairs.after[new].is_some() {
            return Err(DiffError::Mapping(position));
        }
        pairs.insert(old, new);
    }
    Ok(true)
}

struct Unmatched {
    before_scope: usize,
    after_scope: usize,
    before: Vec<usize>,
    after: Vec<usize>,
    ambiguous: bool,
}

fn match_children(
    pairs: &mut OutlinePairs,
    before: &[OutlineRow<'_>],
    after: &[OutlineRow<'_>],
) -> Vec<Unmatched> {
    type Key<'a> = (&'static str, Option<&'a str>, &'a [&'a str], bool);
    let mut unmatched = Vec::new();
    while let Some((old, new)) = pairs.pending.pop_front() {
        let mut groups: BTreeMap<Key<'_>, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
        for (rows, siblings, paired, is_after) in [
            (before, &before[old].children, &pairs.before, false),
            (after, &after[new].children, &pairs.after, true),
        ] {
            for &index in siblings {
                if paired[index].is_some() {
                    continue;
                }
                let row = &rows[index];
                let key = (
                    row.role,
                    row.name_key.as_deref(),
                    row.fields.identity.as_slice(),
                    row.subject
                        .module_path
                        .as_ref()
                        .and_then(|path| path.last())
                        .is_some_and(|step| {
                            row.role == "logical_module" && step.lexical_scope.is_some()
                        }),
                );
                let (names_before, names_after) = groups.entry(key).or_default();
                if is_after {
                    names_after.push(index);
                } else {
                    names_before.push(index);
                }
            }
        }

        for ((role, name, _, _), (mut old_items, mut new_items)) in groups {
            if (old_items.len() == 1 && new_items.len() == 1) || (role == "field" && name.is_none())
            {
                for (&a, &b) in old_items.iter().zip(&new_items) {
                    pairs.insert(a, b);
                }
            } else if !old_items.is_empty() && !new_items.is_empty() {
                unique_signatures(pairs, before, after, &old_items, &new_items);
            }
            old_items.retain(|&idx| pairs.before[idx].is_none());
            new_items.retain(|&idx| pairs.after[idx].is_none());
            let ambiguous = !old_items.is_empty() && !new_items.is_empty();
            if ambiguous || !old_items.is_empty() || !new_items.is_empty() {
                unmatched.push(Unmatched {
                    before_scope: old,
                    after_scope: new,
                    before: old_items,
                    after: new_items,
                    ambiguous,
                });
            }
        }
    }
    unmatched
}

fn unique_signatures(
    pairs: &mut OutlinePairs,
    before: &[OutlineRow<'_>],
    after: &[OutlineRow<'_>],
    old_items: &[usize],
    new_items: &[usize],
) {
    type Signature<'a> = (&'static str, &'a [&'a str], &'a [&'a str], &'a [Tokens<'a>]);
    let mut signatures: BTreeMap<Signature<'_>, (Vec<usize>, Vec<usize>)> = BTreeMap::new();
    for (rows, indices, is_after) in [(before, old_items, false), (after, new_items, true)] {
        for &idx in indices {
            let row = &rows[idx];
            let key = (
                row.form,
                &*row.fields.signature,
                &*row.fields.visibility,
                &*row.fields.attributes,
            );
            let (old, new) = signatures.entry(key).or_default();
            if is_after {
                new.push(idx)
            } else {
                old.push(idx)
            }
        }
    }
    let mut leftovers = [0, 0];
    let mut remaining = [0, 0];
    for (_, (old, new)) in signatures {
        if let ([old], [new]) = (old.as_slice(), new.as_slice()) {
            pairs.insert(*old, *new);
        } else {
            for (side, indices) in [old, new].into_iter().enumerate() {
                leftovers[side] += indices.len();
                if let [only] = indices.as_slice() {
                    remaining[side] = *only;
                }
            }
        }
    }
    // 两端都曾有多个候选时，余下的声明也需要确证。
    if leftovers == [1, 1] && old_items.len() == new_items.len() {
        pairs.insert(remaining[0], remaining[1]);
    }
}

fn paired_ranks(
    rows: &[OutlineRow<'_>],
    other: &[OutlineRow<'_>],
    pair: &[Option<usize>],
) -> Vec<usize> {
    let mut ranks = vec![0; rows.len()];
    for (parent, container) in rows.iter().enumerate() {
        let Some(other_parent) = pair[parent] else {
            continue;
        };
        let mut rank = 0;
        for &child in &container.children {
            if pair[child].is_some_and(|index| other[index].parent == other_parent) {
                ranks[child] = rank;
                rank += 1;
            }
        }
    }
    ranks
}

fn changed_fields(old: &OutlineRow<'_>, new: &OutlineRow<'_>, moved: bool) -> Vec<ChangeField> {
    let a = &old.subject;
    let b = &new.subject;
    let old_fields = &old.fields;
    let new_fields = &new.fields;
    let origin = a.path != b.path
        || a.generation_origin != b.generation_origin
        || (old.role == "logical_module" && old.form != new.form)
        || (old.role == "logical_module" && a.definition.is_some() != b.definition.is_some());
    let fields = [
        (
            old.role != new.role || (old.form != new.form && old.role != "logical_module"),
            ChangeField::Kind,
        ),
        (old.name_key != new.name_key, ChangeField::Name),
        (
            old_fields.signature != new_fields.signature,
            ChangeField::Signature,
        ),
        (
            old_fields.visibility != new_fields.visibility,
            ChangeField::Visibility,
        ),
        (
            old_fields.attributes != new_fields.attributes,
            ChangeField::Attributes,
        ),
        (old_fields.docs != new_fields.docs, ChangeField::Docs),
        (
            old_fields.initializer != new_fields.initializer,
            ChangeField::Initializer,
        ),
        (moved, ChangeField::Order),
        (origin, ChangeField::Origin),
        (
            a.activity != b.activity
                || a.resolution != b.resolution
                || old.coverage != new.coverage,
            ChangeField::Resolution,
        ),
    ];
    fields
        .into_iter()
        .filter_map(|(change, field)| change.then_some(field))
        .collect()
}

fn pending_change<'a>(
    before: Option<ChangeSubject<'a>>,
    after: Option<ChangeSubject<'a>>,
    fields: Vec<ChangeField>,
    reason: UncertainReason,
    before_scope: Option<SourceSpan>,
    after_scope: Option<SourceSpan>,
) -> Change<'a> {
    Change {
        kind: ChangeKind::Uncertain,
        before,
        after,
        fields,
        uncertainty: Some(UncertainChange {
            reason,
            before_scope,
            after_scope,
            before_candidates: Vec::new(),
            after_candidates: Vec::new(),
        }),
    }
}

fn publish_pairs<'a>(
    result: &mut Compared<'a>,
    before: &[OutlineRow<'a>],
    after: &[OutlineRow<'a>],
    pairs: &OutlinePairs,
    unmatched: Vec<Unmatched>,
    options: DiffOptions,
) {
    let limit = options.changes;
    let ranks_before = paired_ranks(before, after, &pairs.before);
    let ranks_after = paired_ranks(after, before, &pairs.after);
    let mut unmatched = unmatched.into_iter().collect::<VecDeque<_>>();
    // 配对容器具有稳定顺序。先按旧端声明顺序交出两端都能读取的变化。
    for (old, next) in pairs.before.iter().enumerate() {
        let Some(new) = *next else { continue };
        let a = &before[old];
        let b = &after[new];
        if old == 0 {
            continue;
        }
        let order = pairs.before[a.parent] != Some(b.parent)
            || ((options.order || a.ordered || b.ordered) && ranks_before[old] != ranks_after[new]);
        let fields = changed_fields(a, b, order);
        let old_scope = before[a.parent].subject.span;
        let new_scope = after[b.parent].subject.span;
        let change = if let Some(reason) = a.issue.or(b.issue) {
            if reason == UncertainReason::SyntaxRecovery
                && a.fields.signature == b.fields.signature
                && fields.is_empty()
                && a.coverage.is_none()
                && b.coverage.is_none()
            {
                continue;
            }
            pending_change(
                Some(a.subject()),
                Some(b.subject()),
                fields,
                reason,
                old_scope,
                new_scope,
            )
        } else {
            if fields.is_empty() {
                continue;
            }
            let kind = if order {
                ChangeKind::Moved
            } else if fields.contains(&ChangeField::Name) {
                ChangeKind::Renamed
            } else {
                ChangeKind::Changed
            };
            Change {
                kind,
                before: Some(a.subject()),
                after: Some(b.subject()),
                fields,
                uncertainty: None,
            }
        };
        if !save_change(result, limit, change) {
            return;
        }
    }
    while let Some(group) = unmatched.pop_front() {
        let a = &before[group.before_scope];
        let b = &after[group.after_scope];
        if group.ambiguous {
            let mut change = pending_change(
                None,
                None,
                Vec::new(),
                UncertainReason::Ambiguous,
                a.subject.span,
                b.subject.span,
            );
            let uncertainty = change.uncertainty.as_mut().expect("已构造待定组");
            uncertainty
                .before_candidates
                .extend(group.before.into_iter().map(|idx| before[idx].subject()));
            uncertainty
                .after_candidates
                .extend(group.after.into_iter().map(|idx| after[idx].subject()));
            if !save_change(result, limit, change) {
                return;
            }
            continue;
        }
        for (rows, candidates, other, is_after) in [
            (before, group.before, b, false),
            (after, group.after, a, true),
        ] {
            for idx in candidates {
                let row = &rows[idx];
                let (old, new) = if is_after {
                    (None, Some(row.subject()))
                } else {
                    (Some(row.subject()), None)
                };
                let reason = row.issue.or(other.coverage).or_else(|| match row.role {
                    "expansion" | "generated_file" => Some(UncertainReason::Expansion),
                    _ => None,
                });
                let change = if let Some(reason) = reason {
                    pending_change(old, new, Vec::new(), reason, a.subject.span, b.subject.span)
                } else {
                    Change {
                        kind: if is_after {
                            ChangeKind::Added
                        } else {
                            ChangeKind::Removed
                        },
                        before: old,
                        after: new,
                        fields: Vec::new(),
                        uncertainty: None,
                    }
                };
                if !save_change(result, limit, change) {
                    return;
                }
            }
        }
    }
    // 部分区域即使未产生候选也必须保留部分完成状态。
    let unreported = before.iter().chain(after).any(|row| row.coverage.is_some());
    if unreported && result.status == DiffStatus::Complete {
        result.status = DiffStatus::Partial;
        if let Some(reason) = before[0].coverage.or(after[0].coverage) {
            save_change(
                result,
                limit,
                pending_change(
                    None,
                    None,
                    Vec::new(),
                    reason,
                    before[0].subject.span,
                    after[0].subject.span,
                ),
            );
        }
    }
}

fn selection_tree<'a>(selection: &OutlineSelection<'a>) -> Option<&'a ModuleTree<'a>> {
    match selection {
        OutlineSelection::Module(selection) => Some(selection.tree),
        _ => None,
    }
}

impl<'a> OutlineDiff<'a> {
    fn compare_inner(
        before: DiffInput<OutlineSelection<'a>>,
        after: DiffInput<OutlineSelection<'a>>,
        options: DiffOptions,
        mapping: &[OutlineMapping<'a>],
    ) -> Result<Self, DiffError<'a>> {
        let mut old = OutlineSide::new(&before);
        let mut new = OutlineSide::new(&after);
        check_selection(&old, &new, &before.view, &after.view, options)?;
        let trees = [selection_tree(&before.view), selection_tree(&after.view)];
        let mut work = WorkBudget {
            remaining: options.elements,
        };
        let old_complete = collect_outline(&mut old, before.view, options, &mut work).is_ok();
        let new_complete = collect_outline(&mut new, after.view, options, &mut work).is_ok();
        let mut result = Compared {
            before: old.side,
            after: new.side,
            changes: Vec::new(),
            status: DiffStatus::Complete,
        };
        if !old_complete || !new_complete {
            result.status = DiffStatus::Limited(DiffLimit::Elements);
            return Ok(Self { result });
        }
        let mut pairs = OutlinePairs::new(old.rows.len(), new.rows.len());
        if !explicit_pairs(&mut pairs, &old.rows, &new.rows, mapping, trees, &mut work)? {
            result.status = DiffStatus::Limited(DiffLimit::Elements);
            return Ok(Self { result });
        }
        let unmatched = match_children(&mut pairs, &old.rows, &new.rows);
        publish_pairs(
            &mut result,
            &old.rows,
            &new.rows,
            &pairs,
            unmatched,
            options,
        );
        Ok(Self { result })
    }
}
