//! 从同源语法视图读取 Rust 注释（comment），按需同步验证及提取正文。
//!
//! 使用 `syntax` 功能开关（feature）及 [`crate::syntax`] 的编译配置。
//! 回调（callback）仅在显式构造或提取操作中执行。读取原文和定位结果是只读操作。

use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;
use std::sync::Arc;

use crate::outline::{FileOutline, OutlineNode};
use crate::source::{SourceSpan, SourceText};
use crate::syntax::{ParseKey, ParsedFile, RustEdition, SyntaxElement, SyntaxLocation};

// 内部设计（internal design）。索引共享一份有效原文，词元按源码位置递增。
// CommentRecord 保存完整词元、正文、词法父项及可判定的归属。源文件及其 Rust
// 版本固定。归属用确切范围、深度和种类区分同范围节点。仅相同解析键和原文对象
// 可用于跨视图查询，原树只在建索引或定位时短期借用。
// 原分组由相邻、同属并且方向相同的文档词元组成，普通词元各自成组。选择先核对
// 来源并裁剪原组，再逐组核对 Rust 规则。有效组执行启用的内置规则和同步回调。
// 在返回后校验片段与诊断所属范围，先检查记录量，再检查输出字节。整组一起
// 提交，失败、超预算或取消不提交当组内容。各状态保留首个相应原因和原文位置。
// 报告共享注释索引，另外保存独立文本、片段位置和归属索引。返回后读取不触发回调。

// @trace 1
/// 注释种类（comment kind），区分形状及 Rust 文档注释（doc comment）方向。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CommentKind {
    /// 普通行注释（ordinary line comment）。
    Line,
    /// 普通块注释（ordinary block comment）。
    Block,
    /// 外层行文档注释（outer line doc comment）。
    OuterLineDoc,
    /// 内层行文档注释（inner line doc comment）。
    InnerLineDoc,
    /// 外层块文档注释（outer block doc comment）。
    OuterBlockDoc,
    /// 内层块文档注释（inner block doc comment）。
    InnerBlockDoc,
}

/// 注释问题（comment issue），指出未交给自定义回调（callback）的 Rust 方面原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CommentIssue {
    /// 解析器（parser）的词元范围内无法确认这是一条完整的 Rust 注释词元。
    InvalidToken,
    /// 词法分析器（lexer）发现嵌套块未闭合。
    UnterminatedBlock,
    /// 文档注释（doc comment）含有未经 CRLF 配对的回车符（bare CR）。
    BareCarriageReturn,
    /// 此文档注释的位置不能接受对应的属性（attribute）。
    InvalidDocPlacement,
    /// 未展开或恢复后的结构中，无法证实 Rust 文档归属。
    UnresolvedDocPlacement,
}

/// 注释归属（comment ownership）的证据。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CommentOwnership {
    /// Rust 文档位置可确定的属性目标。词元本身是否有效由 `issue` 另行说明。
    RustDoc,
    /// 普通注释的具体语法树（CST）直接父项。
    Lexical,
    /// 独占行的设计标记对紧随类型或函数声明的关联。
    AdjacentDeclaration,
}

/// 注释定位错误（comment lookup error），用于区分输入身份与节点可用性。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CommentLookupError {
    /// 文件版本（file version）或 Rust 版本（edition）不同。
    ParseKeyMismatch,
    /// 共享源码文本（source text）对象不同。
    SourceMismatch,
    /// 给定范围不是此文件的有效 UTF-8 位置。
    InvalidRange,
    /// 当前资料无法确认确切所属语法节点（syntax node）。
    OwnerUnavailable,
    /// 语法节点（syntax node）没有对应的大纲条目（outline node）。
    NoOutlineNode,
}

impl fmt::Display for CommentLookupError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        format_lookup_error_inner(*self, formatter)
    }
}

impl std::error::Error for CommentLookupError {}

/// 单文件注释索引（comment index），共享原文并保存按源码排序的注释及归属。
pub struct CommentIndex {
    source: Arc<SourceText>,
    key: ParseKey,
    comments: Vec<CommentRecord>,
    groups: Vec<Range<usize>>,
    owners: BTreeMap<(u32, u32, usize, u16), Vec<usize>>,
}

struct CommentRecord {
    kind: CommentKind,
    span: SourceSpan,
    body: SourceSpan,
    issue: Option<CommentIssue>,
    lexical: Option<SyntaxLocation>,
    owner: Option<(SyntaxLocation, CommentOwnership)>,
    // 标记与选中的设计正文位置均在原注释正文内。
    design: Option<(SourceSpan, SourceSpan)>,
}

/// 一条注释词元（comment token）的只读借用。
#[derive(Clone, Copy)]
pub struct Comment<'a> {
    index: &'a CommentIndex,
    position: usize,
}

/// 确切归属节点及证据。仅能向同一原文对象、同一解析键（parse key）的视图定位。
#[derive(Clone, Copy)]
pub struct CommentOwner<'a> {
    index: &'a CommentIndex,
    location: SyntaxLocation,
    ownership: CommentOwnership,
}

/// 按源码顺序送给回调（callback）的一组词元（token）。
#[derive(Clone, Copy)]
pub struct CommentGroup<'a> {
    index: &'a CommentIndex,
    start: usize,
    end: usize,
}

// @trace 2
/// 显式提取或验证的选择范围。
#[derive(Clone, Copy)]
#[non_exhaustive]
pub enum CommentSelection<'a> {
    /// 整份文件中的注释。
    All,
    /// 选择与源码位置相交的词元。零宽位置选择包含该字节位置的词元。
    Range(SourceSpan),
    /// 选择一个词元（token）。
    One(Comment<'a>),
    /// 选择一个现有注释组（comment group）。
    Group(CommentGroup<'a>),
    /// 选择确切语法节点（syntax node）作为归属的所有注释。
    Owner(CommentOwner<'a>),
}

/// 控制内置提取规则及一次同步操作的预算（budget）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CommentOptions {
    /// 启用设计标记及 Mermaid 围栏代码块（fenced code block）。
    pub builtins: bool,
    /// 允许处理的分组数，包含因 Rust 规则而跳过的组。
    pub max_groups: usize,
    /// 允许保存的提取记录与自定义诊断总数。
    pub max_records: usize,
    /// 输出字节上限，UTF-8 正文（含拼接的 LF）、错误消息、自定义类别及字段按实际
    /// 字节计算。每个保存的组、问题、诊断、标记、正文或原词元位置计入 24 字节。
    /// 首个未提交组的停止位置属于控制结果（control result），不占用输出字节。
    pub max_output_bytes: usize,
}

impl Default for CommentOptions {
    fn default() -> Self {
        Self {
            builtins: true,
            max_groups: usize::MAX,
            max_records: 4096,
            max_output_bytes: 8 * 1024 * 1024,
        }
    }
}

/// 同步注释回调（comment callback）。恐慌（panic）依 Rust 正常传播。
pub type CommentCallback<'a> = dyn FnMut(CommentGroup<'_>) -> Result<CommentResponse, String> + 'a;

/// 调用方对一组有效注释返回的结果。
#[non_exhaustive]
pub enum CommentResponse {
    /// 此组不使用当前自定义规则。
    NotApplicable,
    /// 请求在此组提交前停止。已经提交的组保留。
    Stop,
    /// 此组使用当前规则。无诊断（diagnostic）表示通过。
    Applied {
        /// 由调用方选中的内容。所有位置均须位于本组词元的正文。
        captures: Vec<CommentCapture>,
        /// 调用方在本组正文内报告的违规诊断。
        diagnostics: Vec<CommentDiagnostic>,
    },
}

/// 由回调（callback）提出的一条注释提取（comment extraction）记录。
pub struct CommentCapture {
    /// 非空的类别（category）。
    pub category: String,
    /// 依源码顺序排列的互不重叠的正文位置。至少提供一个位置，允许零宽。
    pub parts: Vec<SourceSpan>,
    /// 调用方定义的结构化字段，按字段名排序。
    pub fields: BTreeMap<String, String>,
}

/// 自定义诊断（custom diagnostic），指向所验证的注释正文。
#[derive(Debug, Eq, PartialEq)]
pub struct CommentDiagnostic {
    /// 本组内某一条注释正文的半开源码位置（source span）。
    pub span: SourceSpan,
    /// 调用方提供的可读描述。
    pub message: String,
}

/// 对一组注释执行自定义规则的状态。
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CommentStatus {
    /// 未注册回调（callback）。内置规则仍可提取。
    NotRun,
    /// 回调确认此组不适用。
    NotApplicable,
    /// 回调完成验证，未给出违规诊断。
    Passed,
    /// 回调报告了可定位的违规诊断。
    Violations,
    /// 首条不合格注释及 Rust 原因，这组的回调未运行。
    Skipped {
        /// 首条无法满足 Rust 约束的完整词元位置。
        span: SourceSpan,
        /// 跳过这组的具体原因。
        issue: CommentIssue,
    },
    /// 回调正常返回错误消息。这组内容未提交。
    Failed(String),
    /// 回调返回的类别或位置无效。这组内容未提交。
    InvalidResponse,
}

/// 一组注释的运行结果（comment run）。
#[derive(Debug, Eq, PartialEq)]
pub struct CommentRun {
    /// 从首个到末个词元的源码范围。
    pub span: SourceSpan,
    /// Rust 检查及自定义规则的结果。
    pub status: CommentStatus,
    /// 本组中未闭合的 Mermaid 开启围栏位置。
    pub unclosed_mermaid: Option<SourceSpan>,
    /// 已确认在本组正文内的自定义诊断。
    pub diagnostics: Vec<CommentDiagnostic>,
}

/// 首个未提交的注释组及原因（comment limit）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CommentLimit {
    /// 开始此组会超过分组上限。
    Groups(SourceSpan),
    /// 保存此组会超过提取记录和诊断总数上限。
    Records(SourceSpan),
    /// 保存此组会超过字节上限。
    Bytes(SourceSpan),
    /// 当前组的回调请求在提交前停止。
    Cancelled(SourceSpan),
}

// @trace 3
/// 与任一视图独立持有的只读注释提取（comment extraction）结果。
pub struct CommentExtraction {
    index: Arc<CommentIndex>,
    records: Vec<ExtractedRecord>,
    owners: BTreeMap<(u32, u32, usize, u16), Vec<usize>>,
    runs: Vec<CommentRun>,
    limit: Option<CommentLimit>,
}

struct ExtractedRecord {
    kind: ExtractedKind,
    marker: Option<SourceSpan>,
    parts: Vec<SourceSpan>,
    comments: Vec<usize>,
    text: String,
    fields: BTreeMap<String, String>,
    owner: Option<(SyntaxLocation, CommentOwnership)>,
}

/// 提取记录的种类（extracted kind）。
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ExtractedKind {
    /// `@to_design` 同行设计正文。
    Design,
    /// Rust 文档中的 Mermaid 围栏代码（fenced code）。
    Mermaid,
    /// 自定义函数返回的类别（category）。
    Custom(String),
}

/// 结果中一条已提交的提取记录（extracted comment）。
#[derive(Clone, Copy)]
pub struct ExtractedComment<'a> {
    extraction: &'a CommentExtraction,
    position: usize,
}

// @trace 4
/// 解析一份源码，在返回语法树和诊断前执行可选的同步提取。
pub fn parse_syntax(
    source: Arc<SourceText>,
    edition: RustEdition,
    options: CommentOptions,
    callback: Option<&mut CommentCallback<'_>>,
) -> (ParsedFile, CommentExtraction) {
    parse_syntax_inner(source, edition, options, callback)
}

/// 解析一份源码，返回单文件大纲和提取结果。构造仅解析一次。
pub fn parse_outline(
    source: Arc<SourceText>,
    edition: RustEdition,
    options: CommentOptions,
    callback: Option<&mut CommentCallback<'_>>,
) -> (FileOutline, CommentExtraction) {
    parse_outline_inner(source, edition, options, callback)
}

/// 由同一次解析构造两种视图。两种视图可使用同一注释结果。
///
/// 有效注释组按原文顺序各调用一次，同步返回。语法诊断（syntax diagnostic）
/// 与注释回调的状态分别保留。
pub fn parse_views(
    source: Arc<SourceText>,
    edition: RustEdition,
    options: CommentOptions,
    callback: Option<&mut CommentCallback<'_>>,
) -> (ParsedFile, FileOutline, CommentExtraction) {
    parse_views_inner(source, edition, options, callback)
}

impl CommentIndex {
    /// 从同一次解析读取注释。索引（index）共享原文，可独立持有。
    pub fn from_syntax(parsed: &ParsedFile) -> Arc<Self> {
        Self::from_syntax_inner(parsed)
    }

    /// 按该大纲的原文与 Rust 版本（edition）重新解析并索引注释。
    pub fn from_outline(outline: &FileOutline) -> Arc<Self> {
        Self::from_outline_inner(outline)
    }

    /// 获取原文及规则的解析键（parse key）。
    pub fn key(&self) -> ParseKey {
        self.key
    }

    /// 借用共享的原始源码文本（source text）。
    pub fn source(&self) -> &SourceText {
        &self.source
    }

    /// 按源码位置迭代全部注释词元（comment token）。
    pub fn comments(&self) -> impl ExactSizeIterator<Item = Comment<'_>> + '_ {
        self.comments_inner()
    }

    /// 返回与合法范围相交的注释。零宽范围选择包含该位置的词元。
    pub fn comments_in(
        &self,
        range: SourceSpan,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        self.comments_in_inner(range)
    }

    /// 按原文顺序读取注释组（comment group）。
    pub fn groups(&self) -> impl ExactSizeIterator<Item = CommentGroup<'_>> + '_ {
        self.groups_inner()
    }

    /// 读取以此语法节点（syntax node）为确切归属的注释。
    /// 传入同源词元（token）时返回空遍历。
    pub fn for_syntax(
        &self,
        element: &SyntaxElement<'_>,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        self.for_syntax_inner(element)
    }

    /// 读取以此大纲条目（outline node）为确切归属的注释。
    pub fn for_outline(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        self.for_outline_inner(node)
    }

    /// 同步提取及验证所选注释，保留已经提交的组及提前停止的原因。
    ///
    /// 只检查选中的成员，保留原有分组边界。只选择部分成员时，回调和内置规则
    /// 看到的是该组选中部分。
    /// 调用方的记录和诊断必须引用本组的正文。一组的回调报告错误、提交位置
    /// 无效或结果超过预算（budget）时，该组的提取及诊断不会提交。显式回调错误
    /// 及无效位置完成本次分组的状态记录。调用前检查分组量，返回后先检查条数再检查字节。
    /// 合法的空选区返回空报告，来源不匹配或区间无效返回定位错误。
    pub fn extract(
        self: &Arc<Self>,
        selection: CommentSelection<'_>,
        options: CommentOptions,
        callback: Option<&mut CommentCallback<'_>>,
    ) -> Result<CommentExtraction, CommentLookupError> {
        self.extract_inner(selection, options, callback)
    }
}

impl<'a> Comment<'a> {
    // 档案绑定（archive binding）在同一注释索引内核对成员的实际原分组。
    pub(crate) fn archive_group(&self) -> usize {
        self.archive_group_inner()
    }

    /// 读取词元形状和文档方向。
    pub fn kind(&self) -> CommentKind {
        self.record().kind
    }

    /// 词元在原文中的完整半开范围。
    pub fn span(&self) -> SourceSpan {
        self.record().span
    }

    /// 去除标记后的原始正文范围。未闭合的块保留到词元末尾。
    pub fn body_span(&self) -> SourceSpan {
        self.record().body
    }

    /// 保留全部原始标记、嵌套和换行字节的词元文本。
    pub fn raw(&self) -> &'a str {
        self.raw_inner()
    }

    /// 借用源码中实际正文，CRLF 的终行回车不计入行正文。
    pub fn body(&self) -> &'a str {
        self.body_inner()
    }

    /// Rust 注释规则发现的问题，合法词元返回 `None`。
    pub fn issue(&self) -> Option<CommentIssue> {
        self.record().issue
    }

    /// Rust 文档归属、已确认的相邻声明或普通注释的直接词法父项。
    pub fn owner(&self) -> Option<CommentOwner<'a>> {
        self.owner_inner()
    }

    /// 此词元在具体语法树（CST）中的直接语法父项。
    pub fn lexical_parent(&self) -> Option<CommentOwner<'a>> {
        self.lexical_parent_inner()
    }

    /// 查找注释位置在当前大纲内最接近的包含条目，并核对原文来源。
    pub fn outline_context<'outline>(
        &self,
        outline: &'outline FileOutline,
    ) -> Result<Option<OutlineNode<'outline>>, CommentLookupError> {
        self.outline_context_inner(outline)
    }

    fn record(&self) -> &'a CommentRecord {
        &self.index.comments[self.position]
    }
}

impl CommentOwner<'_> {
    // 档案（archive）保留已有归属的精确位置。所属原文由同次索引提供。
    pub(crate) fn archive_location(&self) -> SyntaxLocation {
        self.location
    }

    /// 读取归属证据。
    pub fn ownership(&self) -> CommentOwnership {
        self.ownership
    }

    /// 读取归属节点（node）的完整源码位置（source span）。
    pub fn span(&self) -> SourceSpan {
        self.location.span
    }

    /// 从同源语法视图返回确切节点（node）。
    pub fn syntax<'syntax>(
        &self,
        parsed: &'syntax ParsedFile,
    ) -> Result<SyntaxElement<'syntax>, CommentLookupError> {
        self.syntax_inner(parsed)
    }

    /// 从同源单文件大纲返回确切投影（projection）。
    pub fn outline<'outline>(
        &self,
        outline: &'outline FileOutline,
    ) -> Result<OutlineNode<'outline>, CommentLookupError> {
        self.outline_inner(outline)
    }
}

impl<'a> CommentGroup<'a> {
    /// 按源码顺序借用这组的全部成员。
    pub fn comments(&self) -> impl ExactSizeIterator<Item = Comment<'a>> + 'a {
        self.comments_inner()
    }

    /// 该组中首项的确切归属依据。分组的 Rust 文档归属相同时可作为组的目标。
    pub fn owner(&self) -> Option<CommentOwner<'a>> {
        self.owner_inner()
    }
}

impl CommentExtraction {
    /// 共享的注释索引（comment index），可用 `Arc::clone` 独立持有。
    pub fn index(&self) -> &Arc<CommentIndex> {
        &self.index
    }

    /// 按源码次序读取提交的记录。
    pub fn records(&self) -> impl ExactSizeIterator<Item = ExtractedComment<'_>> + '_ {
        self.records_inner()
    }

    /// 从同源语法节点（syntax node）读取已关联的提取记录。
    pub fn for_syntax(
        &self,
        element: &SyntaxElement<'_>,
    ) -> Result<impl Iterator<Item = ExtractedComment<'_>> + '_, CommentLookupError> {
        self.for_syntax_inner(element)
    }

    /// 从同源大纲条目（outline node）读取已关联的提取记录。
    pub fn for_outline(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = ExtractedComment<'_>> + '_, CommentLookupError> {
        self.for_outline_inner(node)
    }

    /// 所有已处理的组的状态及已提交诊断。
    pub fn runs(&self) -> &[CommentRun] {
        &self.runs
    }

    /// 返回第一个因预算（budget）或取消（cancellation）无法提交的分组位置。
    pub fn limit_reached(&self) -> Option<CommentLimit> {
        self.limit
    }
}

impl<'a> ExtractedComment<'a> {
    /// 内置或自定义类别。
    pub fn kind(&self) -> &'a ExtractedKind {
        &self.record().kind
    }

    /// 独立保存的 UTF-8 正文，多个源码片段按 LF 连接。
    pub fn text(&self) -> &'a str {
        &self.record().text
    }

    /// 按原文顺序保存的正文位置，可包含空行的零宽范围。
    pub fn parts(&self) -> &'a [SourceSpan] {
        &self.record().parts
    }

    /// 内置规则的设计标记或开启围栏的位置。
    pub fn marker(&self) -> Option<SourceSpan> {
        self.record().marker
    }

    /// 自定义字段，保持字段名排序。
    pub fn fields(&self) -> &'a BTreeMap<String, String> {
        &self.record().fields
    }

    /// 借用与标记或所选正文相关的各个原注释词元。
    pub fn comments(&self) -> impl ExactSizeIterator<Item = Comment<'a>> + 'a {
        self.comments_inner()
    }

    /// 若存在证据，读取确切所属语法节点（syntax node）的定位信息。
    pub fn owner(&self) -> Option<CommentOwner<'a>> {
        self.owner_inner()
    }

    fn record(&self) -> &'a ExtractedRecord {
        &self.extraction.records[self.position]
    }
}

include!("comments_inner.rs");
