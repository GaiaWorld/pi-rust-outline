use std::collections::{btree_map::Entry, BTreeSet};

use ra_ap_syntax::{
    ast::{self, HasArgList, HasName, HasVisibility},
    AstNode, Edition, SourceFile, SyntaxKind, SyntaxNode, TextRange, WalkEvent, T,
};

use crate::module_tree::{ModuleActivity, ModuleDefinition, ModuleResolution};
use crate::outline::{ModuleForm, OutlineNodeKind};
use crate::syntax::RustEdition;

#[derive(Clone, Copy, Default)]
struct ReferenceScope {
    inline: Option<(u32, u32)>,
    block: Option<SourceSpan>,
    recovered: bool,
}

struct PathParts {
    spans: Vec<SourceSpan>,
    head: Option<SourceSpan>,
    alias: Option<SourceSpan>,
    incomplete: bool,
}

impl FileReferences {
    fn from_syntax_inner(parsed: &ParsedFile) -> Self {
        let (source, tree) = parsed.shared_input();
        collect_references(source, parsed.key(), tree.syntax(), None)
    }

    fn from_outline_inner(outline: &FileOutline) -> Self {
        Self::from_syntax(&outline.parse_syntax())
    }

    fn from_fragment_inner(
        source: Arc<SourceText>,
        span: SourceSpan,
        edition: RustEdition,
        fragment: ExpansionFragment,
    ) -> Option<Self> {
        let text = source.slice(span)?;
        let parser_edition = match edition {
            RustEdition::Rust2015 => Edition::Edition2015,
            RustEdition::Rust2018 => Edition::Edition2018,
            RustEdition::Rust2021 => Edition::Edition2021,
            RustEdition::Rust2024 => Edition::Edition2024,
        };
        let root = match fragment {
            ExpansionFragment::Items => SourceFile::parse(text, parser_edition).syntax_node(),
            ExpansionFragment::Expression => ast::Expr::parse(text, parser_edition).syntax_node(),
            ExpansionFragment::Other => return None,
        };
        let key = ParseKey {
            version: source.version(),
            edition,
        };
        Some(collect_references(
            source,
            key,
            &root,
            Some((span, fragment)),
        ))
    }

    fn references_inner(&self) -> impl Iterator<Item = SourceReference<'_>> + '_ {
        (0..self.records.len()).map(|index| SourceReference { file: self, index })
    }

    fn in_syntax_inner(
        &self,
        element: &SyntaxElement<'_>,
    ) -> Option<impl Iterator<Item = SourceReference<'_>> + '_> {
        let parsed = element.parsed();
        if !self.matches_file(parsed.key(), parsed.source()) {
            return None;
        }
        let span = element.span()?;
        let indexes = if element.is_token() {
            0..0
        } else {
            self.indexes_in(span)
        };
        Some(self.references_at(indexes, span))
    }

    fn in_outline_inner(
        &self,
        node: &OutlineNode<'_>,
    ) -> Option<impl Iterator<Item = SourceReference<'_>> + '_> {
        let file = node.file();
        if !self.matches_file(file.key(), file.source()) {
            return None;
        }
        let span = node.span()?;
        Some(self.references_at(self.indexes_in(span), span))
    }

    fn matches_file(&self, key: ParseKey, source: &SourceText) -> bool {
        self.fragment.is_none() && self.key == key && std::ptr::eq(self.source.as_ref(), source)
    }

    fn indexes_in(&self, span: SourceSpan) -> std::ops::Range<usize> {
        let start = self
            .records
            .partition_point(|record| record.location.span.start_byte() < span.start_byte());
        let end = self
            .records
            .partition_point(|record| record.location.span.start_byte() < span.end_byte());
        start..end
    }

    fn references_at(
        &self,
        indexes: std::ops::Range<usize>,
        span: SourceSpan,
    ) -> impl Iterator<Item = SourceReference<'_>> + '_ {
        indexes.filter_map(move |index| {
            let reference = SourceReference { file: self, index };
            contains_span(span, reference.span()).then_some(reference)
        })
    }
}

fn collect_references(
    source: Arc<SourceText>,
    key: ParseKey,
    root: &SyntaxNode,
    fragment: Option<(SourceSpan, ExpansionFragment)>,
) -> FileReferences {
    let base = fragment.map_or(0, |(span, _)| span.start_byte());
    let mut scopes = Vec::<ReferenceScope>::new();
    let mut collected = Vec::new();
    for event in root.preorder() {
        let node = match event {
            WalkEvent::Enter(node) => node,
            WalkEvent::Leave(_) => {
                scopes.pop();
                continue;
            }
        };
        let mut scope = scopes.last().copied().unwrap_or_default();
        match node.kind() {
            SyntaxKind::ERROR => scope.recovered = true,
            SyntaxKind::USE_TREE_LIST => scope.recovered |= !complete_use_group(&node),
            SyntaxKind::ATTR => {
                scope.recovered |=
                    ast::Attr::cast(node.clone()).is_none_or(|attr| attr.r_brack_token().is_none());
            }
            SyntaxKind::CFG_ATTR_META => scope.recovered |= !complete_cfg_attr(&node),
            SyntaxKind::BLOCK_EXPR => scope.block = span_at(&source, base, node.text_range()),
            SyntaxKind::ITEM_LIST
                if node
                    .parent()
                    .is_some_and(|parent| parent.kind() == SyntaxKind::MODULE) =>
            {
                scope.inline = span_at(&source, base, node.text_range()).map(span_pair);
            }
            _ => {}
        }
        let depth = scopes.len();
        scopes.push(scope);
        let Some((kind, path)) = reference_parts(&source, base, &node) else {
            continue;
        };
        let Some(span) = span_at(&source, base, node.text_range()) else {
            continue;
        };
        if span.start_byte() == span.end_byte() {
            continue;
        }
        let record = ReferenceRecord {
            location: SyntaxLocation {
                span,
                depth,
                kind: node.kind(),
            },
            kind,
            parts: path.spans,
            head: path.head,
            alias: path.alias,
            lexical_block: scope.block,
            recovered: scope.recovered
                || path.incomplete
                || node
                    .children()
                    .any(|child| child.kind() == SyntaxKind::ERROR),
        };
        collected.push((record, scope.inline));
    }

    collected.sort_by_key(|(record, _)| record.location.key());
    let mut file = FileReferences {
        source,
        key,
        fragment,
        records: Vec::with_capacity(collected.len()),
        scopes: BTreeMap::new(),
    };
    for (record, scope) in collected {
        file.scopes
            .entry(scope)
            .or_default()
            .push(file.records.len());
        file.records.push(record);
    }
    file
}

fn reference_parts(
    source: &SourceText,
    base: u32,
    node: &SyntaxNode,
) -> Option<(ReferenceKind, PathParts)> {
    let parts = match node.kind() {
        SyntaxKind::USE_TREE => {
            return use_reference(source, base, ast::UseTree::cast(node.clone())?)
        }
        SyntaxKind::EXTERN_CRATE => {
            let declaration = ast::ExternCrate::cast(node.clone())?;
            let head = declaration
                .name_ref()
                .and_then(|name| span_at(source, base, name.syntax().text_range()));
            let mut path = name_parts(head);
            let rename = declaration.rename();
            path.alias = alias_span(source, base, rename.clone());
            path.incomplete |= rename.is_some() && path.alias.is_none();
            path.incomplete |= declaration.semicolon_token().is_none();
            (ReferenceKind::ExternCrate, path)
        }
        SyntaxKind::PATH => {
            let parent = node.parent()?;
            let kind = match parent.kind() {
                SyntaxKind::PATH_TYPE => ReferenceKind::TypePath,
                SyntaxKind::PATH_EXPR
                | SyntaxKind::PATH_PAT
                | SyntaxKind::RECORD_EXPR
                | SyntaxKind::RECORD_PAT
                | SyntaxKind::TUPLE_STRUCT_PAT => ReferenceKind::ValuePath,
                _ => return None,
            };
            (
                kind,
                single_path(source, base, ast::Path::cast(node.clone())),
            )
        }
        SyntaxKind::ATTR => {
            let attr = ast::Attr::cast(node.clone())?;
            let mut path = single_path(source, base, Some(attr.path()?));
            path.incomplete |= !complete_attribute_payload(attr.syntax());
            (ReferenceKind::AttributePath, path)
        }
        SyntaxKind::PATH_META
        | SyntaxKind::KEY_VALUE_META
        | SyntaxKind::TOKEN_TREE_META
        | SyntaxKind::UNSAFE_META => {
            let parent = node.parent()?;
            // 条件属性内已有独立语法角色的条目可以定位。普通属性用整个 ATTR 作锚。
            if !matches!(parent.kind(), SyntaxKind::CFG_ATTR_META) {
                return None;
            }
            let meta = ast::Meta::cast(node.clone())?;
            let mut path = single_path(source, base, Some(meta.path()?));
            path.incomplete |= !complete_attribute_payload(node);
            (ReferenceKind::AttributePath, path)
        }
        SyntaxKind::MACRO_CALL => {
            let call = ast::MacroCall::cast(node.clone())?;
            let fragment = match node.parent().map(|node| node.kind()) {
                Some(SyntaxKind::MACRO_EXPR | SyntaxKind::EXPR_STMT | SyntaxKind::STMT_LIST) => {
                    ExpansionFragment::Expression
                }
                Some(
                    SyntaxKind::SOURCE_FILE
                    | SyntaxKind::ITEM_LIST
                    | SyntaxKind::ASSOC_ITEM_LIST
                    | SyntaxKind::EXTERN_ITEM_LIST
                    | SyntaxKind::MACRO_ITEMS,
                ) => ExpansionFragment::Items,
                _ => ExpansionFragment::Other,
            };
            let mut path = single_path(source, base, call.path());
            path.incomplete |= call.token_tree().is_none_or(|tree| {
                !token_trees_complete(tree.syntax())
                    || (fragment == ExpansionFragment::Items
                        && tree.l_curly_token().is_none()
                        && call.semicolon_token().is_none())
            });
            (ReferenceKind::MacroCall(fragment), path)
        }
        SyntaxKind::METHOD_CALL_EXPR => {
            let call = ast::MethodCallExpr::cast(node.clone())?;
            let head = call
                .name_ref()
                .and_then(|name| span_at(source, base, name.syntax().text_range()));
            let mut path = name_parts(head);
            path.incomplete |= call
                .arg_list()
                .is_none_or(|list| list.r_paren_token().is_none());
            (ReferenceKind::MethodCall, path)
        }
        _ => return None,
    };
    Some(parts)
}

fn use_reference(
    source: &SourceText,
    base: u32,
    leaf: ast::UseTree,
) -> Option<(ReferenceKind, PathParts)> {
    if leaf.use_tree_list().is_some() {
        return None;
    }
    let mut ancestors = Vec::new();
    let mut reexport = false;
    let mut missing_terminator = true;
    for parent in leaf.syntax().ancestors() {
        if let Some(tree) = ast::UseTree::cast(parent.clone()) {
            ancestors.push(tree);
        } else if let Some(statement) = ast::Use::cast(parent) {
            reexport = statement.visibility().is_some();
            missing_terminator = statement.semicolon_token().is_none();
            break;
        }
    }

    let star = leaf.star_token();
    let mut spans = Vec::new();
    let mut head = None;
    let mut first_path = true;
    let mut complete = !missing_terminator;
    for tree in ancestors.into_iter().rev() {
        if let Some(path) = tree.path() {
            if first_path {
                head = path_head(source, base, path.clone());
                first_path = false;
            }
            complete &= path_complete(path.clone());
            spans.extend(span_at(source, base, path.syntax().text_range()));
        } else if let Some(absolute) = tree.coloncolon_token() {
            spans.extend(span_at(source, base, absolute.text_range()));
        }
        complete &= !tree
            .syntax()
            .children()
            .any(|child| child.kind() == SyntaxKind::ERROR);
    }
    if let Some(token) = &star {
        spans.extend(span_at(source, base, token.text_range()));
    }
    complete &= leaf.path().is_some() || star.is_some();
    let rename = leaf.rename();
    let alias = alias_span(source, base, rename.clone());
    complete &= rename.is_none() || alias.is_some();
    Some((
        ReferenceKind::Use {
            reexport,
            glob: star.is_some(),
        },
        PathParts {
            spans,
            head,
            alias,
            incomplete: !complete,
        },
    ))
}

// 两个相邻分支之间须有实际分隔符。各分支内部的恢复状态仍独立判断。
fn complete_use_group(node: &SyntaxNode) -> bool {
    let Some(list) = ast::UseTreeList::cast(node.clone()) else {
        return false;
    };
    if list.r_curly_token().is_none() {
        return false;
    }
    let mut needs_comma = false;
    for element in node.children_with_tokens() {
        match element.kind() {
            SyntaxKind::USE_TREE if needs_comma => return false,
            SyntaxKind::USE_TREE => needs_comma = true,
            T![,] => needs_comma = false,
            _ => {}
        }
    }
    true
}

fn token_trees_complete(node: &SyntaxNode) -> bool {
    node.descendants().all(|node| {
        if let Some(tree) = ast::TokenTree::cast(node.clone()) {
            (tree.l_paren_token().is_some() && tree.r_paren_token().is_some())
                || (tree.l_brack_token().is_some() && tree.r_brack_token().is_some())
                || (tree.l_curly_token().is_some() && tree.r_curly_token().is_some())
        } else {
            node.kind() != SyntaxKind::ERROR
        }
    })
}

fn complete_cfg_attr(node: &SyntaxNode) -> bool {
    let Some(attribute) = ast::CfgAttrMeta::cast(node.clone()) else {
        return false;
    };
    let Some(predicate) = attribute.cfg_predicate() else {
        return false;
    };
    if attribute.r_paren_token().is_none() || !token_trees_complete(predicate.syntax()) {
        return false;
    }
    // 条件之后必须有逗号。后续属性之间的逗号不能替代该分隔符。
    let end = predicate.syntax().text_range().end();
    node.children_with_tokens()
        .find(|child| child.text_range().start() >= end && !child.kind().is_trivia())
        .is_some_and(|child| child.kind() == T![,])
}

fn complete_attribute_payload(node: &SyntaxNode) -> bool {
    token_trees_complete(node)
        && node.descendants().all(|node| match node.kind() {
            SyntaxKind::KEY_VALUE_META => {
                ast::KeyValueMeta::cast(node).is_some_and(|meta| meta.expr().is_some())
            }
            SyntaxKind::UNSAFE_META => {
                ast::UnsafeMeta::cast(node).is_some_and(|meta| meta.r_paren_token().is_some())
            }
            _ => true,
        })
}

fn single_path(source: &SourceText, base: u32, path: Option<ast::Path>) -> PathParts {
    let Some(path) = path else {
        return name_parts(None);
    };
    PathParts {
        spans: span_at(source, base, path.syntax().text_range())
            .into_iter()
            .collect(),
        head: path_head(source, base, path.clone()),
        alias: None,
        incomplete: !path_complete(path),
    }
}

fn name_parts(head: Option<SourceSpan>) -> PathParts {
    PathParts {
        spans: head.into_iter().collect(),
        head,
        alias: None,
        incomplete: head.is_none(),
    }
}

fn alias_span(source: &SourceText, base: u32, rename: Option<ast::Rename>) -> Option<SourceSpan> {
    let rename = rename?;
    if let Some(name) = rename.name() {
        span_at(source, base, name.syntax().text_range())
    } else {
        span_at(source, base, rename.underscore_token()?.text_range())
    }
}

fn path_head(source: &SourceText, base: u32, mut path: ast::Path) -> Option<SourceSpan> {
    while let Some(qualifier) = path.qualifier() {
        path = qualifier;
    }
    span_at(
        source,
        base,
        path.segment()?.name_ref()?.syntax().text_range(),
    )
}

fn path_complete(mut path: ast::Path) -> bool {
    loop {
        let Some(segment) = path.segment() else {
            return false;
        };
        let qualifier = path.qualifier();
        let has_name = segment.name_ref().is_some();
        let anchor = qualifier.is_none()
            && segment
                .type_anchor()
                .is_some_and(|anchor| anchor_complete(anchor.syntax()));
        if !(has_name || anchor)
            || path
                .syntax()
                .children()
                .any(|node| node.kind() == SyntaxKind::ERROR)
        {
            return false;
        }
        let Some(next) = qualifier else { return true };
        path = next;
    }
}

fn anchor_complete(node: &SyntaxNode) -> bool {
    node.descendants().all(|node| match node.kind() {
        SyntaxKind::ERROR => false,
        SyntaxKind::PATH => ast::Path::cast(node).is_some_and(|path| path.segment().is_some()),
        SyntaxKind::TYPE_ANCHOR => ast::TypeAnchor::cast(node).is_some_and(|anchor| {
            anchor.self_ty().is_some()
                && anchor.r_angle_token().is_some()
                && (anchor.as_token().is_none() || anchor.trait_().is_some())
        }),
        _ => true,
    })
}

fn span_at(source: &SourceText, base: u32, range: TextRange) -> Option<SourceSpan> {
    source.span(
        base.checked_add(range.start().into())?,
        base.checked_add(range.end().into())?,
    )
}

fn span_pair(span: SourceSpan) -> (u32, u32) {
    (span.start_byte(), span.end_byte())
}

fn contains_span(outer: SourceSpan, inner: SourceSpan) -> bool {
    outer.version() == inner.version()
        && outer.start_byte() <= inner.start_byte()
        && outer.end_byte() >= inner.end_byte()
}

impl<'a> SourceReference<'a> {
    fn kind_inner(&self) -> ReferenceKind {
        self.file.records[self.index].kind
    }

    fn span_inner(&self) -> SourceSpan {
        self.file.records[self.index].location.span
    }

    fn path_parts_inner(&self) -> &'a [SourceSpan] {
        &self.file.records[self.index].parts
    }

    fn head_inner(&self) -> Option<SourceSpan> {
        self.file.records[self.index].head
    }

    fn alias_inner(&self) -> Option<SourceSpan> {
        self.file.records[self.index].alias
    }

    fn lexical_block_inner(&self) -> Option<SourceSpan> {
        self.file.records[self.index].lexical_block
    }

    fn recovered_inner(&self) -> bool {
        self.file.records[self.index].recovered
    }

    fn syntax_inner<'parsed>(&self, parsed: &'parsed ParsedFile) -> Option<SyntaxElement<'parsed>> {
        if !self.file.matches_file(parsed.key(), parsed.source()) {
            return None;
        }
        let location = self.file.records[self.index].location;
        parsed.node_at(location.span, location.depth, location.kind)
    }
}

impl<'a> CrateDependencies<'a> {
    fn capture_inner(
        tree: &'a ModuleTree<'a>,
        declarations: &'a [CargoDependency<'a>],
        files: impl IntoIterator<Item = &'a FileReferences>,
        facts: DependencyFacts<'a, '_>,
    ) -> Result<Self, DependencyError> {
        for (index, declaration) in declarations.iter().enumerate() {
            if declaration.package.is_empty()
                || declaration.alias.is_empty()
                || declaration.package_id.is_some_and(str::is_empty)
            {
                return Err(DependencyError::Declaration(index));
            }
        }
        let mut result = Self {
            tree,
            declarations,
            files: BTreeMap::new(),
            bindings: BTreeMap::new(),
            external: BTreeMap::new(),
            expansions: BTreeMap::new(),
            coverage: BTreeMap::new(),
            generated_files: BTreeMap::new(),
        };
        for file in files {
            let id = file.key.version.file_id;
            let Some((_, published)) = tree.published_source(id) else {
                return Err(DependencyError::FileSource(id));
            };
            let key = ParseKey {
                version: published.version(),
                edition: tree.context().edition,
            };
            if !file.matches_file(key, published) {
                return Err(DependencyError::FileSource(id));
            }
            if result.files.insert(id, file).is_some() {
                return Err(DependencyError::DuplicateFile(id));
            }
        }
        for (index, &generated) in facts.generated_files.iter().enumerate() {
            if generated.origin.is_empty()
                || !result.is_generated_source(generated.path, generated.source)
            {
                return Err(DependencyError::GeneratedFile(index));
            }
            result
                .generated_files
                .entry(generated.source.version().file_id)
                .or_insert(generated);
        }
        for (index, &expansion) in facts.expansions.iter().enumerate() {
            let (module, call_index) = result
                .call_key(expansion.module, expansion.call)
                .map_err(|_| DependencyError::Expansion(index))?;
            let kind_matches = match expansion.call.kind() {
                ReferenceKind::MacroCall(fragment) => fragment == expansion.fragment,
                ReferenceKind::AttributePath => true,
                _ => false,
            };
            if !kind_matches
                || expansion.call.recovered()
                || expansion.origin.is_empty()
                || !result.is_generated_source(expansion.generated_path, expansion.generated_source)
                || expansion
                    .generated_source
                    .slice(expansion.generated_span)
                    .is_none()
                || !result.valid_fragment_index(expansion)
                || !expansion.mappings.iter().all(|map| {
                    contains_span(expansion.generated_span, map.generated)
                        && contains_span(expansion.call.span(), map.original)
                        && expansion.generated_source.slice(map.generated).is_some()
                        && expansion.call.file.source().slice(map.original).is_some()
                })
            {
                return Err(DependencyError::Expansion(index));
            }
            match result.expansions.entry((module, call_index)) {
                Entry::Vacant(slot) => {
                    slot.insert((expansion, index));
                }
                Entry::Occupied(slot) => {
                    let (previous, first) = *slot.get();
                    if !same_expansion(previous, expansion) {
                        return Err(DependencyError::ExpansionConflict {
                            first,
                            second: index,
                        });
                    }
                }
            }
        }
        for (index, binding) in facts.bindings.iter().enumerate() {
            let key = result
                .reference_key(binding.module, binding.reference, binding.expansion)
                .map_err(|_| DependencyError::Binding(index))?;
            let empty_external = match binding.binding {
                ReferenceBinding::External(
                    ExternalCrate::Package(id) | ExternalCrate::Toolchain(id),
                ) => id.is_empty(),
                ReferenceBinding::Local => false,
            };
            if binding.reference.recovered() || binding.origin.is_empty() || empty_external {
                return Err(DependencyError::Binding(index));
            }
            match result.bindings.entry(key) {
                Entry::Vacant(slot) => {
                    slot.insert((binding.binding, binding.origin, index));
                }
                Entry::Occupied(slot) => {
                    let (previous, _, first) = *slot.get();
                    if previous != binding.binding {
                        return Err(DependencyError::BindingConflict {
                            first,
                            second: index,
                        });
                    }
                }
            }
        }
        let mut covered = BTreeSet::new();
        for (index, &coverage) in facts.coverage.iter().enumerate() {
            let (module, definition) = result
                .active_definition(coverage.module)
                .map_err(|_| DependencyError::Coverage(index))?;
            let (call, source, extent) = if let Some(call) = coverage.expansion {
                let key = result
                    .call_key(coverage.module, call)
                    .map_err(|_| DependencyError::Coverage(index))?;
                let expansion = result
                    .expansions
                    .get(&key)
                    .ok_or(DependencyError::Coverage(index))?
                    .0;
                (
                    Some(key.1),
                    expansion.generated_source,
                    expansion.generated_span,
                )
            } else {
                (None, definition.outline.source(), definition.span)
            };
            if coverage.origin.is_empty()
                || !contains_span(extent, coverage.span)
                || source.slice(coverage.span).is_none()
            {
                return Err(DependencyError::Coverage(index));
            }
            if covered.insert((module, call, span_pair(coverage.span), coverage.origin)) {
                result.coverage.entry(module).or_default().push(coverage);
            }
        }
        for (&(module, call, index), &(binding, _, _)) in &result.bindings {
            if let ReferenceBinding::External(external) = binding {
                result
                    .external
                    .entry(module)
                    .or_default()
                    .entry(external)
                    .or_default()
                    .push((call, index));
            }
        }
        Ok(result)
    }

    fn references_inner(
        &self,
        module: ModuleNode<'_>,
    ) -> Result<impl Iterator<Item = ResolvedReference<'a>> + '_, DependencyError> {
        let (module_index, definition) = self.active_definition(module)?;
        let file = self.files.get(&definition.span.version().file_id).copied();
        let scope = module_scope(module, definition.span);
        let indexes = file.and_then(|file| file.scopes.get(&scope));
        Ok(indexes.into_iter().flatten().filter_map(move |&index| {
            let reference = SourceReference { file: file?, index };
            Some(self.resolved_reference(module_index, reference, None))
        }))
    }

    fn external_crates_inner(
        &self,
        module: ModuleNode<'_>,
    ) -> Result<impl Iterator<Item = ExternalCrate<'a>> + '_, DependencyError> {
        let (index, _) = self.active_definition(module)?;
        Ok(self
            .external
            .get(&index)
            .into_iter()
            .flat_map(|by_crate| by_crate.keys().copied()))
    }

    fn references_to_inner(
        &self,
        module: ModuleNode<'_>,
        external: ExternalCrate<'a>,
    ) -> Result<impl Iterator<Item = ResolvedReference<'a>> + '_, DependencyError> {
        let (module_index, definition) = self.active_definition(module)?;
        let file = self.files.get(&definition.span.version().file_id).copied();
        let references = self
            .external
            .get(&module_index)
            .and_then(|by_crate| by_crate.get(&external));
        Ok(references
            .into_iter()
            .flatten()
            .filter_map(move |&(call, index)| {
                let (file, call) = if let Some(call) = call {
                    let expansion = self.expansions.get(&(module_index, call))?.0;
                    (expansion.references?, Some(expansion.call))
                } else {
                    (file?, None)
                };
                Some(self.resolved_reference(module_index, SourceReference { file, index }, call))
            }))
    }

    fn binding_inner(
        &self,
        module: ModuleNode<'_>,
        reference: SourceReference<'_>,
        expansion: Option<SourceReference<'_>>,
    ) -> Result<Option<ResolvedReference<'a>>, DependencyError> {
        let key = self.reference_key(module, reference, expansion)?;
        let Some(&(binding, origin, _)) = self.bindings.get(&key) else {
            return Ok(None);
        };
        let (module_index, call_index, index) = key;
        let (file, expansion) = if let Some(call_index) = call_index {
            let expansion = self
                .expansions
                .get(&(module_index, call_index))
                .ok_or(DependencyError::Reference)?
                .0;
            (
                expansion.references.ok_or(DependencyError::Reference)?,
                Some(expansion.call),
            )
        } else {
            let file = self
                .files
                .get(&reference.file.key.version.file_id)
                .copied()
                .ok_or(DependencyError::Reference)?;
            (file, None)
        };
        Ok(Some(ResolvedReference {
            reference: SourceReference { file, index },
            expansion,
            binding: Some(binding),
            origin: Some(origin),
        }))
    }

    fn coverage_inner(
        &self,
        module: ModuleNode<'_>,
    ) -> Result<impl Iterator<Item = EvidenceCoverage<'a>> + '_, DependencyError> {
        let (index, _) = self.active_definition(module)?;
        Ok(self.coverage.get(&index).into_iter().flatten().copied())
    }

    fn generated_files_inner(&self) -> impl Iterator<Item = GeneratedFileEvidence<'a>> + '_ {
        self.generated_files.values().copied()
    }

    fn references_in_expansion_inner(
        &self,
        module: ModuleNode<'_>,
        call: SourceReference<'_>,
    ) -> Result<Option<impl Iterator<Item = ResolvedReference<'a>> + '_>, DependencyError> {
        let key = self.call_key(module, call)?;
        let indexed = self.expansions.get(&key).and_then(|&(expansion, _)| {
            expansion
                .references
                .map(|references| (expansion.call, references))
        });
        Ok(indexed.map(move |(call, references)| {
            references
                .references()
                .map(move |reference| self.resolved_reference(key.0, reference, Some(call)))
        }))
    }

    fn expansion_inner(
        &self,
        module: ModuleNode<'_>,
        call: SourceReference<'_>,
    ) -> Result<Option<ExpansionEvidence<'a>>, DependencyError> {
        let key = self.call_key(module, call)?;
        Ok(self.expansions.get(&key).map(|&(expansion, _)| expansion))
    }

    fn resolved_reference(
        &self,
        module: usize,
        reference: SourceReference<'a>,
        expansion: Option<SourceReference<'a>>,
    ) -> ResolvedReference<'a> {
        let key = (module, expansion.map(|call| call.index), reference.index);
        let binding = self.bindings.get(&key);
        ResolvedReference {
            reference,
            expansion,
            binding: binding.map(|entry| entry.0),
            origin: binding.map(|entry| entry.1),
        }
    }

    fn active_definition<'module>(
        &self,
        module: ModuleNode<'module>,
    ) -> Result<(usize, ModuleDefinition<'module>), DependencyError> {
        let index = module.index_in(self.tree).ok_or(DependencyError::Module)?;
        if module.activity() != ModuleActivity::Active
            || module.resolution() != ModuleResolution::Resolved
        {
            return Err(DependencyError::Module);
        }
        Ok((index, module.definition().ok_or(DependencyError::Module)?))
    }

    fn physical_key(
        &self,
        module: ModuleNode<'_>,
        reference: SourceReference<'_>,
    ) -> Result<(usize, usize), DependencyError> {
        let (index, definition) = self.active_definition(module)?;
        let file = self
            .files
            .get(&definition.span.version().file_id)
            .copied()
            .ok_or(DependencyError::Reference)?;
        let scope = module_scope(module, definition.span);
        let valid = std::ptr::eq(file, reference.file)
            && file
                .scopes
                .get(&scope)
                .is_some_and(|indexes| indexes.binary_search(&reference.index).is_ok());
        if !valid {
            return Err(DependencyError::Reference);
        }
        Ok((index, reference.index))
    }

    fn call_key(
        &self,
        module: ModuleNode<'_>,
        call: SourceReference<'_>,
    ) -> Result<(usize, usize), DependencyError> {
        let key = self.physical_key(module, call)?;
        if !matches!(
            call.kind(),
            ReferenceKind::MacroCall(_) | ReferenceKind::AttributePath
        ) {
            return Err(DependencyError::Reference);
        }
        Ok(key)
    }

    fn reference_key(
        &self,
        module: ModuleNode<'_>,
        reference: SourceReference<'_>,
        expansion: Option<SourceReference<'_>>,
    ) -> Result<(usize, Option<usize>, usize), DependencyError> {
        if let Some(call) = expansion {
            let (module, call_index) = self.call_key(module, call)?;
            let indexes = self
                .expansions
                .get(&(module, call_index))
                .and_then(|(expansion, _)| expansion.references);
            if !indexes.is_some_and(|references| std::ptr::eq(references, reference.file)) {
                return Err(DependencyError::Reference);
            }
            Ok((module, Some(call_index), reference.index))
        } else {
            let (module, reference) = self.physical_key(module, reference)?;
            Ok((module, None, reference))
        }
    }

    fn is_generated_source(&self, path: &VirtualPath, source: &SourceText) -> bool {
        self.tree
            .published_source(source.version().file_id)
            .is_some_and(|(registered, published)| {
                registered == path && std::ptr::eq(published, source)
            })
    }

    fn valid_fragment_index(&self, expansion: ExpansionEvidence<'_>) -> bool {
        expansion.references.is_none_or(|references| {
            references.key.edition == self.tree.context().edition
                && references.fragment == Some((expansion.generated_span, expansion.fragment))
                && std::ptr::eq(references.source(), expansion.generated_source)
        })
    }
}

fn module_scope(module: ModuleNode<'_>, span: SourceSpan) -> Option<(u32, u32)> {
    let inline = module
        .declaration()
        .is_some_and(|node| matches!(node.kind(), OutlineNodeKind::Module(ModuleForm::Inline)));
    inline.then_some(span_pair(span))
}

fn same_expansion(first: ExpansionEvidence<'_>, next: ExpansionEvidence<'_>) -> bool {
    let same_index = match (first.references, next.references) {
        (Some(first), Some(next)) => std::ptr::eq(first, next),
        (None, None) => true,
        _ => false,
    };
    first.generated_span == next.generated_span
        && first.fragment == next.fragment
        && first.mappings == next.mappings
        && same_index
}

impl DependencyError {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Declaration(index) => write!(formatter, "Cargo 声明 {index} 的名称或身份为空"),
            Self::DuplicateFile(id) => write!(formatter, "文件 {id} 提供了多份引用索引"),
            Self::FileSource(id) => write!(
                formatter,
                "文件 {id} 的引用索引与本次构建的已发布源码或解析规则不同"
            ),
            Self::Module => write!(formatter, "模块不属于当前已激活且已解析的逻辑模块树"),
            Self::Reference => write!(
                formatter,
                "引用不属于本次模块定义、已登记展开或所需语法角色"
            ),
            Self::Binding(index) => {
                write!(formatter, "第 {index} 条绑定证据的引用、来源或身份无效")
            }
            Self::BindingConflict { first, second } => {
                write!(formatter, "第 {first} 和 {second} 条绑定证据冲突")
            }
            Self::Coverage(index) => write!(formatter, "第 {index} 条证据覆盖范围或来源无效"),
            Self::GeneratedFile(index) => {
                write!(formatter, "第 {index} 个生成文件的路径、原文或来源无效")
            }
            Self::Expansion(index) => write!(
                formatter,
                "第 {index} 条展开证据的调用、生成片段、映射或来源无效"
            ),
            Self::ExpansionConflict { first, second } => {
                write!(formatter, "第 {first} 和 {second} 条展开证据冲突")
            }
        }
    }
}
