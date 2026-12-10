//! 单文件大纲（file outline），从一次 Rust 解析提取可独立持有的声明、源码位置及诊断。
//!
//! 使用 `syntax` 功能开关（feature）启用本模块，并满足 [`crate::syntax`] 的构建条件。
//! 直接输入源码文本需要解析一次。已有解析结果（parse result）时，可以复用同次树。

use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use ra_ap_syntax::{SourceFile, SyntaxKind};

use crate::comments::index::{Comment, CommentIndex};
use crate::source::{SourceSpan, SourceText};
use crate::syntax::{
    ParseKey, ParsedFile, RustEdition, SyntaxDiagnostic, SyntaxElement, SyntaxLocation,
};

// 内部设计（internal design）。提取借用同次带类型的树并保存可识别的声明。
// 源码范围无法校验时保留条目，对应位置返回 None。大纲持有共享源码、独立记录、
// 同次诊断及注释索引（comment index）。文件根由 FileOutline 表示。
// 按源码顺序先加入上级，再加入其下级。文件内声明通过实际词法容器归属，
// 需要保存的嵌套块单独承接子项，同名条目按发现位置分别保存。将字段、变体、
// 关联项和组导入分支定位到其所属条目。宏的词元树（token tree）作为原文范围
// 使用。残缺声明可保留已确认的内容，名称未知、匿名和范围不可确认逐项表达。
//
// records 的合法索引决定 OutlineNode 的借用。每条记录的 parent 指向已经
// 加入的上级，或表示文件根。subtree_end 大于本条记录的索引且不超过总记录数。
// 直接访问同级时可跳过整个子树，访问所有下级时使用连续半开区间。
// attributes 开头至 file_attribute_end 存放文件属性。每条记录保存自己对应的
// 属性区间，区间内按源码顺序排列。属性区间和记录索引都只在所属大纲内解释。
// 所有内部字节范围的版本由 FileOutline::source 唯一确定。导出位置要经
// SourceText 校验。保存位置并按需借用文本，避免为名称及各片段分别存一份字符串。
//
// 以直接模块体或直接终结分号确定模块形式。恢复出的错误节点里的分号仍只是
// 残缺语法的原文证据。函数签名以实际函数体为边界，泛型中的块仍属于签名。
// 元组结构体字段列表后的 where 仍计入签名。宏定义的括号参数与主体按语法角色
// 分开，只有参数的编辑中声明仍可有签名位置。无法确认某项时保留其它证据。

type ByteRange = Range<u32>;

// @trace 1
/// 单文件大纲（file outline），共享完整原文并独立持有声明摘要和同次诊断。
///
/// 原先的解析结果可先释放。大纲保留自己的只读遍历（traversal）及源码读取能力。
pub struct FileOutline {
    source: Arc<SourceText>,
    key: ParseKey,
    diagnostics: Vec<SyntaxDiagnostic>,
    records: Vec<OutlineRecord>,
    attributes: Vec<ByteRange>,
    file_attribute_end: usize,
    comments: Arc<CommentIndex>,
}

// @trace 2
/// 大纲条目（outline node），只读借用所属 `FileOutline` 中的一个声明或容器。
///
/// 父子关系反映同一份文件内的语法归属。条目和它的迭代器（iterator）受大纲借用期限约束。
pub struct OutlineNode<'a> {
    outline: &'a FileOutline,
    index: usize,
}

struct OutlineRecord {
    parent: Option<usize>,
    subtree_end: usize,
    syntax_depth: usize,
    syntax_kind: SyntaxKind,
    span: Option<ByteRange>,
    name: OutlineNameRange,
    visibility: Option<ByteRange>,
    attributes: Range<usize>,
    signature: Option<ByteRange>,
    body: Option<ByteRange>,
    kind_fields: OutlineKindFields,
}

struct OutlineNameRange {
    // 名称范围经本文件校验后保存。没有范围时，missing 说明该处是否需要名称。
    span: Option<ByteRange>,
    missing: bool,
}

// 语法种类（syntax kind）决定适用字段。模块形式对应 MODULE，导入形式对应
// USE_TREE，特征别名（trait alias）对应 TRAIT 的别名语法。路径用于导入分支、
// 外部库声明及宏调用，别名用于导入分支和外部库声明。impl 的三个范围互相独立。
struct OutlineKindFields {
    module_form: Option<ModuleForm>,
    use_tree_form: Option<UseTreeForm>,
    trait_alias: bool,
    path: Option<ByteRange>,
    alias: Option<OutlineNameRange>,
    for_span: Option<ByteRange>,
    trait_span: Option<ByteRange>,
    self_type_span: Option<ByteRange>,
}

// @trace 3
/// 大纲名称（outline name），包含有名称、无名称及名称缺失三种已知情形。
#[non_exhaustive]
pub enum OutlineName<'a> {
    /// 可从原文借用且有有效源码位置（source span）的名称。
    Named {
        /// 原始拼写，含原始标识符（raw identifier）的 `r#` 前缀。
        text: &'a str,
        /// 原文中的名称范围。
        span: SourceSpan,
    },
    /// 该语法结构可以不带名称，例如 `const _` 或元组字段（tuple field）。
    Unnamed,
    /// 该结构需要名称，现有语法证据无法确认。
    Missing,
}

// @trace 4
/// 模块形式（module form），按源码中的独立语法证据确定。
#[non_exhaustive]
pub enum ModuleForm {
    /// 已识别到内联模块体（inline module body）。
    Inline,
    /// 已识别到外置模块声明的直接终结分号。
    OutOfLine,
    /// 模块体和直接终结分号均无法确认。
    Incomplete,
}

// @trace 5
/// 导入树形式（use tree form），保留每个分支实际写出的结构。
#[non_exhaustive]
pub enum UseTreeForm {
    /// 直接路径（path），可以带别名（alias）。
    Path,
    /// 用花括号表示的组导入（grouped import）。
    Group,
    /// 带 `*` 的通配导入（glob import）。
    Glob,
    /// 导入分支可以定位，但形式证据不足。
    Incomplete,
}

// @trace 6
/// 大纲条目种类（outline node kind）及适用的结构字段。
///
/// 任一可选源码位置（source span）为 `None` 时该位置不可用。对同一条目可继续读取其余字段。
#[non_exhaustive]
pub enum OutlineNodeKind<'a> {
    /// 模块（module），携带从语法确定的形式。
    Module(ModuleForm),
    /// 函数（function）、方法（method）或外部函数声明。
    Function,
    /// 结构体（struct）。
    Struct,
    /// 枚举（enum）。
    Enum,
    /// 联合体（union）。
    Union,
    /// 枚举变体（enum variant）。
    Variant,
    /// 命名字段（record field）或元组字段（tuple field）。
    Field,
    /// 特征（trait）定义。
    Trait,
    /// 特征别名（trait alias）。
    TraitAlias,
    /// 固有实现（inherent impl）或特征实现（trait impl）。
    Impl {
        /// 条目直接包含的 `for` 关键字的范围。
        for_span: Option<SourceSpan>,
        /// 已识别的特征（trait）范围。
        trait_span: Option<SourceSpan>,
        /// 已识别的实现目标类型（self type）范围。
        self_type_span: Option<SourceSpan>,
    },
    /// 类型别名（type alias）或关联类型（associated type）。
    TypeAlias,
    /// 常量（const）或关联常量（associated const）。
    Const,
    /// 静态项（static item）。
    Static,
    /// `use` 声明，导入树（use tree）作为子项读取。
    Use,
    /// 导入树（use tree）的一个分支。
    UseTree {
        /// 分支的路径、分组、通配或残缺形式。
        form: UseTreeForm,
        /// 本分支明确书写的路径（path）或路径前缀。
        path_span: Option<SourceSpan>,
        /// 有 `as` 的别名（alias）状态。`None` 表示没有识别到别名部分。
        alias: Option<OutlineName<'a>>,
    },
    /// `extern crate` 声明。
    ExternCrate {
        /// 原外部库名称（crate name）的源码位置。
        crate_name_span: Option<SourceSpan>,
        /// 有 `as` 的别名（alias）状态。`None` 表示没有识别到别名部分。
        alias: Option<OutlineName<'a>>,
    },
    /// 外部项块（extern block）。
    ExternBlock,
    /// 宏定义（macro definition）。
    MacroDefinition,
    /// 宏调用（macro call）。
    MacroCall {
        /// 已识别的宏路径（macro path）的范围。
        path_span: Option<SourceSpan>,
    },
    /// 带有需要保留子项的嵌套块作用域（block scope）。
    Block,
}

// @trace 7
/// 大纲关联错误（outline link error），指出无法核对对应语法节点的原因。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OutlineLinkError {
    /// 文件版本（file version）或 Rust 版本（edition）有差异。
    ParseKeyMismatch {
        /// 大纲的解析键（parse key）。
        expected: ParseKey,
        /// 查询传入的解析键（parse key）。
        actual: ParseKey,
    },
    /// 解析键相同，两个结果各自引用不同的源码文本（source text）对象。
    SourceMismatch,
    /// 可验证的非空范围或确切语法节点不可用。
    NodeUnavailable,
}

impl fmt::Display for OutlineLinkError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        format_link_error_inner(self, formatter)
    }
}

impl std::error::Error for OutlineLinkError {}

impl FileOutline {
    // @trace 8
    /// 按 Rust 版本（edition）同步解析一份完整源码，再提取单文件大纲（file outline）。
    ///
    /// 可恢复的语法错误随诊断返回，能够识别的声明仍可遍历。空文件的条目遍历为空。
    /// 本次解析在调用线程完成，资源边界和恐慌（panic）条件沿用 [`ParsedFile::parse`]。
    pub fn parse(source: Arc<SourceText>, edition: RustEdition) -> Self {
        let parsed = ParsedFile::parse(source, edition);
        Self::from_parsed(&parsed)
    }

    // @trace 9
    /// 共享现有结果的原文，并从同次不可变语法树取得声明及注释归属（comment ownership）。
    ///
    /// 同次语法诊断复制一次。结果独立拥有摘要及诊断，`parsed` 的借用可在调用返回后结束。
    /// 在调用线程同步遍历语法结构及词元（token），保存确认的声明和注释索引（comment index）。
    pub fn from_parsed(parsed: &ParsedFile) -> Self {
        Self::from_parsed_with_comments(parsed, CommentIndex::from_syntax(parsed))
    }

    // 组合构建从同一次解析取得注释索引（comment index），并把所有权共享给大纲。
    pub(crate) fn from_parsed_with_comments(parsed: &ParsedFile, comments: Arc<CommentIndex>) -> Self {
        let key = parsed.key();
        debug_assert_eq!(comments.key(), key);
        debug_assert!(std::ptr::eq(comments.source(), parsed.source()));
        let (source, tree, diagnostics) = parsed.outline_input();
        let (records, attributes, file_attribute_end) = extract_inner(&source, &tree);
        Self {
            source,
            key,
            diagnostics,
            records,
            attributes,
            file_attribute_end,
            comments,
        }
    }

    /// 读取对应的解析键（parse key），含文件版本和 Rust 版本（edition）。
    pub fn key(&self) -> ParseKey {
        self.key
    }

    /// 借用构造此大纲时所用的原始源码文本（source text）。
    pub fn source(&self) -> &SourceText {
        &self.source
    }

    /// 按原解析顺序借用语法诊断（syntax diagnostic）。空切片表示该次解析无诊断。
    pub fn diagnostics(&self) -> &[SyntaxDiagnostic] {
        &self.diagnostics
    }

    // @trace 10
    /// 按源码顺序遍历直接隶属本文件的顶层条目。
    pub fn roots(&self) -> impl Iterator<Item = OutlineNode<'_>> + '_ {
        direct_children_inner(self, 0..self.records.len())
    }

    /// 遍历文件中全部大纲条目，先访问上级，再按源码顺序访问其下级。
    pub fn nodes(&self) -> impl Iterator<Item = OutlineNode<'_>> + '_ {
        nodes_inner(self, 0..self.records.len())
    }

    /// 按源码顺序读取文件根的显式属性（attribute）范围。
    pub fn attributes(&self) -> impl Iterator<Item = SourceSpan> + '_ {
        attributes_inner(self.source(), &self.attributes[..self.file_attribute_end])
    }

    // @trace 11
    /// 用同一共享源码和 Rust 版本（edition）显式重建一份独立的解析结果。
    ///
    /// 已持有匹配的 `ParsedFile` 时，可以直接用 [`OutlineNode::syntax`]。
    /// 此调用执行整文件解析，沿用 [`ParsedFile::parse`] 的资源及恐慌（panic）边界。
    pub fn parse_syntax(&self) -> ParsedFile {
        ParsedFile::parse(Arc::clone(&self.source), self.key.edition)
    }

    // 调用方先核对解析键及源码对象。这里只查与完整语法位置等同的条目。
    pub(crate) fn node_at_location(&self, location: SyntaxLocation) -> Option<OutlineNode<'_>> {
        node_at_location_inner(self, location)
    }

    // 源码范围在实际大纲树中向上找到最小包围条目。
    pub(crate) fn containing_node(&self, span: SourceSpan) -> Option<OutlineNode<'_>> {
        containing_node_inner(self, span)
    }
}

impl<'a> OutlineNode<'a> {
    pub(crate) fn file(&self) -> &'a FileOutline {
        self.outline
    }

    // 只在原大纲对象内解释该位置，用于校验明确的跨版本映射。
    pub(crate) fn index_in(&self, file: &FileOutline) -> Option<usize> {
        std::ptr::eq(self.outline, file).then_some(self.index)
    }

    pub(crate) fn location(&self) -> Option<SyntaxLocation> {
        outline_location_inner(self)
    }

    /// 读取此条目在所属 [`FileOutline`] 中从零开始的索引（index）。
    ///
    /// 索引与 [`FileOutline::nodes`] 的遍历序号一致，适用范围为这份大纲。
    /// 调用只复制一个整数，耗时和额外空间均为 `O(1)`，无副作用。
    pub fn index(&self) -> usize {
        self.index
    }

    // @trace 12
    /// 读取条目的整体源码位置（source span）。不可核验时返回 `None`。
    pub fn span(&self) -> Option<SourceSpan> {
        span_inner(self.outline.source(), self.record().span.as_ref())
    }

    /// 读取直接上级大纲条目。文件顶层条目返回 `None`。
    pub fn parent(&self) -> Option<OutlineNode<'a>> {
        parent_inner(self.outline, self.record().parent)
    }

    /// 按源码顺序遍历直接下级。叶条目返回空迭代器（iterator）。
    pub fn children(&self) -> impl Iterator<Item = OutlineNode<'a>> + 'a {
        direct_children_inner(self.outline, self.index + 1..self.record().subtree_end)
    }

    /// 遍历严格位于本条目下的所有条目，先访问上级，再按源码顺序访问其下级。
    pub fn descendants(&self) -> impl Iterator<Item = OutlineNode<'a>> + 'a {
        nodes_inner(self.outline, self.index + 1..self.record().subtree_end)
    }

    /// 读取大纲条目种类（outline node kind）和适用字段。源码位置（source span）可用于读取原文。
    pub fn kind(&self) -> OutlineNodeKind<'a> {
        let record = self.record();
        kind_inner(
            self.outline.source(),
            record.syntax_kind,
            &record.kind_fields,
        )
    }

    /// 读取名称状态。存在的原始名称借用大纲持有的原文。
    pub fn name(&self) -> OutlineName<'a> {
        name_inner(self.outline.source(), &self.record().name)
    }

    /// 读取明确写出的可见性（visibility）范围。没有已确认的显式可见性时返回 `None`。
    pub fn visibility_span(&self) -> Option<SourceSpan> {
        span_inner(self.outline.source(), self.record().visibility.as_ref())
    }

    /// 按源码顺序读取归属本条目的显式属性（attribute）范围。
    pub fn attributes(&self) -> impl Iterator<Item = SourceSpan> + 'a {
        attributes_inner(
            self.outline.source(),
            &self.outline.attributes[self.record().attributes.clone()],
        )
    }

    /// 按源码顺序读取确切归属本条目的注释（comment）。
    ///
    /// 注释在生成大纲时从同次具体语法树（CST）绑定。没有确切归属本条目的注释时，
    /// 返回空迭代器（iterator）。读取只借用大纲已有的记录和原文。
    pub fn comments(&self) -> impl ExactSizeIterator<Item = Comment<'a>> + 'a {
        // 同源范围和原文借用由 tests/comments.rs 的 test_outline_nodes_borrow_attached_comments 核对。
        self.outline.comments.for_location(self.location())
    }

    /// 读取原始声明签名（signature）的范围。
    ///
    /// 起点越过前置属性（attribute）和注释（comment）。范围保留泛型及 `where`，
    /// 止于语法已识别的主体或终结分号之前。元组结构体（tuple struct）的字段列表及
    /// 后续 `where` 共属签名。无适用的已确认范围时返回 `None`。
    pub fn signature_span(&self) -> Option<SourceSpan> {
        span_inner(self.outline.source(), self.record().signature.as_ref())
    }

    /// 读取语法可确认的主体（body）的原始范围。
    ///
    /// 范围含已识别的内容定界符。常量和静态项读取其初始化表达式。
    /// 无适用的已确认范围时返回 `None`。
    pub fn body_span(&self) -> Option<SourceSpan> {
        span_inner(self.outline.source(), self.record().body.as_ref())
    }

    // @trace 13
    /// 从匹配的解析结果按需读取本条目对应的语法元素（syntax element）。
    ///
    /// 解析键和共享源码文本（source text）的对象身份必须匹配。查询复用传入的树，在当前
    /// 线程同步完成。需要重建时，使用 [`FileOutline::parse_syntax`] 显式取得可复用的树。
    /// 返回确切节点的只读元素，受 `parsed` 的借用期限约束并在取得它的线程读取。
    ///
    /// # 错误（Errors）
    ///
    /// 依次检查解析键、源码对象和节点位置，返回 [`OutlineLinkError`] 中相应错误。
    pub fn syntax<'tree>(
        &self,
        parsed: &'tree ParsedFile,
    ) -> Result<SyntaxElement<'tree>, OutlineLinkError> {
        let record = self.record();
        let span = link_span_inner(
            (self.outline.key(), self.outline.source()),
            (parsed.key(), parsed.source()),
            record.span.as_ref(),
        )?;
        parsed
            .node_at(span, record.syntax_depth, record.syntax_kind)
            .ok_or(OutlineLinkError::NodeUnavailable)
    }

    fn record(&self) -> &'a OutlineRecord {
        &self.outline.records[self.index]
    }
}

include!("outline_inner.rs");
