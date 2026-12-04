//! 独立的具体语法树（CST）比较、大纲比较和可重放文本编辑（text edit）。

use crate::dependencies::CrateDependencies;
use crate::inventory::VirtualPath;
use crate::module_tree::{BuildContext, ModuleActivity, ModuleResolution, ModuleTree};
use crate::outline::{FileOutline, OutlineNode};
use crate::source::{SourceSpan, SourceText};
use crate::syntax::{RustEdition, SyntaxDiagnostic, SyntaxElement};
use std::fmt;

// @trace 1
/// 比较的一端。快照（snapshot）标识由调用方在工作区会话（workspace session）内分配。
pub struct DiffInput<T> {
    /// 此端的快照标识（snapshot ID）。
    pub snapshot: u64,
    /// 此端选择的文件、语法元素或大纲范围。
    pub view: T,
}

/// 用独立的模块路径解析两端逻辑模块（logical module）。
#[derive(Clone, Copy)]
pub struct ModuleSelection<'a> {
    /// 此端的逻辑模块树（logical module tree）。
    pub tree: &'a ModuleTree<'a>,
    /// 从根起按逻辑名称进入相应模块。空切片选择根。
    pub path: &'a [ModulePathStep<'a>],
    /// 一并比较可以确认的子模块。
    pub descendants: bool,
    /// 此端适用的已提供生成来源，可省略。
    pub dependencies: Option<&'a CrateDependencies<'a>>,
}

/// 模块选择中的一个名称以及可选词法位置。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModulePathStep<'a> {
    /// 规范后的 Rust 模块名称。
    pub name: &'a str,
    /// 局部模块的实际块范围。普通模块的此项为 `None`。
    pub lexical_scope: Option<SourceSpan>,
}

/// 可在文件、条目或一个构建上下文中的模块读取大纲结果。
#[non_exhaustive]
pub enum OutlineSelection<'a> {
    /// 比较全部文件声明。
    File(&'a FileOutline),
    /// 比较已选择的条目及其内容。
    Subtree(OutlineNode<'a>),
    /// 比较按明确构建上下文读取的逻辑模块。
    Module(ModuleSelection<'a>),
}

/// 调用方提供的一对一声明配对。两端条目须属于各自的范围。
pub struct OutlineMapping<'a> {
    /// 旧范围内的条目。
    pub before: OutlineNode<'a>,
    /// 新范围内的条目。
    pub after: OutlineNode<'a>,
}

// @trace 2
/// 每次比较使用的语义选项和工作上限。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiffOptions {
    /// 语法比较也读取空白与注释词元。
    pub trivia: bool,
    /// 大纲比较包含文档注释（doc comment）。
    pub docs: bool,
    /// 大纲比较包含可独立声明的同级位置顺序。
    pub order: bool,
    /// 大纲比较包含常量与静态项的初始化表达式。
    pub initializers: bool,
    /// 允许明确配对不同编译实例（crate instance）的目标配置。
    pub different_configuration: bool,
    /// 可检查的节点、词元及条目总数。达到预算时可能返回可读的部分结果。
    pub elements: u32,
    /// 可返回的差异（diff）记录数。
    pub changes: u32,
}

impl Default for DiffOptions {
    fn default() -> Self {
        Self {
            trivia: true,
            docs: false,
            order: false,
            initializers: false,
            different_configuration: false,
            elements: 100_000,
            changes: 10_000,
        }
    }
}

// @trace 3
/// 比较结果的完成状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DiffStatus {
    /// 选区内的比较完成。
    Complete,
    /// 有未能确认的匹配或覆盖范围，已知变化仍可读。
    Partial,
    /// 元素或输出条数预算已停止处理。语法可返回粗粒度替换。
    Limited,
}

/// 一条结构差异（structural difference）的已确认或待定类别。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ChangeKind {
    /// 已确认新增。
    Added,
    /// 已确认删除。
    Removed,
    /// 同一可配对实体的字段或有序结构有变化。
    Changed,
    /// 映射确认的重命名。
    Renamed,
    /// 映射确认的跨容器移动，或显式请求报告的同级重排。
    Moved,
    /// 语法结构之间仅能确认范围级替换。
    Replaced,
    /// 部分范围、生成结果、同名冲突或恢复使进一步结论待定。
    Uncertain,
}

/// 一条变化涉及的可查询内容。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ChangeField {
    /// Rust 声明或语法种类变化。
    Kind,
    /// 实体名称变化。
    Name,
    /// 大纲签名（signature）或可见性（visibility）变化。
    Signature,
    /// 属性（attribute）或文档注释变化的属性范围。
    Attributes,
    /// 文档注释变化。
    Docs,
    /// 初始化表达式变化。
    Initializer,
    /// 父实体或有意义的顺序变化。
    Order,
    /// 构建、路径、定义文件或生成位置变化。
    Origin,
    /// 活动状态、模块解析结果或范围的可靠性变化。
    Resolution,
    /// 节点结构或词元文本变化。
    Structure,
}

/// 差异中一侧的原始位置及可读内容。
pub struct ChangeSubject<'a> {
    /// 稳定的大纲种类，或对应固定解析器（parser）的语法种类。
    pub kind: String,
    /// 同源可读取的原名称。
    pub name: Option<&'a str>,
    /// 原始 UTF-8 半开区间（half-open range）。
    pub span: Option<SourceSpan>,
    /// 适用于此条目时的原始签名（signature）。
    pub signature: Option<&'a str>,
    /// 能确定时的定义或生成源码的虚拟路径（virtual path）。
    pub path: Option<&'a VirtualPath>,
    /// 定义或生成源码所在的具体位置。
    pub definition: Option<SourceSpan>,
    /// 显式属性（attribute）的原文位置。
    pub attributes: Vec<SourceSpan>,
    /// 参与比较的文档注释（doc comment）位置。
    pub docs: Vec<SourceSpan>,
    /// 参与比较的初始化表达式位置。
    pub initializer: Option<SourceSpan>,
    /// 对逻辑模块已确定的活动状态（activity）。
    pub activity: Option<ModuleActivity>,
    /// 对逻辑模块已知的模块解析结果（module resolution）。
    pub resolution: Option<ModuleResolution>,
}

/// 结构化差异（diff），某侧实体无法确认或不在该侧时可为空。
pub struct Change<'a> {
    /// 类别。
    pub kind: ChangeKind,
    /// 旧位置、原名称及相关字段。
    pub before: Option<ChangeSubject<'a>>,
    /// 新位置、原名称及相关字段。
    pub after: Option<ChangeSubject<'a>>,
    /// 已核的变化内容或待定原因涉及的字段。
    pub fields: Vec<ChangeField>,
}

// @trace 4
/// 比较时可读取的同一文件原文及解析规则。
pub struct DiffFile<'a> {
    /// 此端的原文对象。
    pub source: &'a SourceText,
    /// 被比较的 Rust 版本（edition）。
    pub edition: RustEdition,
    /// 该结果的语法诊断（syntax diagnostic）。
    pub diagnostics: &'a [SyntaxDiagnostic],
    /// 宿主给出的虚拟路径。独立文件可以没有路径。
    pub path: Option<&'a VirtualPath>,
}

/// 比较一端适用的文件及配置。
pub struct DiffSide<'a> {
    /// 此端的快照标识。
    pub snapshot: u64,
    /// 单独选择的语法或大纲范围。模块可跨多个文件。
    pub span: Option<SourceSpan>,
    /// 可确认的同源文件，按实际读取范围排列。
    pub files: Vec<DiffFile<'a>>,
    /// 逻辑模块一侧的实际构建上下文。
    pub context: Option<BuildContext<'a>>,
}

struct Compared<'a> {
    before: DiffSide<'a>,
    after: DiffSide<'a>,
    changes: Vec<Change<'a>>,
    status: DiffStatus,
}

/// 从两个确定语法元素读取的具体语法树（CST）差异。
pub struct SyntaxDiff<'a> {
    result: Compared<'a>,
}

/// 从两侧文件或逻辑模块读取的大纲差异。
pub struct OutlineDiff<'a> {
    result: Compared<'a>,
}

// @trace 5
/// 比较的两端无法应用同一请求，或提供了无效配对。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DiffError {
    /// 文件层和逻辑模块层选区不兼容，或两端模块递归选择不同。
    Selection,
    /// 默认模式下两端的编译实例或目标配置不能配对。
    Configuration,
    /// 模块侧的依赖证据非同一树。
    Dependencies,
    /// 第几条明确声明映射无效、重复或不在选择中。
    Mapping(usize),
    /// 文本补丁（text patch）的旧原文不是创建时的原对象。
    TextBase,
    /// 重放结果需要超过字节上限。
    TextLimit {
        /// 实际需要的字节数。
        bytes: u32,
        /// 调用方允许的字节数。
        limit: u32,
    },
}

// @trace 6
/// 一个旧字节范围及其在新原文中的替换内容。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct TextEdit<'a> {
    /// 相对于旧原文的范围。
    pub delete: SourceSpan,
    /// 借用新原文的精确替换文本。
    pub replacement: &'a str,
}

/// 从两份完整源码得到的可重放文本补丁（text patch）。
pub struct TextPatch<'a> {
    before: &'a SourceText,
    after: &'a SourceText,
    edit: Option<TextEdit<'a>>,
}

// 内部设计（internal design）。
// 端点借用合法对象，原文保持版本及位置。比较先检查输入和按选区收集有界事实，再输出差异。
// 语法按顺序匹配有确定关系的元素，只对精确相等的内容跳过比较。元素不足或不能可靠配对
// 时可以给出范围替换。大纲先核明确映射，再在配对容器内按种类、名称、上下文匹配。
// 同名多项须有唯一签名才能确认。部分输入及恢复允许比较已知匹配，缺项的确认依赖完整性。
// 逻辑模块的选择由各侧实际树解析，缺项须满足所在父容器已完成，没有未处理的候选。
// 文本补丁用原始字节共同前后缀，以合法 UTF-8 边界重放。无需修改两端对象。

impl<'a> SyntaxDiff<'a> {
    // @trace 7
    /// 比较所选语法子树（subtree）或词元（token）。使用文件根时比较整文件。
    ///
    /// 两端诊断依然可读。无可靠的有序匹配或遇工作量限制时，可得到粗粒度范围替换。
    pub fn compare(
        before: DiffInput<SyntaxElement<'a>>,
        after: DiffInput<SyntaxElement<'a>>,
        options: DiffOptions,
    ) -> Self {
        Self::compare_inner(before, after, options)
    }

    /// 取得旧端点。
    pub fn before(&self) -> &DiffSide<'a> {
        &self.result.before
    }

    /// 取得新端点。
    pub fn after(&self) -> &DiffSide<'a> {
        &self.result.after
    }

    /// 借用顺序固定的变化记录。
    pub fn changes(&self) -> &[Change<'a>] {
        &self.result.changes
    }

    /// 此次比较的完成状态。
    pub fn status(&self) -> DiffStatus {
        self.result.status
    }
}

impl<'a> OutlineDiff<'a> {
    // @trace 8
    /// 比较两侧文件、条目或逻辑模块中的大纲。
    ///
    /// 显式映射仅在当前两侧的真实条目间成立，并须一对一。可部分确认的结构继续
    /// 比较，受恢复、等待或冲突影响的缺项保留待定状态。
    pub fn compare(
        before: DiffInput<OutlineSelection<'a>>,
        after: DiffInput<OutlineSelection<'a>>,
        options: DiffOptions,
        mapping: &[OutlineMapping<'a>],
    ) -> Result<Self, DiffError> {
        Self::compare_inner(before, after, options, mapping)
    }

    /// 取得旧端点。
    pub fn before(&self) -> &DiffSide<'a> {
        &self.result.before
    }

    /// 取得新端点。
    pub fn after(&self) -> &DiffSide<'a> {
        &self.result.after
    }

    /// 借用顺序固定的变化记录。
    pub fn changes(&self) -> &[Change<'a>] {
        &self.result.changes
    }

    /// 此次比较的完成状态。
    pub fn status(&self) -> DiffStatus {
        self.result.status
    }
}

impl<'a> TextPatch<'a> {
    // @trace 9
    /// 计算可将旧原文变成新原文的一处 UTF-8 范围替换。
    ///
    /// 相同文本产生空编辑。补丁仍保留两个明确文件版本。
    pub fn between(before: &'a SourceText, after: &'a SourceText) -> Self {
        Self::between_inner(before, after)
    }

    /// 借用创建补丁的旧、新原文。
    pub fn sources(&self) -> (&'a SourceText, &'a SourceText) {
        (self.before, self.after)
    }

    /// 读取原始编辑（edit），相同内容时为空。
    pub fn edit(&self) -> Option<TextEdit<'a>> {
        self.edit
    }

    /// 向新字符串（string）重放编辑。必须提供创建补丁时的同一旧原文对象。
    pub fn apply(&self, source: &SourceText, byte_limit: u32) -> Result<String, DiffError> {
        self.apply_inner(source, byte_limit)
    }
}

impl fmt::Display for DiffError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(formatter)
    }
}

impl std::error::Error for DiffError {}

include!("diff_inner.rs");
