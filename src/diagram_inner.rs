use crate::dependencies::ExternalCrate;
use crate::inventory::InventoryEntry;
use crate::module_tree::{ModuleActivity, ModuleLimit, ModuleResolution};
use crate::outline::{ModuleForm, OutlineName, OutlineNodeKind};
use crate::source::{SourceSpan, SourceText};
use crate::submission::FileContentStatus;
use crate::syntax::SyntaxDiagnostic;
use std::fmt::Write;

#[derive(Clone, Copy)]
enum DiagnosticScope {
    File,
    Section(Option<SourceSpan>),
}

impl DiagnosticScope {
    fn includes(self, span: Option<SourceSpan>) -> bool {
        match self {
            Self::File => true,
            // 零宽诊断（diagnostic）表示一个位置，使用半开区间的点包含关系。
            Self::Section(Some(scope)) => span.is_some_and(|span| {
                scope.version() == span.version()
                    && scope.start_byte() < scope.end_byte()
                    && span.start_byte() < scope.end_byte()
                    && if span.start_byte() == span.end_byte() {
                        scope.start_byte() <= span.start_byte()
                    } else {
                        scope.start_byte() < span.end_byte()
                    }
            }),
            Self::Section(None) => false,
        }
    }
}

enum Item<'a> {
    Syntax(SyntaxElement<'a>),
    Outline {
        node: OutlineNode<'a>,
        logical: bool,
    },
    File(&'a FileOutline),
    Directory(DirectoryNode<'a>),
    Module(ModuleNode<'a>),
    External(ExternalCrate<'a>),
    Diagnostic(&'a SyntaxDiagnostic, DiagnosticScope),
}

type Items<'a> = Box<dyn Iterator<Item = Item<'a>> + 'a>;

#[derive(Clone, Copy)]
struct ViewContext<'a> {
    edition: Option<RustEdition>,
    dependencies: Option<&'a CrateDependencies<'a>>,
    detail: DiagramDetail,
    module_limit: Option<ModuleLimit>,
}

impl<'a> Item<'a> {
    fn visible(&self, detail: DiagramDetail) -> bool {
        match self {
            Self::Syntax(node) => detail == DiagramDetail::Full || !node.is_token(),
            // 物理模块声明由原逻辑模块（logical module）分支承接，避免重复的主体和路径。
            Self::Outline {
                node,
                logical: true,
            } => !matches!(node.kind(), OutlineNodeKind::Module(_)),
            Self::Diagnostic(diagnostic, scope) => scope.includes(diagnostic.span()),
            _ => true,
        }
    }

    fn children(self, context: ViewContext<'a>, root: bool) -> Items<'a> {
        let detail = context.detail;
        match self {
            Self::Syntax(node) => {
                let children = node.diagram_children().map(Self::Syntax);
                if root && detail == DiagramDetail::Full {
                    let scope = if node.kind_name() == "SOURCE_FILE" {
                        DiagnosticScope::File
                    } else {
                        DiagnosticScope::Section(node.span())
                    };
                    let diagnostics = node
                        .parsed()
                        .diagnostics()
                        .iter()
                        .map(move |diagnostic| Self::Diagnostic(diagnostic, scope));
                    Box::new(children.chain(diagnostics))
                } else {
                    Box::new(children)
                }
            }
            Self::Outline { node, logical } => {
                let children = node
                    .children()
                    .map(move |node| Self::Outline { node, logical });
                if root && detail == DiagramDetail::Full {
                    let scope = DiagnosticScope::Section(node.span());
                    let diagnostics = node
                        .file()
                        .diagnostics()
                        .iter()
                        .map(move |diagnostic| Self::Diagnostic(diagnostic, scope));
                    Box::new(children.chain(diagnostics))
                } else {
                    Box::new(children)
                }
            }
            Self::File(file) => file_items(file, detail),
            Self::Directory(directory) => {
                if let Some(file) = context
                    .edition
                    .and_then(|edition| directory.file_outline(edition))
                {
                    file_items(file, detail)
                } else {
                    Box::new(directory.children().map(Self::Directory))
                }
            }
            Self::Module(module) => module_items(module, context),
            Self::External(_) | Self::Diagnostic(..) => Box::new(std::iter::empty()),
        }
    }
}

fn file_items(file: &FileOutline, detail: DiagramDetail) -> Items<'_> {
    let children = file.roots().map(|node| Item::Outline {
        node,
        logical: false,
    });
    let diagnostics = visible_diagnostics(file, detail)
        .iter()
        .map(|diagnostic| Item::Diagnostic(diagnostic, DiagnosticScope::File));
    Box::new(children.chain(diagnostics))
}

fn visible_diagnostics(file: &FileOutline, detail: DiagramDetail) -> &[SyntaxDiagnostic] {
    if detail == DiagramDetail::Full {
        file.diagnostics()
    } else {
        &[]
    }
}

fn module_items<'a>(module: ModuleNode<'a>, context: ViewContext<'a>) -> Items<'a> {
    let modules = module.children().map(Item::Module);
    let active = module.activity() == ModuleActivity::Active
        && module.resolution() == ModuleResolution::Resolved;
    let Some(definition) = module.definition() else {
        return Box::new(modules);
    };
    let file = definition.outline;
    let (nodes, scope) = match module
        .declaration()
        .filter(|node| matches!(node.kind(), OutlineNodeKind::Module(ModuleForm::Inline)))
    {
        Some(node) => {
            let children: Box<dyn Iterator<Item = OutlineNode<'a>> + 'a> =
                Box::new(node.children());
            (children, DiagnosticScope::Section(Some(definition.span)))
        }
        None => {
            let roots: Box<dyn Iterator<Item = OutlineNode<'a>> + 'a> = Box::new(file.roots());
            (roots, DiagnosticScope::File)
        }
    };
    let declarations = active
        .then_some(nodes)
        .into_iter()
        .flatten()
        .map(|node| Item::Outline {
            node,
            logical: true,
        });
    let diagnostics = visible_diagnostics(file, context.detail)
        .iter()
        .map(move |diagnostic| Item::Diagnostic(diagnostic, scope));
    // 同树证据只对活动且具有定义的模块给出已确认外部库（external crate）。
    let external = context
        .dependencies
        .filter(|_| active)
        .and_then(|dependencies| dependencies.external_crates(module).ok())
        .into_iter()
        .flatten()
        .map(Item::External);
    // 每路最多挂起一项以判断原声明顺序。挂起项的子项和原文仍按需读取。
    let mut declarations = declarations.peekable();
    let mut modules = modules.peekable();
    let children = std::iter::from_fn(move || match (declarations.peek(), modules.peek()) {
        (Some(Item::Outline { node, .. }), Some(Item::Module(module))) => {
            let at = node.span().map_or(u32::MAX, |span| span.start_byte());
            let module_at = module
                .declaration()
                .and_then(|node| node.span())
                .map_or(u32::MAX, |span| span.start_byte());
            if at <= module_at {
                declarations.next()
            } else {
                modules.next()
            }
        }
        (Some(_), _) => declarations.next(),
        _ => modules.next(),
    });
    Box::new(children.chain(external).chain(diagnostics))
}

struct Line<'a> {
    output: &'a mut String,
    style: DiagramStyle,
    limit: usize,
}

impl fmt::Write for Line<'_> {
    fn write_str(&mut self, text: &str) -> fmt::Result {
        if text.len() > self.limit - self.output.len() {
            return Err(fmt::Error);
        }
        self.output.push_str(text);
        Ok(())
    }
}

impl Line<'_> {
    fn label(&mut self, text: &str) -> fmt::Result {
        // 原文和宿主标签共享一处转义。控制字符（control character）始终留在同一物理行。
        for character in text.chars() {
            match character {
                '\\' => self.write_str("\\\\")?,
                '\n' => self.write_str("\\n")?,
                '\r' => self.write_str("\\r")?,
                '\t' => self.write_str("\\t")?,
                c if c.is_control()
                    || matches!(c, '\u{061c}' | '\u{200e}'..='\u{200f}'
                    | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                    || (self.style == DiagramStyle::Ascii && !c.is_ascii()) =>
                {
                    write!(self, "\\u{{{:x}}}", u32::from(c))?;
                }
                c => self.write_char(c)?,
            }
        }
        Ok(())
    }

    fn position(&mut self, span: Option<SourceSpan>, detail: DiagramDetail) -> fmt::Result {
        if detail != DiagramDetail::Structure {
            if let Some(span) = span {
                let version = span.version();
                write!(
                    self,
                    " @{}:{}:{}..{}",
                    version.file_id,
                    version.revision,
                    span.start_byte(),
                    span.end_byte()
                )?;
            }
        }
        Ok(())
    }

    fn contents(&mut self, source: &SourceText, span: Option<SourceSpan>) -> fmt::Result {
        if let Some(raw) = span.and_then(|span| source.slice(span)) {
            self.write_str(" = ")?;
            self.label(raw)?;
        }
        Ok(())
    }

    fn state(
        &mut self,
        status: Option<FileContentStatus<'_>>,
        detail: DiagramDetail,
    ) -> fmt::Result {
        let state = match status {
            None => return Ok(()),
            Some(FileContentStatus::Declared) => "Declared",
            Some(FileContentStatus::Receiving { .. }) => "Receiving",
            Some(FileContentStatus::Published { .. }) => "Published",
            Some(FileContentStatus::InvalidUtf8 { .. }) => "InvalidUtf8",
            Some(FileContentStatus::Unavailable { .. }) => "Unavailable",
        };
        write!(self, " [{state}]")?;
        if let Some(FileContentStatus::Unavailable { reason, .. }) = status {
            if detail == DiagramDetail::Full {
                self.write_char(' ')?;
                self.label(reason)?;
            }
        }
        Ok(())
    }

    fn directory(&mut self, directory: DirectoryNode<'_>, detail: DiagramDetail) -> fmt::Result {
        let entry = directory.entry();
        let path = entry.path();
        let name = if detail == DiagramDetail::Structure {
            path.relative().rsplit('/').next().unwrap_or_default()
        } else {
            path.relative()
        };
        if name.is_empty() {
            write!(self, "root {}", path.root_id())?;
        } else {
            self.write_str(match entry {
                InventoryEntry::Directory { .. } => "directory ",
                InventoryEntry::File { .. } => "file ",
            })?;
            self.label(name)?;
        }
        let content = directory.content();
        if !name.is_empty() {
            write!(self, " [root {}]", path.root_id())?;
        }
        if let Some(source) = content.as_ref().and_then(|content| content.published) {
            self.position(source.span(0, source.text().len() as u32), detail)?;
        }
        self.state(content.map(|content| content.latest), detail)
    }

    fn module(&mut self, module: ModuleNode<'_>, detail: DiagramDetail) -> fmt::Result {
        self.write_str("mod ")?;
        let name = module.name().unwrap_or_else(|| {
            if module.parent().is_none() {
                "crate"
            } else {
                "<missing name>"
            }
        });
        self.label(name)?;
        if let Some(definition) = module.definition() {
            self.write_str(if self.style == DiagramStyle::Ascii {
                " -> "
            } else {
                " → "
            })?;
            self.label(definition.path.relative())?;
            write!(self, " [root {}]", definition.path.root_id())?;
            self.position(Some(definition.span), detail)?;
        } else if let Some(declaration) = module.declaration() {
            self.position(declaration.span(), detail)?;
        }
        write!(self, " [{:?}, ", module.activity())?;
        match module.resolution() {
            ModuleResolution::InvalidAttribute { span } => {
                self.write_str("InvalidAttribute")?;
                self.position(Some(span), detail)?;
            }
            resolution => write!(self, "{resolution:?}")?,
        }
        self.write_char(']')?;
        self.state(module.content().map(|content| content.latest), detail)?;
        if detail == DiagramDetail::Full {
            if let Some(declaration) = module.declaration() {
                self.contents(declaration.file().source(), declaration.signature_span())?;
            }
        }
        Ok(())
    }

    fn outline(&mut self, node: &OutlineNode<'_>, detail: DiagramDetail) -> fmt::Result {
        let (kind, path) = match node.kind() {
            OutlineNodeKind::Module(_) => ("mod", None),
            OutlineNodeKind::Function => ("fn", None),
            OutlineNodeKind::Struct => ("struct", None),
            OutlineNodeKind::Enum => ("enum", None),
            OutlineNodeKind::Union => ("union", None),
            OutlineNodeKind::Variant => ("variant", None),
            OutlineNodeKind::Field => ("field", None),
            OutlineNodeKind::Trait => ("trait", None),
            OutlineNodeKind::TraitAlias => ("trait alias", None),
            OutlineNodeKind::Impl { self_type_span, .. } => ("impl", self_type_span),
            OutlineNodeKind::TypeAlias => ("type", None),
            OutlineNodeKind::Const => ("const", None),
            OutlineNodeKind::Static => ("static", None),
            OutlineNodeKind::Use => ("use", None),
            OutlineNodeKind::UseTree { path_span, .. } => ("import", path_span),
            OutlineNodeKind::ExternCrate {
                crate_name_span, ..
            } => ("extern crate", crate_name_span),
            OutlineNodeKind::ExternBlock => ("extern", None),
            OutlineNodeKind::MacroDefinition => ("macro", None),
            OutlineNodeKind::MacroCall { path_span } => ("macro call", path_span),
            OutlineNodeKind::Block => ("block", None),
        };
        self.write_str(kind)?;
        let source = node.file().source();
        let name = match node.name() {
            OutlineName::Named { text, .. } => Some(text),
            OutlineName::Unnamed => path.and_then(|span| source.slice(span)),
            OutlineName::Missing => Some("<missing name>"),
        };
        if let Some(name) = name {
            self.write_char(' ')?;
            self.label(name)?;
        }
        self.position(node.span(), detail)?;
        if detail == DiagramDetail::Full {
            self.contents(source, node.signature_span())?;
        }
        Ok(())
    }

    fn item(&mut self, item: &Item<'_>, context: ViewContext<'_>, root: bool) -> fmt::Result {
        let detail = context.detail;
        match item {
            Item::Syntax(node) => {
                self.write_str(&node.kind_name())?;
                let span = node.span();
                self.position(span, detail)?;
                if detail == DiagramDetail::Full && node.is_token() {
                    self.contents(node.parsed().source(), span)?;
                }
            }
            Item::Outline { node, .. } => self.outline(node, detail)?,
            Item::File(file) => {
                self.write_str("file")?;
                let source = file.source();
                self.position(source.span(0, source.text().len() as u32), detail)?;
            }
            Item::Directory(directory) => self.directory(*directory, detail)?,
            Item::Module(module) => {
                self.module(*module, detail)?;
                if let Some(limit) = context.module_limit {
                    let (name, span) = match limit {
                        ModuleLimit::Files { at } => ("files", at),
                        ModuleLimit::Nodes { at } => ("nodes", at),
                        ModuleLimit::Candidates { at } => ("candidates", at),
                    };
                    let definition = module.definition().map(|definition| definition.span);
                    let declaration = module.declaration().and_then(|node| node.span());
                    if module.parent().is_none()
                        || DiagnosticScope::Section(definition).includes(span)
                        || DiagnosticScope::Section(declaration).includes(span)
                    {
                        write!(self, " [module limit {name}")?;
                        self.position(span, detail)?;
                        self.write_char(']')?;
                    } else if root {
                        // 上游仅发布整个构建的停止状态时，保留事实，不将它定位到当前选区。
                        write!(self, " [build limit {name}]")?;
                    }
                }
            }
            Item::External(external) => {
                let (label, name) = match external {
                    ExternalCrate::Package(name) => ("external package ", *name),
                    ExternalCrate::Toolchain(name) => ("external toolchain ", *name),
                };
                self.write_str(label)?;
                self.label(name)?;
            }
            Item::Diagnostic(diagnostic, _) => {
                self.write_str("diagnostic ")?;
                self.label(diagnostic.message())?;
                self.position(diagnostic.span(), detail)?;
            }
        }
        Ok(())
    }
}

struct Renderer<'a> {
    options: DiagramOptions,
    context: ViewContext<'a>,
    remaining: u32,
    result: TextDiagram,
}

impl<'a> Renderer<'a> {
    fn new(
        options: DiagramOptions,
        edition: Option<RustEdition>,
        dependencies: Option<&'a CrateDependencies<'a>>,
    ) -> Self {
        Self {
            options,
            context: ViewContext {
                edition,
                dependencies,
                detail: options.detail,
                module_limit: None,
            },
            remaining: options.max_elements,
            result: TextDiagram {
                text: String::new(),
                rows: 0,
                limit: None,
            },
        }
    }

    fn take(&mut self) -> bool {
        if self.remaining == 0 {
            self.result.limit = Some(DiagramLimit::Elements);
            return false;
        }
        self.remaining -= 1;
        true
    }

    fn write(&mut self, item: &Item<'a>, depth: usize) -> bool {
        if self.result.rows == self.options.max_rows {
            self.result.limit = Some(DiagramLimit::Rows);
            return false;
        }
        let start = self.result.text.len();
        let mut line = Line {
            output: &mut self.result.text,
            style: self.options.style,
            limit: self.options.max_bytes as usize,
        };
        let written = (|| {
            if depth > 0 {
                let (indent, branch) = match line.style {
                    DiagramStyle::Ascii => ("|  ", "|- "),
                    DiagramStyle::Utf8 => ("│  ", "├─ "),
                };
                for _ in 1..depth {
                    line.write_str(indent)?;
                }
                line.write_str(branch)?;
            }
            line.item(item, self.context, depth == 0)?;
            line.write_char('\n')
        })();
        // 字节不足时取消本行。之前的完整 UTF-8 文本（UTF-8 text）与行计数保持一致。
        if written.is_err() {
            self.result.text.truncate(start);
            self.result.limit = Some(DiagramLimit::Bytes);
            return false;
        }
        self.result.rows += 1;
        true
    }

    fn root(&mut self, item: Item<'a>, subtree: bool) -> bool {
        if !self.write(&item, 0) {
            return false;
        }
        if !subtree {
            return true;
        }
        let mut stack = vec![item.children(self.context, true)];
        while let Some(children) = stack.last_mut() {
            let Some(item) = children.next() else {
                stack.pop();
                continue;
            };
            if !self.take() {
                return false;
            }
            if !item.visible(self.context.detail) {
                continue;
            }
            let depth = stack.len();
            if depth > self.options.max_depth as usize {
                // 此层的下级深度相同。停止该迭代器后继续原父层的其它分支。
                self.result.limit = Some(DiagramLimit::Depth);
                stack.pop();
                continue;
            }
            if !self.write(&item, depth) {
                return false;
            }
            stack.push(item.children(self.context, false));
        }
        true
    }

    fn render<T>(
        mut self,
        roots: impl IntoIterator<Item = DiagramRoot<T>>,
        mut item: impl FnMut(T) -> Item<'a>,
    ) -> TextDiagram {
        for root in roots {
            if !self.take() {
                break;
            }
            let (value, subtree) = split_root(root);
            if !self.root(item(value), subtree) {
                break;
            }
        }
        self.result
    }
}

fn split_root<T>(root: DiagramRoot<T>) -> (T, bool) {
    match root {
        DiagramRoot::Node(value) => (value, false),
        DiagramRoot::Subtree(value) => (value, true),
    }
}

// tests/diagram.rs 从这些公开入口核对不相邻选区、真实作用域、预算及同树证据。
impl TextDiagram {
    fn syntax_inner<'a>(
        roots: impl IntoIterator<Item = DiagramRoot<SyntaxElement<'a>>>,
        options: DiagramOptions,
    ) -> Self {
        Renderer::new(options, None, None).render(roots, Item::Syntax)
    }

    fn outline_inner<'a>(
        roots: impl IntoIterator<Item = DiagramRoot<OutlineNode<'a>>>,
        options: DiagramOptions,
    ) -> Self {
        Renderer::new(options, None, None).render(roots, |node| Item::Outline {
            node,
            logical: false,
        })
    }

    fn file_outline_inner(file: &FileOutline, options: DiagramOptions) -> Self {
        Renderer::new(options, None, None).render([DiagramRoot::Subtree(file)], Item::File)
    }

    fn directory_inner<'a>(
        roots: impl IntoIterator<Item = DiagramRoot<DirectoryNode<'a>>>,
        edition: RustEdition,
        options: DiagramOptions,
    ) -> Self {
        Renderer::new(options, Some(edition), None).render(roots, Item::Directory)
    }

    fn modules_inner<'a>(
        tree: &'a ModuleTree<'a>,
        roots: impl IntoIterator<Item = DiagramRoot<ModuleNode<'a>>>,
        dependencies: Option<&'a CrateDependencies<'a>>,
        options: DiagramOptions,
    ) -> Result<Self, DiagramError> {
        if dependencies.is_some_and(|dependencies| !dependencies.is_for(tree)) {
            return Err(DiagramError::Dependencies);
        }
        let mut renderer = Renderer::new(options, None, dependencies);
        renderer.context.module_limit = tree.limit_reached();
        for (index, root) in roots.into_iter().enumerate() {
            if !renderer.take() {
                break;
            }
            let (module, subtree) = split_root(root);
            if module.index_in(tree).is_none() {
                return Err(DiagramError::Root(index));
            }
            if !renderer.root(Item::Module(module), subtree) {
                break;
            }
        }
        Ok(renderer.result)
    }
}

impl DiagramError {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Dependencies => formatter.write_str("外部库证据来自其它逻辑模块树"),
            Self::Root(index) => write!(formatter, "第 {index} 个选区根来自其它逻辑模块树"),
        }
    }
}
