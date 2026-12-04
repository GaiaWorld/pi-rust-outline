//! 从原语法读取源码引用（source reference），并按编译实例查询宿主提供的外部库依赖及生成源码。

use crate::inventory::VirtualPath;
use crate::module_tree::{ModuleNode, ModuleTree};
use crate::outline::{FileOutline, OutlineNode};
use crate::source::{SourceSpan, SourceText};
use crate::syntax::{ParseKey, ParsedFile, SyntaxElement, SyntaxLocation};
use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

// @trace 1
/// 源码引用（source reference）的 Rust 语法角色。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReferenceKind {
    /// 一条导入叶分支。重导出表示 `use` 带有显式可见性（visibility）。
    Use {
        /// 是否带有显式可见性。
        reexport: bool,
        /// 是否为通配导入（glob import）。
        glob: bool,
    },
    /// 外部库声明，含可由宿主判为本地的 `extern crate self`。
    ExternCrate,
    /// 类型（type）位置中的路径。
    TypePath,
    /// 表达式、模式（pattern）或其它值位置的路径。
    ValuePath,
    /// 方法调用（method call）中的方法名称。
    MethodCall,
    /// 属性（attribute）的路径。
    AttributePath,
    /// 宏调用（macro invocation）及其出现的位置。
    MacroCall(ExpansionFragment),
}

// @trace 2
/// 同一份已解析原文的源码引用（source reference）索引。
///
/// 仅保存原始位置及语法角色。按源码顺序读取，一个分组导入的每个叶独立记录。
pub struct FileReferences {
    source: Arc<SourceText>,
    key: ParseKey,
    fragment: Option<(SourceSpan, ExpansionFragment)>,
    records: Vec<ReferenceRecord>,
    scopes: BTreeMap<Option<(u32, u32)>, Vec<usize>>,
}

struct ReferenceRecord {
    location: SyntaxLocation,
    kind: ReferenceKind,
    parts: Vec<SourceSpan>,
    head: Option<SourceSpan>,
    alias: Option<SourceSpan>,
    lexical_block: Option<SourceSpan>,
    recovered: bool,
}

// @trace 3
/// 借用某份文件引用索引（index）中的一条记录。
#[derive(Clone, Copy)]
pub struct SourceReference<'a> {
    file: &'a FileReferences,
    index: usize,
}

// @trace 4
/// Cargo 声明中的依赖类别（dependency kind）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DependencyKind {
    /// 普通依赖。
    Normal,
    /// 开发依赖。
    Development,
    /// 构建依赖。
    Build,
}

// @trace 5
/// 由宿主（host）传入的一条 Cargo 声明及可选解析结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CargoDependency<'a> {
    /// 清单中的软件包（package）名。
    pub package: &'a str,
    /// 调用方可见的别名（alias）。
    pub alias: &'a str,
    /// 此实例实际解析到的软件包标识（package ID）。
    pub package_id: Option<&'a str>,
    /// Cargo 的目标条件或目标三元组（target triple）。
    pub target: Option<&'a str>,
    /// 宿主提供的软件包来源（package source）。
    pub source: Option<&'a str>,
    /// 依赖类别。
    pub kind: DependencyKind,
}

// @trace 6
/// 已由宿主确认的第一层外部库身份。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum ExternalCrate<'a> {
    /// Cargo 或宿主当次解析的软件包（package）标识。
    Package(&'a str),
    /// 工具链（toolchain）提供的库名。
    Toolchain(&'a str),
}

/// 宿主对该源码引用提供的有效名称绑定（name binding）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ReferenceBinding<'a> {
    /// 已确认属于当前编译实例的本地名称。
    Local,
    /// 已确认直接到达指定外部库。
    External(ExternalCrate<'a>),
}

// @trace 7
/// 宿主对一个模块实例（module instance）中的某个源码引用提供的证据。
#[derive(Clone, Copy)]
pub struct DependencyEvidence<'a> {
    /// 此次编译中使用该引用的模块实例。
    pub module: ModuleNode<'a>,
    /// 原始源码引用。
    pub reference: SourceReference<'a>,
    /// 生成引用对应的原调用。普通源码引用为 `None`。
    pub expansion: Option<SourceReference<'a>>,
    /// 已确认的名称绑定。
    pub binding: ReferenceBinding<'a>,
    /// 证据来源，不能为空。
    pub origin: &'a str,
}

/// 一个可读源码引用及其可用的名称解析（name resolution）。
#[derive(Clone, Copy)]
pub struct ResolvedReference<'a> {
    /// 原始源码引用。
    pub reference: SourceReference<'a>,
    /// 生成引用对应的原调用。普通源码引用为 `None`。
    pub expansion: Option<SourceReference<'a>>,
    /// 宿主确认的本地或外部库绑定。
    pub binding: Option<ReferenceBinding<'a>>,
    /// 有绑定时的证据来源。
    pub origin: Option<&'a str>,
}

// @trace 8
/// 宏调用（macro invocation）使用的语法片段（fragment）类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ExpansionFragment {
    /// 文件、模块、特征（trait）或实现中的项。
    Items,
    /// 表达式或函数体内的调用语句。
    Expression,
    /// 其余语法位置，例如类型或模式（pattern）。
    Other,
}

/// 生成范围与原调用范围之间的一段可选源码映射（source map）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ExpansionMapping {
    /// 生成位置，须在生成片段内。
    pub generated: SourceSpan,
    /// 原调用中的位置，须在该调用的范围内。
    pub original: SourceSpan,
}

/// 由宿主提供的一次宏展开（macro expansion）证据。
///
/// 生成原文须为同次目录捕获中已发布的源码。调用方可提供生成文件的全部范围或其中一段。
#[derive(Clone, Copy)]
pub struct ExpansionEvidence<'a> {
    /// 此次编译中展开的模块实例。
    pub module: ModuleNode<'a>,
    /// 原宏调用或由宿主确认产生内容的属性（attribute）。
    pub call: SourceReference<'a>,
    /// 登记的生成文件路径。
    pub generated_path: &'a VirtualPath,
    /// 该次捕获中已发布的同一原文。
    pub generated_source: &'a SourceText,
    /// 已生成片段的范围。
    pub generated_span: SourceSpan,
    /// 调用所处语法片段类别。
    pub fragment: ExpansionFragment,
    /// 按调用上下文建立且覆盖此生成片段的引用索引，可省略。
    pub references: Option<&'a FileReferences>,
    /// 调用位置信息可得时的源码映射（source map）。
    pub mappings: &'a [ExpansionMapping],
    /// 证据来源，不能为空。
    pub origin: &'a str,
}

/// 宿主报告完成检查的源码范围，也允许其中没有确认的绑定。
#[derive(Clone, Copy)]
pub struct EvidenceCoverage<'a> {
    /// 此次编译中已检查的模块实例。
    pub module: ModuleNode<'a>,
    /// 生成范围所对应的原调用。普通源码范围为 `None`。
    pub expansion: Option<SourceReference<'a>>,
    /// 在原定义或生成片段内的已检查源码范围。
    pub span: SourceSpan,
    /// 证据来源，不能为空。
    pub origin: &'a str,
}

/// 本次构建生成的已登记文件，例如构建脚本（build script）的产物。
#[derive(Clone, Copy)]
pub struct GeneratedFileEvidence<'a> {
    /// 已登记的虚拟路径（virtual path）。
    pub path: &'a VirtualPath,
    /// 该次捕获中已发布的同一原文。
    pub source: &'a SourceText,
    /// 宿主提供的产物来源，不能为空。
    pub origin: &'a str,
}

/// 编译实例通过宿主（host）可选提供的证据。默认各组均为空。
#[derive(Clone, Copy, Default)]
pub struct DependencyFacts<'a, 'input> {
    /// 在实际源码中确认的名称绑定。
    pub bindings: &'input [DependencyEvidence<'a>],
    /// 整个文件或部分范围的检查记录。
    pub coverage: &'input [EvidenceCoverage<'a>],
    /// 由宏调用或属性产生的源码片段。
    pub expansions: &'input [ExpansionEvidence<'a>],
    /// 本次构建生成的已登记文件。
    pub generated_files: &'input [GeneratedFileEvidence<'a>],
}

// 内部设计（internal design）。
// 捕获先核声明和目录的已发布对象，经 ModuleTree::published_source 确认原文、
// VirtualPath 和构建版本。碎片索引只可随其展开使用，已生成完整文件可另外登记。
// 按展开、绑定、覆盖顺序校验所有下标。ModuleNode::index_in 核对实际树，接着
// 只接受已激活且解析完成的模块。普通项的激活和语义归属由宿主证据确认。
// 每个普通引用归最近内联模块主体或定义根。生成引用按原调用区分独立展开实例。
// 用确切索引所在对象和下标校验引用。相同绑定或展开保留首条，冲突返回双方下标。
// 全部合法后才交付查询。失败只释放本次数据，未触及原树和已发布原文。

// @trace 9
/// 一个逻辑模块树（logical module tree）的只读证据和查询。
///
/// 多个目标可共用同一份逐文件引用。宿主证据适用于创建本结果时传入的树。
pub struct CrateDependencies<'a> {
    tree: &'a ModuleTree<'a>,
    declarations: &'a [CargoDependency<'a>],
    files: BTreeMap<u64, &'a FileReferences>,
    bindings: BTreeMap<(usize, Option<usize>, usize), (ReferenceBinding<'a>, &'a str, usize)>,
    external: BTreeMap<usize, BTreeMap<ExternalCrate<'a>, Vec<(Option<usize>, usize)>>>,
    expansions: BTreeMap<(usize, usize), (ExpansionEvidence<'a>, usize)>,
    coverage: BTreeMap<usize, Vec<EvidenceCoverage<'a>>>,
    generated_files: BTreeMap<u64, GeneratedFileEvidence<'a>>,
}

// @trace 10
/// 无法建立或查询编译实例证据的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DependencyError {
    /// Cargo 声明的软件包、别名或已提交的身份为空。
    Declaration(usize),
    /// 同一文件标识提供多份引用索引。
    DuplicateFile(u64),
    /// 引用索引未使用此编译实例的已发布原文与 Rust 版本（edition）。
    FileSource(u64),
    /// 模块来自其它树、已知失活或无定义。
    Module,
    /// 引用不属于此模块的源及范围，或尚未登记该文件的引用索引。
    Reference,
    /// 绑定记录的模块、引用、身份、证据来源或语法恢复状态无效。
    Binding(usize),
    /// 两条绑定记录对同一引用给出不同的绑定。
    BindingConflict {
        /// 首条记录的输入下标。
        first: usize,
        /// 冲突记录的输入下标。
        second: usize,
    },
    /// 已检查范围、模块、生成片段或证据来源无效。
    Coverage(usize),
    /// 指定生成文件在当前捕获中不可用或来源为空。
    GeneratedFile(usize),
    /// 展开记录的调用、语法片段、生成原文、映射或证据来源无效。
    Expansion(usize),
    /// 对同一宏调用提交两份不同展开。
    ExpansionConflict {
        /// 首条记录的输入下标。
        first: usize,
        /// 冲突记录的输入下标。
        second: usize,
    },
}

impl FileReferences {
    // @trace 11
    /// 从已存在的具体语法树（CST）读取源码引用。
    pub fn from_syntax(parsed: &ParsedFile) -> Self {
        Self::from_syntax_inner(parsed)
    }

    /// 由独立大纲使用同一原文重建具体语法树并读取源码引用。
    pub fn from_outline(outline: &FileOutline) -> Self {
        Self::from_outline_inner(outline)
    }

    /// 从生成片段的原文读取项（item）或表达式（expression）中的引用。
    ///
    /// `span` 必须是同版本的有效 UTF-8 字节范围。位置仍相对于原文件。
    /// `Other` 不带可选择的解析入口，返回 `None`。
    /// 语法恢复（error recovery）可以返回空索引，也可保留恢复位置中的引用。
    /// 恢复标记覆盖其所属的错误节点，带标记的引用不可作为确认绑定。
    /// 资源和上游断言边界沿用 [`ParsedFile::parse`]。
    pub fn from_fragment(
        source: Arc<SourceText>,
        span: SourceSpan,
        edition: crate::syntax::RustEdition,
        fragment: ExpansionFragment,
    ) -> Option<Self> {
        Self::from_fragment_inner(source, span, edition, fragment)
    }

    /// 读取所用解析键（parse key）。
    pub fn key(&self) -> ParseKey {
        self.key
    }

    /// 借用同源原文。
    pub fn source(&self) -> &SourceText {
        &self.source
    }

    /// 按源码顺序迭代本文件的全部引用。
    pub fn references(&self) -> impl Iterator<Item = SourceReference<'_>> + '_ {
        self.references_inner()
    }

    /// 查询同源语法元素包含的引用。词元本身无下级引用。来源不符时返回 `None`。
    pub fn in_syntax(
        &self,
        element: &SyntaxElement<'_>,
    ) -> Option<impl Iterator<Item = SourceReference<'_>> + '_> {
        self.in_syntax_inner(element)
    }

    /// 查询同源大纲条目范围内的引用。来源不符时返回 `None`。
    pub fn in_outline(
        &self,
        node: &OutlineNode<'_>,
    ) -> Option<impl Iterator<Item = SourceReference<'_>> + '_> {
        self.in_outline_inner(node)
    }
}

impl<'a> SourceReference<'a> {
    // @trace 12
    /// 读取该引用的语法角色。
    pub fn kind(&self) -> ReferenceKind {
        self.kind_inner()
    }

    /// 读取该引用所用的确切语法节点位置。
    pub fn span(&self) -> SourceSpan {
        self.span_inner()
    }

    /// 按路径次序借用各原文范围，分组导入可对应不连续的源码。
    pub fn path_parts(&self) -> &'a [SourceSpan] {
        self.path_parts_inner()
    }

    /// 首段可用名称的位置。限定的类型锚点（qualified type anchor）可没有名称。
    pub fn head(&self) -> Option<SourceSpan> {
        self.head_inner()
    }

    /// 读取显式别名（alias）的原文位置。
    pub fn alias(&self) -> Option<SourceSpan> {
        self.alias_inner()
    }

    /// 最近的块作用域（block scope），有合法范围时可读。
    pub fn lexical_block(&self) -> Option<SourceSpan> {
        self.lexical_block_inner()
    }

    /// 引用是否位于恢复结构内或本身缺少必须的路径组成。
    pub fn recovered(&self) -> bool {
        self.recovered_inner()
    }

    /// 获取原索引及同源原文。
    pub fn file(&self) -> &'a FileReferences {
        self.file
    }

    /// 在同源整文件解析中精确定位引用的语法节点。独立片段提供其原文件字节位置。
    pub fn syntax<'parsed>(&self, parsed: &'parsed ParsedFile) -> Option<SyntaxElement<'parsed>> {
        self.syntax_inner(parsed)
    }
}

impl<'a> CrateDependencies<'a> {
    // @trace 13
    /// 依次接受所给声明、源码引用索引、生成文件、展开、绑定和已检查范围。
    ///
    /// 核对树、文件身份、语法位置与证据来源，全部通过才返回结果。对于同一引用的相同绑定
    /// 或同一调用的相同展开会保留首条来源。展开的“相同”由生成位置、片段种类、映射内容和
    /// 引用索引身份确定。两条记录须同时省略索引，或同时借用同一个索引对象。
    /// 未给出的文件和证据仍可独立读取逻辑模块树，不运行外部程序。
    pub fn capture(
        tree: &'a ModuleTree<'a>,
        declarations: &'a [CargoDependency<'a>],
        files: impl IntoIterator<Item = &'a FileReferences>,
        facts: DependencyFacts<'a, '_>,
    ) -> Result<Self, DependencyError> {
        Self::capture_inner(tree, declarations, files, facts)
    }

    // 仅用于拒绝其它编译实例的生成证据。两份树可以拥有同名模块和同版原文。
    pub(crate) fn is_for(&self, tree: &ModuleTree<'_>) -> bool {
        std::ptr::eq(self.tree, tree)
    }

    /// 读取所有已声明依赖，包括没有任何已确认源码引用的依赖。
    pub fn declarations(&self) -> &'a [CargoDependency<'a>] {
        self.declarations
    }

    /// 按源码顺序读取该模块定义中的引用及各自可用的绑定，嵌套模块独立读取。
    pub fn references(
        &self,
        module: ModuleNode<'_>,
    ) -> Result<impl Iterator<Item = ResolvedReference<'a>> + '_, DependencyError> {
        self.references_inner(module)
    }

    /// 以身份排序列出此模块中已确认的直接外部库。
    pub fn external_crates(
        &self,
        module: ModuleNode<'_>,
    ) -> Result<impl Iterator<Item = ExternalCrate<'a>> + '_, DependencyError> {
        self.external_crates_inner(module)
    }

    /// 从同一模块及指定外部库读取确认过的引用。
    pub fn references_to(
        &self,
        module: ModuleNode<'_>,
        external: ExternalCrate<'a>,
    ) -> Result<impl Iterator<Item = ResolvedReference<'a>> + '_, DependencyError> {
        self.references_to_inner(module, external)
    }

    /// 在指定原文与调用上下文中核对同一引用后取得可用的确认绑定。
    ///
    /// 查询普通文件的引用时传入 `expansion: None`。实际引用尚无绑定可返回 `Ok(None)`。
    pub fn binding(
        &self,
        module: ModuleNode<'_>,
        reference: SourceReference<'_>,
        expansion: Option<SourceReference<'_>>,
    ) -> Result<Option<ResolvedReference<'a>>, DependencyError> {
        self.binding_inner(module, reference, expansion)
    }

    /// 按宿主提交顺序读取该模块已检查的范围。未提交的范围保持未知。
    pub fn coverage(
        &self,
        module: ModuleNode<'_>,
    ) -> Result<impl Iterator<Item = EvidenceCoverage<'a>> + '_, DependencyError> {
        self.coverage_inner(module)
    }

    /// 按文件标识迭代（iteration）已确认的构建生成文件。重复提交保留首条来源。
    pub fn generated_files(&self) -> impl Iterator<Item = GeneratedFileEvidence<'a>> + '_ {
        self.generated_files_inner()
    }

    /// 从指定展开读取已索引的生成源码引用。没有展开或展开未附索引时返回 `Ok(None)`。
    ///
    /// 生成索引由该调用决定使用项或表达式的解析。范围和来源可从 [`Self::expansion`] 借用。
    pub fn references_in_expansion(
        &self,
        module: ModuleNode<'_>,
        call: SourceReference<'_>,
    ) -> Result<Option<impl Iterator<Item = ResolvedReference<'a>> + '_>, DependencyError> {
        self.references_in_expansion_inner(module, call)
    }

    /// 读取宏调用或属性的可用生成来源。合格的调用尚无证据时返回 `Ok(None)`。
    pub fn expansion(
        &self,
        module: ModuleNode<'_>,
        call: SourceReference<'_>,
    ) -> Result<Option<ExpansionEvidence<'a>>, DependencyError> {
        self.expansion_inner(module, call)
    }
}

impl fmt::Display for DependencyError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(formatter)
    }
}

impl std::error::Error for DependencyError {}

include!("dependencies_inner.rs");
