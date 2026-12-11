//! 一份源码文本（source text）的具体语法树（CST）与语法诊断（syntax diagnostic）。
//!
//! 启用 `syntax` 功能开关（feature）时，目标编译参数（rustflags）
//! 须将 `--cfg no_salsa_async_drops` 传给本库及解析器（parser）依赖。
//! 最终应用须为同版 `tracing` 同时启用 `max_level_off` 和 `release_max_level_off`，
//! 并确保 `log`、`log-always` 日志桥接（log bridge）均处于关闭状态。
//! 库级文档给出配置和使用示例。

#[cfg(not(no_salsa_async_drops))]
compile_error!(
    "启用 syntax 功能开关（feature）时，请将 --cfg no_salsa_async_drops 加入目标编译参数（rustflags），使本库及 ra_ap_syntax 同步释放语法树。"
);

use std::sync::Arc;

use ra_ap_syntax::{Parse, SourceFile, SyntaxElement as ParserElement, SyntaxKind, SyntaxNode};

use crate::source::{FileVersion, SourceSpan, SourceText};

// 内部设计（internal design），供源码维护。
// ParsedFile 持有一份已验收的原文及该 Rust 版本的解析结果。同一原文的持有方
// 可以分别解析，解析键总是由源码文本的文件版本与此次 Rust 版本组成。
// 解析器按 Rust 的词法分析前处理（lexical preprocessing）规则接收输入。构造结果前
// 将诊断和词元（token）定位回同一原文。位置不可用时仍保留诊断消息。
// 有序子元素借用同一原文，从根的叶子词元按源码顺序可逐字节重建该份源码。
// 树的具体表示归本模块，公开读取时按需创建语法元素，避免整树副本。
// 解析（parsing）同步完成。发布后通过共享借用读取，原文随最后一份 Arc 回收。
// no_salsa_async_drops 使树资源在执行释放（drop）的线程回收。
// 最终应用的静态追踪关闭及日志桥接关闭条件用于上游解析和诊断收集。
// tests/syntax.rs 的 test_bom_and_crlf_preserve_the_original_source 与
// test_only_a_leading_bom_is_removed_from_parser_input 核对解析输入和原文词元。
// test_crlf_normalization_preserves_genuine_errors 与 test_bare_cr_in_raw_literals_is_reported
// 核对换行后的真实错误仍对应原始字节。

// @trace 1
/// Rust 版本（edition），用于显式选择解析规则。
///
/// 外部调用方可以直接选择已知变体（variant）。列齐当前变体后，`match`
/// 仍需要通配分支（wildcard arm），用以处理后续新增的 Rust 版本（edition）。
#[non_exhaustive]
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub enum RustEdition {
    /// 使用 Rust 2015 的解析规则。
    Rust2015,
    /// 使用 Rust 2018 的解析规则。
    Rust2018,
    /// 使用 Rust 2021 的解析规则。
    Rust2021,
    /// 使用 Rust 2024 的解析规则。
    Rust2024,
}

// @trace 2
/// 解析键（parse key），在调用方的会话（session）内识别对应原文和规则。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct ParseKey {
    /// 被解析源码的文件版本（file version）。
    pub version: FileVersion,
    /// 创建解析结果时使用的 Rust 版本（edition）。
    pub edition: RustEdition,
}

// @trace 3
/// 解析结果（parse result），同时持有原文、具体语法树（CST）和语法诊断。
///
/// 可同时持有同一原文在不同 Rust 版本（edition）下的结果。每份结果一直
/// 对应创建时的文件版本（file version）。持有者释放结果时回收其语法树资源。
pub struct ParsedFile {
    // 源码文本（source text）由此结果与其它持有方共享。
    source: Arc<SourceText>,
    // Rust 版本（edition）限定语法规则及结果身份。
    edition: RustEdition,
    // 具体语法树（CST）保留上游的原始词元及恢复后的结构。
    tree: Parse<SourceFile>,
    // 语法诊断（syntax diagnostic）在交出结果前一次收集。
    diagnostics: Vec<SyntaxDiagnostic>,
}

// @trace 4
/// 语法元素（syntax element）是对一份解析结果中节点或词元的只读访问。
///
/// 视图（view）的生命周期（lifetime）受解析结果的借用约束。请在同一
/// 线程读取语法元素，并通过同次结果的原文解释位置。
pub struct SyntaxElement<'a> {
    // 来源同时确定共享原文、Rust 版本和当前字节坐标。
    parsed: &'a ParsedFile,
    // 语法元素（syntax element）持有上游节点（node）或词元（token）视图。
    element: ParserElement,
}

// 同源节点的完整位置。范围相同的多层节点由深度及语法种类区分。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(crate) struct SyntaxLocation {
    pub(crate) span: SourceSpan,
    pub(crate) depth: usize,
    pub(crate) kind: SyntaxKind,
}

impl SyntaxLocation {
    pub(crate) fn of(source: &SourceText, node: &SyntaxNode) -> Option<Self> {
        syntax_location_inner(source, node)
    }

    pub(crate) fn key(self) -> (u32, u32, usize, u16) {
        (
            self.span.start_byte(),
            self.span.end_byte(),
            self.depth,
            self.kind as u16,
        )
    }
}

// @trace 5
/// 语法诊断（syntax diagnostic），带可读消息及可用的原始源码位置。
pub struct SyntaxDiagnostic {
    // 诊断消息（diagnostic message）来自上游结果或本模块的补充检查。
    message: String,
    // 源码位置（source span）由同次解析的原文验证。
    span: Option<SourceSpan>,
}

impl ParsedFile {
    // @trace 6
    /// 按 `edition` 同步解析一份已完成的 `source`。
    ///
    /// 结果接收该共享源码文本（source text）的持有权。空文本也可以解析。
    /// 可恢复的语法错误随语法诊断（syntax diagnostic）返回。
    /// 具体语法树（CST）仍可读取。
    /// 此调用在当前线程完成整文件工作。请在提交源码时用字节上限（byte limit）
    /// 约束文件大小，并在文件之间安排预算（budget）或取消（cancellation）。
    ///
    /// 构建须满足模块文档的同步释放（synchronous drop）和追踪（tracing）条件。
    /// Rust 语法输入忽略开头的一个字节顺序标记（BOM），将每对 CRLF 转为 LF 一次。
    /// 具体语法树（CST）和诊断位置对应原始字节。包含 CRLF 时需要临时解析文本。
    ///
    /// # 恐慌（Panics）
    ///
    /// 上游解析器（parser）的内部断言（assertion）失败时可能触发恐慌（panic）。
    /// 资源耗尽遵循分配器（allocator）和构建配置。
    pub fn parse(source: Arc<SourceText>, edition: RustEdition) -> Self {
        let (tree, diagnostics) = parse_inner(&source, edition);
        Self {
            source,
            edition,
            tree,
            diagnostics,
        }
    }

    /// 读取该结果对应的解析键（parse key）。
    pub fn key(&self) -> ParseKey {
        ParseKey {
            version: self.source.version(),
            edition: self.edition,
        }
    }

    /// 借用该结果对应的原始源码文本（source text）。
    pub fn source(&self) -> &SourceText {
        &self.source
    }

    /// 读取该份具体语法树（CST）的文件根节点（root node）。
    ///
    /// 空文件同样有文件根，根的源码位置（source span）是空范围。
    pub fn root(&self) -> SyntaxElement<'_> {
        root_inner(self, &self.tree)
    }

    /// 借用本次解析的语法诊断（syntax diagnostic）。
    ///
    /// 上游诊断保持原有顺序。补充诊断追加在其后。
    /// 空切片表示本次解析没有诊断。
    pub fn diagnostics(&self) -> &[SyntaxDiagnostic] {
        &self.diagnostics
    }

    // @trace 7
    // 为声明提取（declaration extraction）交出同次解析的输入。根句柄共享不可变树，
    // 原文通过 Arc 共享，同次诊断的副本供提取结果独立持有。该调用同步完成。
    pub(crate) fn outline_input(&self) -> (Arc<SourceText>, SourceFile, Vec<SyntaxDiagnostic>) {
        outline_input_inner(&self.source, &self.tree, &self.diagnostics)
    }

    // 为同源的只读索引（index）提供现有树的根句柄和共享原文。
    pub(crate) fn shared_input(&self) -> (Arc<SourceText>, SourceFile) {
        shared_input_inner(&self.source, &self.tree)
    }

    // @trace 8
    // 调用方已核对解析键（parse key）及共享源码文本（source text）的对象身份。
    // 复核非空源码位置（source span），沿包含它的分支下行，到指定层级时检查
    // 语法种类（syntax kind）及完整范围。失配返回 None，成功结果借用本次解析。
    pub(crate) fn node_at(
        &self,
        span: SourceSpan,
        depth: usize,
        kind: ra_ap_syntax::SyntaxKind,
    ) -> Option<SyntaxElement<'_>> {
        node_at_inner(self, &self.tree, span, depth, kind)
    }
}

impl<'a> SyntaxElement<'a> {
    /// 本元素为词元（token）时返回 `true`，为节点（node）时返回 `false`。
    pub fn is_token(&self) -> bool {
        is_token_inner(&self.element)
    }

    /// 取得当前解析器（parser）的语法种类名称（syntax kind name）。
    ///
    /// 调用会为名称生成字符串，适用于展示与调试。名称随解析器版本变化。
    pub fn kind_name(&self) -> String {
        kind_name_inner(&self.element)
    }

    /// 读取本元素的源码位置（source span），以原始 UTF-8 字节计。
    ///
    /// 无法通过原文校验时返回 `None`。合法的零宽位置仍可读取。
    pub fn span(&self) -> Option<SourceSpan> {
        span_inner(self.parsed.source(), &self.element)
    }

    /// 按源码顺序遍历直接子元素（children），其中包括节点（node）和词元（token）。
    ///
    /// 遍历按需产生语法元素（syntax element）。词元，以及没有子元素的节点，
    /// 返回空遍历。每个子元素与父元素借用同一份源码文本（source text）。
    /// 遍历在读取父元素的线程内进行。
    pub fn children(&self) -> impl Iterator<Item = SyntaxElement<'a>> + '_ {
        children_inner(self.parsed, &self.element)
    }

    // 字符图（text diagram）逐层保存子项迭代器。游标借用解析结果并自行持有位置。
    pub(crate) fn diagram_children(&self) -> impl Iterator<Item = SyntaxElement<'a>> + use<'a> {
        children_inner(self.parsed, &self.element)
    }

    // 该元素直接借用产生它的解析结果。
    pub(crate) fn parsed(&self) -> &'a ParsedFile {
        self.parsed
    }

    // 仅供同版本语法比较确定语法种类和空白，种类号不进入公开格式。
    pub(crate) fn syntax_kind(&self) -> SyntaxKind {
        self.element.kind()
    }

    // 从实际语法元素走原树，给出相对深度。游走借用该结果的语法，不取得写权限。
    pub(crate) fn walk_elements(self) -> impl Iterator<Item = (usize, Self)> + 'a {
        walk_elements_inner(self)
    }

    pub(crate) fn location(&self) -> Option<SyntaxLocation> {
        element_location_inner(self.parsed.source(), &self.element)
    }
}

impl SyntaxDiagnostic {
    /// 借用语法诊断（syntax diagnostic）的可读消息，供展示或调试。
    pub fn message(&self) -> &str {
        &self.message
    }

    /// 读取该诊断的源码位置（source span），以原始 UTF-8 字节计。
    ///
    /// 范围无法通过原文校验时返回 `None`，诊断消息仍可读。
    pub fn span(&self) -> Option<SourceSpan> {
        self.span
    }
}

include!("syntax_inner.rs");
