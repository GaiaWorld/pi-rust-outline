use std::borrow::Cow;
use std::collections::{btree_map::Entry, BTreeSet};
use std::rc::Rc;

use ra_ap_syntax::{
    ast::{self, HasAttrs, HasName},
    AstNode, AstToken, Edition, SyntaxKind, SyntaxNode, TextRange, WalkEvent,
};
use unicode_normalization::{is_nfc, UnicodeNormalization};

use crate::inventory::InventoryEntry;
use crate::outline::{OutlineName, OutlineNodeKind};
use crate::source::SourceText;
use crate::submission::FileContentStatus;
use crate::syntax::ParsedFile;

impl<'inventory> ModuleSources<'inventory> {
    fn capture_inner(
        inventory: &'inventory FileInventory,
        session: &SourceSession,
        outlines: impl IntoIterator<Item = Arc<FileOutline>>,
    ) -> Result<Self, DirectoryOutlineError> {
        let directory = DirectoryOutline::capture(inventory, session, outlines)?;
        Ok(Self {
            inventory,
            directory,
        })
    }

    fn directory_inner(&self) -> &DirectoryOutline<'inventory> {
        &self.directory
    }
}

impl<'a> ModuleTree<'a> {
    fn published_source_inner(&self, file_id: u64) -> Option<(&VirtualPath, &SourceText)> {
        let path = self.sources.inventory.path_of(file_id)?;
        let node = self.sources.directory().node(path)?;
        Some((path, node.content()?.published?.as_ref()))
    }

    fn build_inner(
        sources: &'a ModuleSources<'a>,
        context: BuildContext<'a>,
        budget: ModuleBudget,
    ) -> Result<Self, ModuleBuildError> {
        let configuration = Configuration::validate(context)?;
        let mut build = Build {
            tree: Self {
                sources,
                context,
                records: Vec::new(),
                files: Vec::new(),
                candidates: Vec::new(),
                file_index: BTreeMap::new(),
                candidate_index: BTreeMap::new(),
                limit: None,
            },
            configuration,
            budget,
            files_by_id: BTreeMap::new(),
            file_ids: Vec::new(),
            evidence: Vec::new(),
            processed_files: 0,
            children: Vec::new(),
            ancestors: BTreeSet::new(),
        };
        build.expand(context.root);
        Ok(build.finish())
    }

    fn context_inner(&self) -> &BuildContext<'a> {
        &self.context
    }

    fn root_inner(&self) -> ModuleNode<'_> {
        ModuleNode {
            tree: self,
            index: 0,
        }
    }

    fn nodes_inner(&self) -> impl Iterator<Item = ModuleNode<'_>> + '_ {
        (0..self.records.len()).map(|index| ModuleNode { tree: self, index })
    }

    fn instances_for_file_inner(&self, file_id: u64) -> impl Iterator<Item = ModuleNode<'_>> + '_ {
        self.file_index
            .get(&file_id)
            .into_iter()
            .flatten()
            .map(|&index| ModuleNode { tree: self, index })
    }

    fn candidates_for_path_inner(
        &self,
        path: &VirtualPath,
    ) -> impl Iterator<Item = ModuleNode<'_>> + '_ {
        let indices = self
            .candidate_index
            .get(&path.root_id())
            .and_then(|root| root.get(path.relative()));
        indices
            .into_iter()
            .flatten()
            .map(|&index| ModuleNode { tree: self, index })
    }

    fn limit_reached_inner(&self) -> Option<ModuleLimit> {
        self.limit
    }

    fn declaration_at(&self, record: &ModuleRecord) -> Option<OutlineNode<'_>> {
        let (file, ordinal) = record.declaration?;
        // 单文件大纲（file outline）的先序（preorder）区间可直接跳到原条目。
        self.files[file].outline.as_ref()?.nodes().nth(ordinal)
    }

    fn name_at<'tree>(&'tree self, record: &'tree ModuleRecord) -> Option<&'tree str> {
        match &record.name {
            ModuleName::Absent => None,
            ModuleName::Normalized(name) => Some(name),
            ModuleName::Original => match self.declaration_at(record)?.name() {
                OutlineName::Named { text, .. } => Some(without_raw_prefix(text)),
                _ => None,
            },
        }
    }
}

impl<'a> ModuleNode<'a> {
    fn record_inner(&self) -> &'a ModuleRecord {
        &self.tree.records[self.index]
    }

    fn name_inner(&self) -> Option<&'a str> {
        self.tree.name_at(self.record_inner())
    }

    fn declaration_inner(&self) -> Option<OutlineNode<'a>> {
        self.tree.declaration_at(self.record_inner())
    }

    fn lexical_scope_inner(&self) -> Option<SourceSpan> {
        self.record_inner().lexical_scope
    }

    fn parent_inner(&self) -> Option<Self> {
        self.record_inner().parent.map(|index| Self {
            tree: self.tree,
            index,
        })
    }

    fn children_inner(&self) -> impl Iterator<Item = Self> + 'a {
        let tree = self.tree;
        let end = self.record_inner().subtree_end;
        let mut index = self.index + 1;
        std::iter::from_fn(move || {
            if index >= end {
                return None;
            }
            let child = Self { tree, index };
            index = tree.records[index].subtree_end;
            Some(child)
        })
    }

    fn descendants_inner(&self) -> impl Iterator<Item = Self> + 'a {
        let tree = self.tree;
        (self.index + 1..self.record_inner().subtree_end).map(move |index| Self { tree, index })
    }

    fn activity_inner(&self) -> ModuleActivity {
        self.record_inner().activity
    }

    fn resolution_inner(&self) -> ModuleResolution {
        self.record_inner().resolution
    }

    fn candidates_inner(&self) -> impl Iterator<Item = ModuleCandidate<'a>> + 'a {
        self.tree.candidates[self.record_inner().candidates.clone()]
            .iter()
            .map(|candidate| ModuleCandidate {
                base: &candidate.base,
                requested: &candidate.requested,
                path: candidate.path.as_ref(),
                lookup: candidate.lookup,
            })
    }

    fn content_inner(&self) -> Option<FileContent<'a>> {
        let file = &self.tree.files[self.record_inner().file?];
        Some(FileContent {
            latest: file.content.latest,
            published: file.content.published,
        })
    }

    fn index_in_inner(&self, tree: &ModuleTree<'_>) -> Option<usize> {
        std::ptr::eq(self.tree, tree).then_some(self.index)
    }

    fn definition_inner(&self) -> Option<ModuleDefinition<'a>> {
        let record = self.record_inner();
        let file = &self.tree.files[record.file?];
        Some(ModuleDefinition {
            path: file.path,
            outline: file.outline.as_deref()?,
            span: record.definition?,
        })
    }
}

impl ModuleBuildError {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidRoot => write!(formatter, "库根需要非空的文件路径"),
            Self::InvalidCfg { index } => write!(formatter, "条件配置项 {index} 的名称无效"),
            Self::ConflictingCfg { first, second } => {
                write!(formatter, "条件配置项 {first} 与 {second} 的真假值冲突")
            }
            Self::InvalidPathMapping { index } => {
                write!(formatter, "模块路径映射 {index} 的请求含 NUL")
            }
            Self::ConflictingPathMapping { first, second } => {
                write!(formatter, "模块路径映射 {first} 与 {second} 指向不同路径")
            }
        }
    }
}

/// 保存已校验的条件配置项（configuration option）和模块路径映射（module path mapping）。
struct Configuration<'a> {
    cfg: BTreeMap<String, BTreeMap<Option<&'a str>, (usize, bool)>>,
    mappings: BTreeMap<&'a VirtualPath, BTreeMap<&'a str, (usize, &'a VirtualPath)>>,
    complete: bool,
    edition: Edition,
}

impl<'a> Configuration<'a> {
    fn validate(context: BuildContext<'a>) -> Result<Self, ModuleBuildError> {
        if context.root.relative().is_empty() {
            return Err(ModuleBuildError::InvalidRoot);
        }
        let mut cfg = BTreeMap::<String, BTreeMap<_, _>>::new();
        let edition = match context.edition {
            RustEdition::Rust2015 => Edition::Edition2015,
            RustEdition::Rust2018 => Edition::Edition2018,
            RustEdition::Rust2021 => Edition::Edition2021,
            RustEdition::Rust2024 => Edition::Edition2024,
        };
        for (index, setting) in context.cfg.iter().enumerate() {
            let valid = match setting.name.strip_prefix("r#") {
                Some(raw) => {
                    ra_ap_syntax::utils::is_identifier(raw, edition)
                        || ra_ap_syntax::utils::is_raw_identifier(raw, edition)
                }
                None => ra_ap_syntax::utils::is_identifier(setting.name, edition),
            };
            if !valid || !valid_name_spelling(setting.name) {
                return Err(ModuleBuildError::InvalidCfg { index });
            }
            let name = normalized_name(setting.name).into_owned();
            match cfg.entry(name).or_default().entry(setting.value) {
                Entry::Vacant(slot) => {
                    slot.insert((index, setting.enabled));
                }
                Entry::Occupied(slot) => {
                    let &(first, enabled) = slot.get();
                    if enabled != setting.enabled {
                        return Err(ModuleBuildError::ConflictingCfg {
                            first,
                            second: index,
                        });
                    }
                }
            }
        }
        let mut mappings = BTreeMap::<_, BTreeMap<_, _>>::new();
        for (index, mapping) in context.path_mappings.iter().enumerate() {
            if mapping.requested.contains('\0') {
                return Err(ModuleBuildError::InvalidPathMapping { index });
            }
            match mappings
                .entry(mapping.base)
                .or_default()
                .entry(mapping.requested)
            {
                Entry::Vacant(slot) => {
                    slot.insert((index, mapping.path));
                }
                Entry::Occupied(slot) => {
                    let &(first, path) = slot.get();
                    if path != mapping.path {
                        return Err(ModuleBuildError::ConflictingPathMapping {
                            first,
                            second: index,
                        });
                    }
                }
            }
        }
        Ok(Self {
            cfg,
            mappings,
            complete: context.cfg_complete,
            edition,
        })
    }

    fn setting(&self, name: &str, value: Option<&str>) -> Truth {
        if let Some(&(_, enabled)) = self
            .cfg
            .get(normalized_name(name).as_ref())
            .and_then(|values| values.get(&value))
        {
            if enabled {
                Truth::True
            } else {
                Truth::False
            }
        } else if self.complete {
            Truth::False
        } else {
            Truth::Unknown
        }
    }

    fn path_for(&self, base: &VirtualPath, request: &str) -> Result<VirtualPath, ModuleResolution> {
        if request.contains('\0') {
            return Err(ModuleResolution::InvalidPath);
        }
        if let Some(&(_, mapped)) = self.mappings.get(base).and_then(|paths| paths.get(request)) {
            return Ok(mapped.clone());
        }
        let drive =
            matches!(request.as_bytes(), [letter, b':', ..] if letter.is_ascii_alphabetic());
        if request.starts_with('/')
            || drive
            || request.contains('\\')
            || request.split('/').any(|part| part == "..")
        {
            return Err(ModuleResolution::NeedsPathMapping);
        }
        let mut relative = base.relative().to_owned();
        for part in request.split('/').filter(|part| !matches!(*part, "" | ".")) {
            if !relative.is_empty() {
                relative.push('/');
            }
            relative.push_str(part);
        }
        VirtualPath::new(base.root_id(), &relative).map_err(|_| ModuleResolution::InvalidPath)
    }
}

fn without_raw_prefix(name: &str) -> &str {
    name.strip_prefix("r#").unwrap_or(name)
}

fn valid_name_spelling(name: &str) -> bool {
    !matches!(
        name,
        "_" | "r#_" | "r#self" | "r#Self" | "r#super" | "r#crate"
    )
}

fn normalized_name(name: &str) -> Cow<'_, str> {
    let name = without_raw_prefix(name);
    if name.is_ascii() || is_nfc(name) {
        Cow::Borrowed(name)
    } else {
        Cow::Owned(name.nfc().collect())
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Truth {
    True,
    False,
    Unknown,
}

impl Truth {
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::False, _) | (_, Self::False) => Self::False,
            (Self::True, value) | (value, Self::True) => value,
            _ => Self::Unknown,
        }
    }

    fn inverse(self) -> Self {
        match self {
            Self::True => Self::False,
            Self::False => Self::True,
            Self::Unknown => Self::Unknown,
        }
    }
}

/// 一个作用范围的条件结论。无效属性保留其原文位置，未知条件仍可推导候选。
#[derive(Clone, Copy)]
struct Condition {
    truth: Truth,
    invalid: Option<SourceSpan>,
}

impl Condition {
    const TRUE: Self = Self {
        truth: Truth::True,
        invalid: None,
    };

    fn and(self, other: Self) -> Self {
        Self {
            truth: self.truth.and(other.truth),
            invalid: self.invalid.or(other.invalid),
        }
    }

    fn apply(&mut self, guard: Truth, result: Result<Truth, ()>, span: Option<SourceSpan>) {
        if guard == Truth::True && result.is_err() {
            self.invalid = self.invalid.or(span);
        }
        let required = match result {
            Ok(Truth::True) => Truth::True,
            Ok(value) if guard == Truth::True => value,
            _ => Truth::Unknown,
        };
        self.truth = self.truth.and(required);
    }
}

/// 一条可能首先生效的 `path` 属性。一个确定的首项截断后续路径属性。
#[derive(PartialEq, Eq)]
enum PathAttribute {
    Request(String),
    Invalid(SourceSpan),
}

struct Attributes {
    condition: Condition,
    paths: Vec<PathAttribute>,
    allow_default: bool,
}

impl Attributes {
    fn read(
        source: &SourceText,
        attributes: impl Iterator<Item = ast::Attr>,
        include_paths: bool,
        configuration: &Configuration<'_>,
    ) -> Self {
        let mut output = Self {
            condition: Condition::TRUE,
            paths: Vec::new(),
            allow_default: true,
        };
        let mut pending = Vec::new();
        for attribute in attributes {
            let Some(meta) = attribute.meta() else {
                continue;
            };
            let span = source_span(source, attribute.syntax().text_range());
            if attribute.r_brack_token().is_none() || has_error_child(attribute.syntax()) {
                match control_name(&meta) {
                    Some("cfg" | "cfg_attr") => output.condition.apply(Truth::True, Err(()), span),
                    Some("path") if include_paths && output.allow_default => {
                        if let Some(span) = span {
                            output.paths.push(PathAttribute::Invalid(span));
                        }
                        output.allow_default = false;
                    }
                    _ => {}
                }
                continue;
            }
            pending.push((Truth::True, meta));
            while let Some((guard, meta)) = pending.pop() {
                // 条件属性保留源码顺序。未知分支只贡献可能的状态与首个路径选择。
                match typed_control_meta(meta, configuration.edition) {
                    ast::Meta::CfgAttrMeta(nested) => {
                        let condition = cfg_predicate(nested.cfg_predicate(), configuration);
                        if nested.l_paren_token().is_none()
                            || nested.r_paren_token().is_none()
                            || nested.comma_token().is_none()
                            || has_error_child(nested.syntax())
                            || condition.is_err()
                        {
                            output.condition.apply(guard, Err(()), span);
                        } else {
                            let guard = guard.and(condition.unwrap_or(Truth::Unknown));
                            if guard != Truth::False {
                                let first = pending.len();
                                pending.extend(nested.metas().map(|meta| (guard, meta)));
                                pending[first..].reverse();
                            }
                        }
                    }
                    ast::Meta::CfgMeta(meta) => {
                        let value = if meta.l_paren_token().is_some()
                            && meta.r_paren_token().is_some()
                            && !has_error_child(meta.syntax())
                        {
                            cfg_predicate(meta.cfg_predicate(), configuration)
                        } else {
                            Err(())
                        };
                        output.condition.apply(guard, value, span);
                    }
                    other => match control_name(&other) {
                        Some("cfg" | "cfg_attr") => output.condition.apply(guard, Err(()), span),
                        Some("path") if include_paths && output.allow_default => {
                            if let Some(path) = path_string(other) {
                                output.paths.push(PathAttribute::Request(path));
                            } else if let Some(span) = span {
                                output.paths.push(PathAttribute::Invalid(span));
                            }
                            output.allow_default = guard != Truth::True;
                        }
                        _ => {}
                    },
                }
            }
        }
        output
    }

    fn definite_path(&self) -> Option<&PathAttribute> {
        let first = self.paths.first()?;
        (!self.allow_default && self.paths.iter().all(|path| path == first)).then_some(first)
    }
}

fn control_name(meta: &ast::Meta) -> Option<&'static str> {
    let mut current = meta.clone();
    while let ast::Meta::UnsafeMeta(wrapped) = current {
        current = wrapped.meta()?;
    }
    match current.simple_name().as_deref().map(without_raw_prefix) {
        Some("cfg") => Some("cfg"),
        Some("cfg_attr") => Some("cfg_attr"),
        Some("path") => Some("path"),
        _ => None,
    }
}

fn typed_control_meta(meta: ast::Meta, edition: Edition) -> ast::Meta {
    let ast::Meta::TokenTreeMeta(raw) = &meta else {
        return meta;
    };
    if !matches!(meta.simple_name().as_deref(), Some("r#cfg" | "r#cfg_attr")) {
        return meta;
    }
    let Some(arguments) = raw.token_tree() else {
        return meta;
    };
    if arguments.l_paren_token().is_none() || arguments.r_paren_token().is_none() {
        return meta;
    }
    // Rust 接受原始标识符（raw identifier）拼写的内置属性。固定解析器把它放在
    // 词元树中。只将该属性片段的相关标识符交回同一解析器的类型化入口，字符串照录。
    let mut input = String::from("#[");
    for token in raw
        .syntax()
        .descendants_with_tokens()
        .filter_map(|element| element.into_token())
    {
        let text = token.text();
        if matches!(text, "r#cfg" | "r#cfg_attr") {
            input.push_str(without_raw_prefix(text));
        } else {
            input.push_str(text);
        }
    }
    input.push_str("] mod item {}");
    ast::SourceFile::parse(&input, edition)
        .tree()
        .syntax()
        .children()
        .find_map(ast::Module::cast)
        .and_then(|module| module.attrs().next()?.meta())
        .unwrap_or(meta)
}

fn path_string(meta: ast::Meta) -> Option<String> {
    let ast::Meta::KeyValueMeta(value) = meta else {
        return None;
    };
    if has_error_child(value.syntax()) {
        return None;
    }
    let ast::Expr::Literal(literal) = value.expr()? else {
        return None;
    };
    let ast::LiteralKind::String(string) = literal.kind() else {
        return None;
    };
    Some(decoded_string(&string)?.into_owned())
}

fn decoded_string(string: &ast::String) -> Option<Cow<'_, str>> {
    let (opening, remainder) = string.text().split_once('"')?;
    let (body, closing) = remainder.rsplit_once('"')?;
    // 上游解码返回引号内的内容。Rust 条件值与路径均要求结束引号和定界符后
    // 没有字面量后缀（literal suffix）。原始字符串的 # 必须成对。
    if opening.strip_prefix('r').unwrap_or(opening) != closing {
        return None;
    }
    let text = if body.contains("\r\n") {
        // Rust 在词法分析前归一化原文的 CRLF，转义产生的字符不受影响。
        Cow::Owned(body.replace("\r\n", "\n"))
    } else {
        Cow::Borrowed(body)
    };
    if opening.starts_with('r') || !text.contains('\\') {
        return (!text.contains('\r')).then_some(text);
    }
    // 上游解码器在同一步核对续行和转义。只有真正的转义错误才拒绝该属性。
    let mut decoded = String::with_capacity(text.len());
    let mut invalid = false;
    ra_ap_syntax::unescape::unescape_str(&text, |_, character| match character {
        Ok(character) => decoded.push(character),
        Err(error) => invalid |= error.is_fatal(),
    });
    (!invalid).then_some(Cow::Owned(decoded))
}

fn cfg_predicate(
    predicate: Option<ast::CfgPredicate>,
    configuration: &Configuration<'_>,
) -> Result<Truth, ()> {
    enum Work {
        Read(ast::CfgPredicate),
        Combine { operator: Operator, from: usize },
    }
    enum Operator {
        All,
        Any,
        Not,
    }
    let mut work = vec![Work::Read(predicate.ok_or(())?)];
    let mut values = Vec::new();
    while let Some(next) = work.pop() {
        match next {
            Work::Read(ast::CfgPredicate::CfgAtom(atom)) => {
                values.push(cfg_atom(atom, configuration)?);
            }
            Work::Read(ast::CfgPredicate::CfgComposite(composite)) => {
                if composite.l_paren_token().is_none()
                    || composite.r_paren_token().is_none()
                    || has_error_child(composite.syntax())
                    || !has_cfg_separators(composite.syntax())
                {
                    return Err(());
                }
                let operator = match composite
                    .keyword()
                    .as_ref()
                    .map(|token| without_raw_prefix(token.text()))
                {
                    Some("all") => Operator::All,
                    Some("any") => Operator::Any,
                    Some("not") => Operator::Not,
                    _ => return Err(()),
                };
                work.push(Work::Combine {
                    operator,
                    from: values.len(),
                });
                let first = work.len();
                work.extend(composite.cfg_predicates().map(Work::Read));
                work[first..].reverse();
            }
            Work::Combine { operator, from } => {
                let inputs = &values[from..];
                let output = match operator {
                    Operator::All => inputs.iter().copied().fold(Truth::True, Truth::and),
                    Operator::Any => inputs
                        .iter()
                        .map(|value| value.inverse())
                        .fold(Truth::True, Truth::and)
                        .inverse(),
                    Operator::Not if inputs.len() == 1 => inputs[0].inverse(),
                    Operator::Not => return Err(()),
                };
                values.truncate(from);
                values.push(output);
            }
        }
    }
    values.pop().ok_or(())
}

fn cfg_atom(atom: ast::CfgAtom, configuration: &Configuration<'_>) -> Result<Truth, ()> {
    if has_error_child(atom.syntax()) {
        return Err(());
    }
    if atom.true_token().is_some() {
        return Ok(Truth::True);
    }
    if atom.false_token().is_some() {
        return Ok(Truth::False);
    }
    let name = atom.ident_token().ok_or(())?;
    if !valid_name_spelling(name.text()) {
        return Err(());
    }
    if atom.eq_token().is_some() {
        let value = ast::String::cast(atom.string_token().ok_or(())?).ok_or(())?;
        let decoded = decoded_string(&value).ok_or(())?;
        Ok(configuration.setting(name.text(), Some(decoded.as_ref())))
    } else {
        Ok(configuration.setting(name.text(), None))
    }
}

fn has_error_child(node: &SyntaxNode) -> bool {
    node.children()
        .any(|child| child.kind() == SyntaxKind::ERROR)
}

fn has_cfg_separators(node: &SyntaxNode) -> bool {
    let mut needs_predicate = true;
    for child in node.children_with_tokens() {
        if child.kind() == SyntaxKind::COMMA || child.as_node().is_some() {
            // 解析恢复（error recovery）仍可保留相邻谓词。缺逗号的属性须记录格式错误。
            if needs_predicate != child.as_node().is_some() {
                return false;
            }
            needs_predicate = !needs_predicate;
        }
    }
    true
}

fn source_span(source: &SourceText, range: TextRange) -> Option<SourceSpan> {
    source.span(u32::from(range.start()), u32::from(range.end()))
}

/// 每个已处理解析键（parse key）的模块证据。这里只保留原文位置及路径和条件事实。
struct FileEvidence {
    scopes: Vec<ScopeEvidence>,
}

struct ScopeEvidence {
    condition: Condition,
    enclosing_block: Option<SourceSpan>,
    children: Vec<Declaration>,
}

struct Declaration {
    outline_index: Option<usize>,
    span: Option<SourceSpan>,
    name: Option<SourceSpan>,
    block: Option<SourceSpan>,
    attributes: Attributes,
    body: ModuleBody,
    recovered: bool,
}

#[derive(Clone, Copy)]
enum ModuleBody {
    Inline {
        scope: usize,
        span: Option<SourceSpan>,
        closed: bool,
    },
    External,
    Incomplete,
}

impl FileEvidence {
    fn read(
        file: &ast::SourceFile,
        outline: &FileOutline,
        configuration: &Configuration<'_>,
    ) -> Self {
        #[derive(Clone, Copy)]
        struct Container {
            scope: usize,
            block: Option<SourceSpan>,
            condition: Condition,
            recovered: bool,
            associated_items: bool,
        }

        let source = outline.source();
        let root = Attributes::read(
            source,
            file.attrs().filter(|attr| attr.kind().is_inner()),
            false,
            configuration,
        );
        let mut scopes = vec![ScopeEvidence {
            condition: root.condition,
            enclosing_block: None,
            children: Vec::new(),
        }];
        let mut ancestors = vec![Container {
            scope: 0,
            block: None,
            condition: Condition::TRUE,
            recovered: false,
            associated_items: false,
        }];
        // 单文件大纲（file outline）和具体语法树（CST）都按语法先序访问模块。用范围
        // 核对对应位置，序号只指向该文件同源大纲中的原声明。
        let mut outlines = outline
            .nodes()
            .enumerate()
            .filter(|(_, node)| matches!(node.kind(), OutlineNodeKind::Module(_)));
        for event in file.syntax().preorder() {
            let WalkEvent::Enter(node) = event else {
                ancestors.pop();
                continue;
            };
            let mut enclosing = *ancestors.last().expect("语法遍历的进入与离开成对出现");
            if node.kind() == SyntaxKind::BLOCK_EXPR {
                enclosing.block = source_span(source, node.text_range());
                enclosing.associated_items = false;
            } else if matches!(
                node.kind(),
                SyntaxKind::ASSOC_ITEM_LIST | SyntaxKind::EXTERN_ITEM_LIST
            ) {
                // 解析器可在只允许关联项或外部项的位置保留模块节点。记录原声明，
                // 并保护同名的合法模块。方法体内有自己的块作用域（block scope）。
                enclosing.associated_items = true;
            } else if node.kind() == SyntaxKind::ERROR {
                enclosing.recovered = true;
                if node
                    .children_with_tokens()
                    .find(|element| !element.kind().is_trivia())
                    .is_some_and(|element| element.kind() == SyntaxKind::L_CURLY)
                {
                    enclosing.block = source_span(source, node.text_range());
                }
            }

            if let Some(module) = ast::Module::cast(node.clone()) {
                let span = source_span(source, node.text_range());
                let outline_index = outlines
                    .next()
                    .filter(|(_, item)| item.span() == span)
                    .map(|(index, _)| index);
                let mut attributes = Attributes::read(
                    source,
                    module.attrs().filter(|attr| attr.kind().is_outer()),
                    true,
                    configuration,
                );
                attributes.condition = enclosing.condition.and(attributes.condition);
                let body = if let Some(items) = module.item_list() {
                    let attrs = Attributes::read(
                        source,
                        items.attrs().filter(|attr| attr.kind().is_inner()),
                        false,
                        configuration,
                    );
                    let scope = scopes.len();
                    scopes.push(ScopeEvidence {
                        condition: attrs.condition,
                        enclosing_block: enclosing.block,
                        children: Vec::new(),
                    });
                    ModuleBody::Inline {
                        scope,
                        span: source_span(source, items.syntax().text_range()),
                        closed: items.l_curly_token().is_some() && items.r_curly_token().is_some(),
                    }
                } else if module.semicolon_token().is_some() {
                    ModuleBody::External
                } else {
                    ModuleBody::Incomplete
                };
                let name = module.name();
                let invalid_name = name.as_ref().is_some_and(|name| {
                    name.syntax()
                        .first_token()
                        .is_some_and(|token| !valid_name_spelling(token.text()))
                });
                scopes[enclosing.scope].children.push(Declaration {
                    outline_index,
                    span,
                    name: name.and_then(|name| source_span(source, name.syntax().text_range())),
                    block: enclosing.block,
                    attributes,
                    body,
                    recovered: enclosing.recovered || enclosing.associated_items || invalid_name,
                });
                if let ModuleBody::Inline { scope, .. } = body {
                    // 父模块的激活由构建过程处理。内联体的后代只附加自己的条件及词法容器。
                    enclosing.scope = scope;
                    enclosing.condition = Condition::TRUE;
                }
            } else if !matches!(node.kind(), SyntaxKind::SOURCE_FILE | SyntaxKind::ITEM_LIST) {
                // 例如带 cfg 的函数或块。条件约束其局部模块，词元树中的文本没有模块节点。
                let attrs = Attributes::read(
                    source,
                    node.children().filter_map(ast::Attr::cast),
                    false,
                    configuration,
                );
                enclosing.condition = enclosing.condition.and(attrs.condition);
            }
            ancestors.push(enclosing);
        }
        Self { scopes }
    }
}

/// 展开一个文件或内联主体（module body）时使用的虚拟路径上下文。
struct ModuleDirectory {
    directory: VirtualPath,
    relative: Option<String>,
    restricted: bool,
}

struct Expansion {
    file: usize,
    scope: usize,
    directory: ModuleDirectory,
    opens_file: bool,
}

enum BuildStep {
    Expand(usize, Expansion),
    LeaveFile(usize),
}

impl ModuleRecord {
    fn pending() -> Self {
        Self {
            parent: None,
            subtree_end: 0,
            declaration: None,
            name: ModuleName::Absent,
            lexical_scope: None,
            activity: ModuleActivity::Pending,
            resolution: ModuleResolution::NotEvaluated,
            candidates: 0..0,
            file: None,
            definition: None,
        }
    }

    fn set_condition(&mut self, condition: Condition) -> bool {
        if condition.truth == Truth::False {
            self.activity = ModuleActivity::Inactive;
            false
        } else if let Some(span) = condition.invalid {
            self.resolution = ModuleResolution::InvalidAttribute { span };
            false
        } else if condition.truth == Truth::True {
            self.activity = ModuleActivity::Active;
            true
        } else {
            false
        }
    }
}

type PathResult<'a> = Result<InventoryLookup<'a>, ModuleResolution>;

/// 同步构建暂存各父项的直接子项。结束时按先序（preorder）统一收束记录及索引。
struct Build<'a> {
    tree: ModuleTree<'a>,
    configuration: Configuration<'a>,
    budget: ModuleBudget,
    files_by_id: BTreeMap<u64, usize>,
    file_ids: Vec<u64>,
    // 构建期间复用不可变证据。Rc 仅用于离开当前借用后访问文件证据，随构建结束释放。
    evidence: Vec<Option<Rc<FileEvidence>>>,
    processed_files: u32,
    children: Vec<Range<usize>>,
    ancestors: BTreeSet<usize>,
}

impl<'a> Build<'a> {
    fn expand(&mut self, root: &VirtualPath) {
        let mut record = ModuleRecord::pending();
        let base = VirtualPath::new(root.root_id(), "").expect("空相对路径表示虚拟根");
        let candidate = self.candidate(&base, root.relative(), Some(root), None);
        record.candidates = 0..self.tree.candidates.len();
        let expansion = self.resolve_file(&mut record, candidate, None, None);
        self.push_record(record);
        let mut work = Vec::new();
        if let Some(expansion) = expansion {
            work.push(BuildStep::Expand(0, expansion));
        }
        while let Some(step) = work.pop() {
            if self.tree.limit.is_some() {
                break;
            }
            match step {
                BuildStep::Expand(parent, expansion) => {
                    if expansion.opens_file {
                        self.ancestors.insert(expansion.file);
                        work.push(BuildStep::LeaveFile(expansion.file));
                    }
                    self.expand_children(parent, expansion, &mut work);
                }
                BuildStep::LeaveFile(file) => {
                    self.ancestors.remove(&file);
                }
            }
        }
    }

    fn push_record(&mut self, record: ModuleRecord) {
        self.tree.records.push(record);
        self.children.push(0..0);
    }

    fn expand_children(&mut self, parent: usize, expansion: Expansion, work: &mut Vec<BuildStep>) {
        let evidence = Rc::clone(
            self.evidence[expansion.file]
                .as_ref()
                .expect("可展开模块已有定义"),
        );
        let scope = &evidence.scopes[expansion.scope];
        let start = self.tree.records.len();
        let mut expandable = Vec::new();
        for declaration in &scope.children {
            if self.tree.records.len() >= self.budget.nodes.get() as usize {
                self.tree.limit = Some(ModuleLimit::Nodes {
                    at: declaration.span,
                });
                break;
            }
            let mut record = ModuleRecord::pending();
            record.parent = Some(parent);
            record.declaration = declaration
                .outline_index
                .map(|index| (expansion.file, index));
            record.lexical_scope = declaration.block;
            if matches!(declaration.body, ModuleBody::Inline { .. }) {
                record.file = Some(expansion.file);
            }
            let source = self.tree.files[expansion.file]
                .content
                .published
                .expect("已解析文件具有同源原文");
            let name = declaration
                .name
                .and_then(|span| source.slice(span))
                .map(normalized_name);
            record.name = match &name {
                Some(Cow::Borrowed(_)) if declaration.outline_index.is_some() => {
                    ModuleName::Original
                }
                Some(Cow::Owned(name)) => ModuleName::Normalized(name.clone()),
                _ => ModuleName::Absent,
            };
            let candidate_start = self.tree.candidates.len();
            let next = self.resolve_declaration(
                &mut record,
                declaration,
                &expansion,
                scope,
                &evidence,
                name.as_deref(),
            );
            record.candidates = candidate_start..self.tree.candidates.len();
            let index = self.tree.records.len();
            self.push_record(record);
            if let Some(next) = next {
                expandable.push((index, next));
            }
            if self.tree.limit.is_some() {
                break;
            }
        }
        self.children[parent] = start..self.tree.records.len();
        if self.tree.limit.is_some() {
            // 没有完成同级核对时，已经确认的失败和失活状态仍可读取。可展开项继续等待。
            for (index, _) in expandable {
                self.tree.records[index].resolution = ModuleResolution::LimitReached;
            }
            return;
        }
        self.reject_duplicates(self.children[parent].clone());
        for (index, next) in expandable.into_iter().rev() {
            if self.tree.records[index].resolution == ModuleResolution::Resolved {
                work.push(BuildStep::Expand(index, next));
            }
        }
    }

    fn reject_duplicates(&mut self, siblings: Range<usize>) {
        let mut names = BTreeMap::new();
        let mut duplicates = Vec::new();
        for index in siblings {
            let record = &self.tree.records[index];
            if record.activity != ModuleActivity::Active || record.definition.is_none() {
                continue;
            }
            let Some(name) = self.tree.name_at(record) else {
                continue;
            };
            let block = record
                .lexical_scope
                .map(|span| (span.start_byte(), span.end_byte()));
            match names.entry((block, name)) {
                Entry::Vacant(slot) => {
                    slot.insert(index);
                }
                Entry::Occupied(slot) => {
                    duplicates.push(*slot.get());
                    duplicates.push(index);
                }
            }
        }
        for index in duplicates {
            // 已解析到的循环定义也参与同名核对，原有独立错误仍可读取。
            if self.tree.records[index].resolution == ModuleResolution::Resolved {
                self.tree.records[index].resolution = ModuleResolution::DuplicateName;
            }
        }
    }

    fn resolve_declaration(
        &mut self,
        record: &mut ModuleRecord,
        declaration: &Declaration,
        parent: &Expansion,
        scope: &ScopeEvidence,
        evidence: &FileEvidence,
        name: Option<&str>,
    ) -> Option<Expansion> {
        let attributes = &declaration.attributes;
        let condition = attributes.condition;
        if condition.truth == Truth::False || condition.invalid.is_some() {
            record.set_condition(condition);
            return None;
        }
        let Some(name) = name.filter(|_| declaration.outline_index.is_some()) else {
            record.resolution = ModuleResolution::IncompleteSyntax;
            return None;
        };
        if declaration.recovered
            || matches!(
                declaration.body,
                ModuleBody::Incomplete | ModuleBody::Inline { closed: false, .. }
            )
        {
            record.resolution = ModuleResolution::IncompleteSyntax;
            return None;
        }
        if let ModuleBody::Inline { scope, span, .. } = declaration.body {
            // 内联定义已在本文件内，明确为假的内层条件可在外层条件未知时阻止展开。
            if evidence.scopes[scope].condition.truth == Truth::False {
                record.definition = span;
                record.resolution = ModuleResolution::Resolved;
                record.activity = ModuleActivity::Inactive;
                return None;
            }
        }
        let restricted = parent.directory.restricted || declaration.block != scope.enclosing_block;
        let path = attributes.definite_path();
        if condition.truth == Truth::Unknown || (path.is_none() && !attributes.paths.is_empty()) {
            self.possible_paths(declaration, &parent.directory, name, restricted);
            if self.tree.limit.is_some() {
                record.resolution = ModuleResolution::LimitReached;
            }
            return None;
        }
        let explicit = match path {
            Some(PathAttribute::Invalid(span)) => {
                record.resolution = ModuleResolution::InvalidAttribute { span: *span };
                return None;
            }
            Some(PathAttribute::Request(path)) => Some(path.as_str()),
            None => None,
        };
        match declaration.body {
            ModuleBody::Inline { scope, span, .. } => {
                record.definition = span;
                record.resolution = ModuleResolution::Resolved;
                if !record.set_condition(evidence.scopes[scope].condition) {
                    return None;
                }
                let directory = if let Some(explicit) = explicit {
                    let candidate_index = self.tree.candidates.len();
                    let result = self.candidate(
                        &parent.directory.directory,
                        explicit,
                        None,
                        declaration.span,
                    );
                    if let Err(reason) = result {
                        record.resolution = reason;
                        record.activity = ModuleActivity::Pending;
                        return None;
                    }
                    if matches!(result, Ok(InventoryLookup::OutsideRoots)) {
                        record.resolution = ModuleResolution::OutsideRoots;
                        record.activity = ModuleActivity::Pending;
                        return None;
                    }
                    let path = self.tree.candidates[candidate_index].path.clone()?;
                    ModuleDirectory {
                        directory: path,
                        relative: None,
                        restricted: false,
                    }
                } else {
                    let base = parent.directory.default_base();
                    ModuleDirectory {
                        directory: append_segment(&base, name),
                        relative: None,
                        restricted,
                    }
                };
                Some(Expansion {
                    file: parent.file,
                    scope,
                    directory,
                    opens_file: false,
                })
            }
            ModuleBody::External => {
                let (path, relative) = if let Some(explicit) = explicit {
                    (
                        self.candidate(
                            &parent.directory.directory,
                            explicit,
                            None,
                            declaration.span,
                        ),
                        None,
                    )
                } else if restricted || !name.is_ascii() {
                    (Err(ModuleResolution::InvalidPath), None)
                } else {
                    self.default_file(&parent.directory.default_base(), name, declaration.span)
                };
                self.resolve_file(record, path, relative, declaration.span)
            }
            ModuleBody::Incomplete => None,
        }
    }

    fn possible_paths(
        &mut self,
        declaration: &Declaration,
        directory: &ModuleDirectory,
        name: &str,
        restricted: bool,
    ) {
        let mut seen = BTreeSet::new();
        for attribute in &declaration.attributes.paths {
            if let PathAttribute::Request(request) = attribute {
                if seen.insert(request.as_str()) {
                    let _ = self.candidate(&directory.directory, request, None, declaration.span);
                    if self.tree.limit.is_some() {
                        return;
                    }
                }
            }
        }
        if declaration.attributes.allow_default
            && matches!(declaration.body, ModuleBody::External)
            && !restricted
            && name.is_ascii()
        {
            let base = directory.default_base();
            let _ = self.default_file(&base, name, declaration.span);
        }
    }

    fn candidate(
        &mut self,
        base: &VirtualPath,
        request: &str,
        root: Option<&VirtualPath>,
        at: Option<SourceSpan>,
    ) -> PathResult<'a> {
        if self.tree.candidates.len() >= self.budget.candidates as usize {
            self.tree.limit = Some(ModuleLimit::Candidates { at });
            return Err(ModuleResolution::LimitReached);
        }
        let path = if let Some(root) = root {
            Ok(root.clone())
        } else {
            self.configuration.path_for(base, request)
        };
        let lookup = path.map(|path| {
            let lookup = self.tree.sources.inventory.lookup(&path);
            (path, lookup)
        });
        let result = lookup
            .as_ref()
            .map(|(_, lookup)| *lookup)
            .map_err(|&error| error);
        let (path, evidence) = match lookup {
            Ok((path, lookup)) => (Some(path), Some(lookup)),
            Err(_) => (None, None),
        };
        self.tree.candidates.push(CandidateRecord {
            base: base.clone(),
            requested: request.to_owned(),
            path,
            lookup: evidence,
        });
        result
    }

    fn default_file(
        &mut self,
        base: &VirtualPath,
        name: &str,
        at: Option<SourceSpan>,
    ) -> (PathResult<'a>, Option<String>) {
        let flat = self.candidate(base, &format!("{name}.rs"), None, at);
        if self.tree.limit.is_some() {
            return (Err(ModuleResolution::LimitReached), None);
        }
        let nested = self.candidate(base, &format!("{name}/mod.rs"), None, at);
        if self.tree.limit.is_some() {
            return (Err(ModuleResolution::LimitReached), None);
        }
        match (flat, nested) {
            (Ok(InventoryLookup::Listed(_)), Ok(InventoryLookup::Listed(_))) => {
                (Err(ModuleResolution::AmbiguousPath), None)
            }
            (listed @ Ok(InventoryLookup::Listed(_)), Ok(InventoryLookup::Missing)) => {
                (listed, Some(name.to_owned()))
            }
            (Ok(InventoryLookup::Missing), listed @ Ok(InventoryLookup::Listed(_))) => {
                (listed, None)
            }
            (Err(reason), _) | (_, Err(reason)) => (Err(reason), None),
            (Ok(InventoryLookup::OutsideRoots), _) | (_, Ok(InventoryLookup::OutsideRoots)) => {
                (Ok(InventoryLookup::OutsideRoots), None)
            }
            (Ok(InventoryLookup::Unknown), _) | (_, Ok(InventoryLookup::Unknown)) => {
                (Ok(InventoryLookup::Unknown), None)
            }
            _ => (Ok(InventoryLookup::Missing), None),
        }
    }

    fn resolve_file(
        &mut self,
        record: &mut ModuleRecord,
        result: PathResult<'a>,
        relative: Option<String>,
        at: Option<SourceSpan>,
    ) -> Option<Expansion> {
        let entry = match result {
            Ok(InventoryLookup::Listed(entry)) => entry,
            other => {
                record.resolution = match other {
                    Ok(InventoryLookup::Missing) => ModuleResolution::Missing,
                    Ok(InventoryLookup::Unknown) => ModuleResolution::WaitingForInventory,
                    Ok(InventoryLookup::OutsideRoots) => ModuleResolution::OutsideRoots,
                    Err(reason) => reason,
                    Ok(InventoryLookup::Listed(_)) => unreachable!("存在的路径已分支处理"),
                };
                return None;
            }
        };
        let InventoryEntry::File { path, file_id, .. } = entry else {
            record.resolution = ModuleResolution::NotRustSource;
            return None;
        };
        if !entry.is_rust_source() {
            record.resolution = ModuleResolution::NotRustSource;
            return None;
        }
        let Some(file) = self.file_at(*file_id, path) else {
            record.resolution = ModuleResolution::SourceUnavailable;
            return None;
        };
        record.file = Some(file);
        let Some(source) = self.tree.files[file].content.published else {
            record.resolution = match self.tree.files[file].content.latest {
                FileContentStatus::InvalidUtf8 { .. } | FileContentStatus::Unavailable { .. } => {
                    ModuleResolution::SourceUnavailable
                }
                _ => ModuleResolution::WaitingForSource,
            };
            return None;
        };
        if self.ancestors.contains(&file) {
            // 祖先文件的原文和大纲已可读，只有新的展开边被截断。
            record.resolution = ModuleResolution::Cycle;
            record.activity = ModuleActivity::Active;
            record.definition = whole_source(source);
            return None;
        }
        if self.evidence[file].is_none() {
            if self.processed_files >= self.budget.files {
                self.tree.limit = Some(ModuleLimit::Files { at });
                record.resolution = ModuleResolution::LimitReached;
                return None;
            }
            self.processed_files += 1;
            let parsed = ParsedFile::parse(Arc::clone(source), self.tree.context.edition);
            let outline = self.tree.files[file]
                .outline
                .get_or_insert_with(|| Arc::new(FileOutline::from_parsed(&parsed)));
            let (_, ast, _) = parsed.outline_input();
            self.evidence[file] = Some(Rc::new(FileEvidence::read(
                &ast,
                outline,
                &self.configuration,
            )));
        }
        record.definition = whole_source(source);
        record.resolution = ModuleResolution::Resolved;
        let evidence = self.evidence[file]
            .as_ref()
            .expect("本次解析键（parse key）的证据已保存");
        if !record.set_condition(evidence.scopes[0].condition) {
            return None;
        }
        Some(Expansion {
            file,
            scope: 0,
            directory: ModuleDirectory {
                directory: parent_directory(path),
                relative,
                restricted: false,
            },
            opens_file: true,
        })
    }

    fn file_at(&mut self, file_id: u64, path: &'a VirtualPath) -> Option<usize> {
        if let Some(&index) = self.files_by_id.get(&file_id) {
            return Some(index);
        }
        let directory = self.tree.sources.directory.node(path)?;
        let content = directory.content()?;
        let outline = directory
            .file_outline(self.tree.context.edition)
            .map(Arc::clone);
        let index = self.tree.files.len();
        self.tree.files.push(ModuleFile {
            content,
            path,
            outline,
        });
        self.evidence.push(None);
        self.file_ids.push(file_id);
        self.files_by_id.insert(file_id, index);
        Some(index)
    }

    fn finish(mut self) -> ModuleTree<'a> {
        enum Visit {
            Enter(usize, Option<usize>),
            Leave(usize),
        }
        let mut staged: Vec<_> = std::mem::take(&mut self.tree.records)
            .into_iter()
            .map(Some)
            .collect();
        let mut work = vec![Visit::Enter(0, None)];
        while let Some(visit) = work.pop() {
            match visit {
                Visit::Enter(old, parent) => {
                    let mut record = staged[old].take().expect("每个模块实例只归一个父项");
                    record.parent = parent;
                    let index = self.tree.records.len();
                    if let Some(file) = record.file {
                        self.tree
                            .file_index
                            .entry(self.file_ids[file])
                            .or_default()
                            .push(index);
                    }
                    for candidate in &self.tree.candidates[record.candidates.clone()] {
                        if let Some(path) = &candidate.path {
                            let by_root =
                                self.tree.candidate_index.entry(path.root_id()).or_default();
                            if let Some(indices) = by_root.get_mut(path.relative()) {
                                if indices.last().copied() != Some(index) {
                                    indices.push(index);
                                }
                            } else {
                                by_root.insert(path.relative().to_owned(), vec![index]);
                            }
                        }
                    }
                    self.tree.records.push(record);
                    work.push(Visit::Leave(index));
                    work.extend(
                        self.children[old]
                            .clone()
                            .rev()
                            .map(|child| Visit::Enter(child, Some(index))),
                    );
                }
                Visit::Leave(index) => {
                    self.tree.records[index].subtree_end = self.tree.records.len();
                }
            }
        }
        self.tree
    }
}

impl ModuleDirectory {
    fn default_base(&self) -> VirtualPath {
        match &self.relative {
            Some(relative) => append_segment(&self.directory, relative),
            None => self.directory.clone(),
        }
    }
}

fn append_segment(base: &VirtualPath, segment: &str) -> VirtualPath {
    let relative = if base.relative().is_empty() {
        segment.to_owned()
    } else {
        format!("{}/{segment}", base.relative())
    };
    VirtualPath::new(base.root_id(), &relative).expect("经过语法校验的名称可作为虚拟路径段")
}

fn parent_directory(file: &VirtualPath) -> VirtualPath {
    let relative = file
        .relative()
        .rsplit_once('/')
        .map_or("", |(parent, _)| parent);
    VirtualPath::new(file.root_id(), relative).expect("清单路径的父目录保持规范")
}

fn whole_source(source: &SourceText) -> Option<SourceSpan> {
    source.span(0, u32::try_from(source.text().len()).ok()?)
}
