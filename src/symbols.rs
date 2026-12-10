//! 由已解析事实构建的只读符号索引（symbol index）。
//!
//! 一个快照（snapshot）可覆盖一棵或多棵逻辑模块树（logical module tree）。索引独立持有
//! 定位数据，通过版本、编译实例及源码位置与视图关联。名称解析（name resolution）由宿主完成。

use crate::inventory::VirtualPath;
use crate::module_tree::{ModuleNode, ModuleTree};
use crate::outline::OutlineNode;
use crate::source::{FileVersion, SourceText};
use crate::syntax::{RustEdition, SyntaxElement};
use std::collections::BTreeMap;
use std::fmt;
use std::ops::Range;

/// 查询的符号种类（symbol kind）。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum SymbolKind {
    /// 类型或类型别名（type alias），包括可定位的泛型和关联类型。
    Type,
    /// 静态项（static item）。
    Static,
    /// 函数（function），包括无接收者的关联函数（associated function）。
    Function,
    /// 特征（trait）。
    Trait,
}

/// 一处在索引模块内定位的 UTF-8 半开字节区间。
///
/// 模块编号随范围保持身份。文件版本及路径从该快照的 [SymbolIndex::module] 读取。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SymbolLocation {
    /// 事实提供者分配的模块编号。
    pub module: u64,
    /// 包含的起始字节。
    pub start: u32,
    /// 排除的结束字节。
    pub end: u32,
}

/// 宿主分析过的一个模块实例（module instance）。
#[derive(Clone, Copy)]
pub struct SymbolModuleFact<'a> {
    /// 在范围内标识该逻辑实例。同一实例跨快照应使用同一编号。
    pub id: u64,
    /// 对应传入逻辑模块树中的实际实例。
    pub module: ModuleNode<'a>,
    /// 分析采用的已发布源码。构建时核对版本和完整字节。
    pub source: &'a SourceText,
    /// 宿主是否报告已覆盖此模块。
    pub complete: bool,
}

/// 一项已经识别的符号。外部符号可以没有可用的源码位置。
#[derive(Clone, Copy)]
pub struct SymbolFact<'a> {
    /// 同一范围内由宿主分配的符号编号。同一实体跨快照应复用编号，独立实体使用新编号。
    pub id: u64,
    /// 源码名称。
    pub name: &'a str,
    /// 符号种类。
    pub kind: SymbolKind,
    /// 已知声明的位置。通常与定义使用同一名称位置。
    pub declarations: &'a [SymbolLocation],
    /// 已知定义的位置。外部声明可以为空。
    pub definitions: &'a [SymbolLocation],
    /// 静态项（static item）的显式类型标注范围。
    pub static_type: Option<SymbolLocation>,
}

/// 已解析引用（resolved reference）的角色。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum SymbolReferenceKind {
    /// 普通值引用。
    Value,
    /// 类型引用。
    Type,
    /// 静态项的类型标注中的引用。
    StaticType,
    /// 函数调用。
    Call,
    /// 导入或重导出（re-export）。
    Import,
}

/// 从一处源码位置到指定符号的已解析引用（resolved reference）。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct SymbolReference {
    /// 目标符号编号。
    pub target: u64,
    /// 实际使用位置。
    pub location: SymbolLocation,
    /// 使用的角色。
    pub kind: SymbolReferenceKind,
    /// 宿主确认的所属符号。静态类型标注须给出其静态项编号。
    pub owner: Option<u64>,
}

/// 一条从实现头部到特征（trait）的已解析关系。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub struct TraitImplementation {
    /// 被实现的特征编号。
    pub trait_symbol: u64,
    /// 实现头部的位置。
    pub location: SymbolLocation,
    /// 可识别为一个类型符号的实现目标。
    pub self_type: Option<u64>,
}

/// 同一语义分析快照（semantic snapshot）中的已解析事实。
#[derive(Clone, Copy)]
pub struct SymbolFacts<'a> {
    /// 宿主分配的查询范围。单个库与工作区在同一会话内使用不同编号。
    pub scope: u64,
    /// 宿主分配的语义快照版本。同一范围内同版须对应同一份内容。
    pub snapshot: u64,
    /// 宿主是否完成了选定范围的分析。
    pub complete: bool,
    /// 可核对的模块证据。
    pub modules: &'a [SymbolModuleFact<'a>],
    /// 识别出的符号。
    pub symbols: &'a [SymbolFact<'a>],
    /// 已解析的引用。
    pub references: &'a [SymbolReference],
    /// 已解析的特征实现。
    pub implementations: &'a [TraitImplementation],
}

/// 索引（index）构建预算（budget）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct SymbolLimits {
    /// 模块、符号、关系和位置的合计上限。
    pub entries: u32,
    /// 名称、虚拟文件路径和逻辑路径的 UTF-8 字节上限。
    pub text_bytes: u64,
}

impl Default for SymbolLimits {
    fn default() -> Self {
        Self {
            entries: 1_000_000,
            text_bytes: 64 * 1024 * 1024,
        }
    }
}

/// 已索引模块的定位和版本证据。
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SymbolModule {
    /// 模块编号。
    pub id: u64,
    /// 实际编译实例（crate instance）的编号。
    pub crate_instance_id: u64,
    /// 从库根到该模块的路径段。库根的路径为空。
    pub module_path: Vec<String>,
    /// 定义所在文件的虚拟路径（virtual path）。
    pub path: VirtualPath,
    /// 分析所用的文件版本。
    pub file: FileVersion,
    /// 解析采用的 Rust 版本（edition）。
    pub edition: RustEdition,
    /// 文件的完整 UTF-8 字节数。
    pub source_len: u32,
    /// 原始源码的 SHA-256。
    pub source_digest: [u8; 32],
    /// 实际构建上下文（build context）的摘要。
    pub build_digest: [u8; 32],
    /// 模块定义在原文件内的半开字节区间。
    pub range: Range<u32>,
    /// 模块是否有宿主报告的完整分析覆盖。
    pub complete: bool,
}

/// 按名称查询时可附加的范围条件。
#[derive(Clone, Copy)]
pub struct SymbolQuery<'a> {
    /// 要匹配的完整名称。
    pub name: &'a str,
    /// 附加的符号种类。
    pub kind: Option<SymbolKind>,
    /// 附加的编译实例。
    pub crate_instance_id: Option<u64>,
    /// 附加的完整逻辑模块路径。
    pub module_path: Option<&'a [&'a str]>,
}

impl<'a> SymbolQuery<'a> {
    /// 在索引的全部范围内按名称匹配。
    pub fn named(name: &'a str) -> Self {
        Self {
            name,
            kind: None,
            crate_instance_id: None,
            module_path: None,
        }
    }
}

/// 出现在所选源码位置的关系。
#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
#[non_exhaustive]
pub enum SymbolOccurrenceKind {
    /// 符号声明。
    Declaration,
    /// 符号定义。
    Definition,
    /// 已解析引用。
    Reference(SymbolReferenceKind),
    /// 已解析的特征实现。
    Implementation,
}

/// 一次源码查询中的带符号命中。
#[derive(Clone, Copy)]
pub struct SymbolOccurrence<'a> {
    /// 此位置涉及的已解析符号。
    pub symbol: Symbol<'a>,
    /// 该条命中在原文件中的范围。
    pub location: SymbolLocation,
    /// 命中的关系角色。
    pub kind: SymbolOccurrenceKind,
}

/// 同一范围内一份只读的语义分析快照（semantic snapshot）。
pub struct SymbolIndex {
    data: SymbolData,
    files: BTreeMap<u64, Vec<usize>>,
    names: Vec<usize>,
    positions: Vec<SymbolPosition>,
    outgoing: Vec<usize>,
}

/// 借用同一符号索引中的一项符号。
#[derive(Clone, Copy)]
pub struct Symbol<'a> {
    index: &'a SymbolIndex,
    entry: usize,
}

/// 归属于比较某一侧的符号索引记录。
#[derive(Clone, Copy)]
#[non_exhaustive]
pub enum SymbolRecord<'a> {
    /// 模块定位和证据。
    Module(&'a SymbolModule),
    /// 符号自身及其声明和定义。
    Symbol(Symbol<'a>),
    /// 一处已解析引用。
    Reference(&'a SymbolReference),
    /// 一个特征实现。
    Implementation(&'a TraitImplementation),
}

/// 同一记录键在两个版本上的变化。缺少一侧表示新增或删除。
#[derive(Clone, Copy)]
pub struct SymbolChange<'a> {
    /// 旧版本记录。
    pub before: Option<SymbolRecord<'a>>,
    /// 新版本记录。
    pub after: Option<SymbolRecord<'a>>,
}

/// 同一范围内两个语义快照的比较。
pub struct SymbolDiff<'a> {
    before: &'a SymbolIndex,
    after: &'a SymbolIndex,
    changes: Vec<SymbolChange<'a>>,
}

/// 无法构建、查询或比较索引的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SymbolError {
    /// 模块编号重复、属于其它树或没有有效定义。
    Module(u64),
    /// 文件身份、原文或所用 Rust 版本不匹配。
    Source(FileVersion),
    /// 符号重复或符号资料不完整。
    Symbol(u64),
    /// 关系中的目标或所属符号无效。
    Relation(u64),
    /// 指定位置不在其模块或文件的有效范围内。
    Location(SymbolLocation),
    /// 指定查找范围不在文件内。
    Range(FileVersion),
    /// 两份索引的查询范围或同版内容冲突。
    Snapshot,
    /// 超过构建或读取限额。
    Limit,
}

#[derive(Eq, PartialEq)]
pub(crate) struct SymbolData {
    pub(crate) scope: u64,
    pub(crate) snapshot: u64,
    pub(crate) complete: bool,
    pub(crate) modules: Vec<SymbolModule>,
    pub(crate) symbols: Vec<IndexedSymbol>,
    pub(crate) references: Vec<SymbolReference>,
    pub(crate) implementations: Vec<TraitImplementation>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub(crate) struct IndexedSymbol {
    pub(crate) id: u64,
    pub(crate) kind: SymbolKind,
    pub(crate) name: String,
    pub(crate) declarations: Vec<SymbolLocation>,
    pub(crate) definitions: Vec<SymbolLocation>,
    pub(crate) static_type: Option<SymbolLocation>,
}

struct SymbolPosition {
    file_id: u64,
    location: SymbolLocation,
    symbol: usize,
    kind: Option<SymbolOccurrenceKind>,
    max_end: u32,
}

#[derive(Clone, Copy, Debug, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) enum SymbolRecordKey {
    Module(u64),
    Symbol(u64),
    Reference(SymbolReference),
    Implementation(TraitImplementation),
}

impl SymbolIndex {
    /// 校验本次分析证据并发布独立索引。同一文件或模块可以有多个编译实例。
    ///
    /// 事实提供者负责名称绑定的正确性。库核对实例、原文、范围、关系和预算。
    pub fn build(
        trees: &[&ModuleTree<'_>],
        facts: SymbolFacts<'_>,
        limits: SymbolLimits,
    ) -> pi_result::Result<Self> {
        Self::build_inner(trees, facts, limits)
    }

    /// 查询范围编号。
    pub fn scope(&self) -> u64 {
        self.data.scope
    }

    /// 语义快照版本。
    pub fn snapshot(&self) -> u64 {
        self.data.snapshot
    }

    /// 是否收到了完整范围的分析。
    pub fn is_complete(&self) -> bool {
        self.data.complete
    }

    /// 按编号读取一个模块的文件身份和逻辑路径。
    pub fn module(&self, id: u64) -> Option<&SymbolModule> {
        self.module_inner(id)
    }

    /// 按编号读取一个符号。
    pub fn symbol(&self, id: u64) -> Option<Symbol<'_>> {
        self.symbol_inner(id)
    }

    /// 按完整名称查找，结果按符号编号排列。
    pub fn find<'a>(&'a self, query: SymbolQuery<'a>) -> impl Iterator<Item = Symbol<'a>> + 'a {
        self.find_inner(query)
    }

    /// 查询覆盖指定字节的全部位置。合法的文件尾位置返回空结果。
    pub fn at(&self, file: FileVersion, byte: u32) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        self.at_inner(file, byte)
    }

    /// 查询完整位于半开区间内的命中。该范围以本快照的文件版本解释。
    pub fn in_range(
        &self,
        file: FileVersion,
        range: Range<u32>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        self.in_range_inner(file, range, None)
    }

    /// 在匹配大纲的名称或签名范围内读符号。
    pub fn in_outline(
        &self,
        node: &OutlineNode<'_>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        self.in_outline_inner(node)
    }

    /// 在匹配语法元素的范围内读符号，包括所选函数体中的位置。
    pub fn in_syntax(
        &self,
        node: &SyntaxElement<'_>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        self.in_syntax_inner(node)
    }

    /// 比较同一范围内的任意两个语义快照。原实例保持可读。
    pub fn compare<'a>(&'a self, after: &'a Self) -> pi_result::Result<SymbolDiff<'a>> {
        self.compare_inner(after)
    }

    pub(crate) fn from_data(data: SymbolData, limits: SymbolLimits) -> Result<Self, SymbolError> {
        Self::from_data_inner(data, limits)
    }

    pub(crate) fn validate_data(
        data: &SymbolData,
        limits: SymbolLimits,
    ) -> Result<(), SymbolError> {
        Self::validate_data_inner(data, limits)
    }

    pub(crate) fn records(&self) -> impl Iterator<Item = SymbolRecord<'_>> + '_ {
        self.records_inner()
    }

    pub(crate) fn verify_source(
        &self,
        file: FileVersion,
        edition: RustEdition,
        text: &str,
    ) -> pi_result::Result<bool> {
        self.verify_source_inner(file, edition, text)
    }

    pub(crate) fn in_verified_range(
        &self,
        file: FileVersion,
        edition: RustEdition,
        range: Range<u32>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        self.in_range_inner(file, range, Some(edition))
    }

    pub(crate) fn in_verified_outline(
        &self,
        file: FileVersion,
        edition: RustEdition,
        signature: Range<u32>,
        item: Range<u32>,
        name: Option<Range<u32>>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        self.in_outline_range_inner(file, edition, signature, item, name)
    }
}

impl<'a> Symbol<'a> {
    /// 本范围内的符号编号。
    pub fn id(self) -> u64 {
        self.record().id
    }

    /// 分析记录中的名称。
    pub fn name(self) -> &'a str {
        &self.record().name
    }

    /// 符号种类。
    pub fn kind(self) -> SymbolKind {
        self.record().kind
    }

    /// 已知声明位置。
    pub fn declarations(self) -> &'a [SymbolLocation] {
        &self.record().declarations
    }

    /// 已知定义位置。
    pub fn definitions(self) -> &'a [SymbolLocation] {
        &self.record().definitions
    }

    /// 静态项的完整类型标注位置。
    pub fn static_type(self) -> Option<SymbolLocation> {
        self.record().static_type
    }

    /// 按位置反查指向此符号的已解析引用。
    pub fn references(self) -> &'a [SymbolReference] {
        self.references_inner()
    }

    /// 读取宿主认定由此符号发出的引用。
    pub fn outgoing(self) -> impl Iterator<Item = &'a SymbolReference> + 'a {
        self.outgoing_inner()
    }

    /// 反查已解析到此特征的实现。
    pub fn implementations(self) -> &'a [TraitImplementation] {
        self.implementations_inner()
    }

    pub(crate) fn record(self) -> &'a IndexedSymbol {
        &self.index.data.symbols[self.entry]
    }
}

impl<'a> SymbolDiff<'a> {
    /// 比较的基础索引。
    pub fn before(&self) -> &'a SymbolIndex {
        self.before
    }

    /// 比较的目标索引。
    pub fn after(&self) -> &'a SymbolIndex {
        self.after
    }

    /// 是否没有语义记录或覆盖范围变化。仅版本和原文证据更新时可为空。
    pub fn is_empty(&self) -> bool {
        self.is_empty_inner()
    }

    /// 查看符号、引用、实现、位置和范围变化。
    pub fn changes(&self) -> impl Iterator<Item = SymbolChange<'a>> + '_ {
        self.changes_inner()
    }

    pub(crate) fn replay_changes(&self) -> &[SymbolChange<'a>] {
        &self.changes
    }
}

impl SymbolRecord<'_> {
    pub(crate) fn key(self) -> SymbolRecordKey {
        self.key_inner()
    }
}

impl SymbolChange<'_> {
    pub(crate) fn is_semantic(self) -> bool {
        self.is_semantic_inner()
    }
}

impl fmt::Display for SymbolError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(formatter)
    }
}

impl std::error::Error for SymbolError {}

include!("symbols_inner.rs");
