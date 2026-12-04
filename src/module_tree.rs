//! 从已捕获的源码构建一个编译实例（crate instance）的逻辑模块树（logical module tree）。
//!
//! `ModuleSources` 可供多个目标共享。每次构建只读一份明确的构建上下文（build context），
//! 并在调用线程同步执行。构建和查询使用清单中的虚拟路径（virtual path）。

use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroU32;
use std::ops::Range;
use std::sync::Arc;

use crate::directory::{DirectoryOutline, DirectoryOutlineError};
use crate::inventory::{FileInventory, InventoryLookup, VirtualPath};
use crate::outline::{FileOutline, OutlineNode};
use crate::source::SourceSpan;
use crate::submission::{FileContent, SourceSession};
use crate::syntax::RustEdition;

// @trace 1
/// 同次捕获的模块源码（module sources），可供不同编译实例（crate instance）复用。
pub struct ModuleSources<'inventory> {
    // 与 directory 捕获使用同一个清单对象，补足缺失、未列齐和根外的证据。
    inventory: &'inventory FileInventory,
    // 保存捕获时的文件状态（file content status）及共享的原文与大纲。
    directory: DirectoryOutline<'inventory>,
}

// @trace 2
/// 条件配置项（configuration option）及其值是否为真。
#[derive(Clone, Copy)]
pub struct CfgSetting<'a> {
    /// 一个 Rust 标识符（identifier）。
    pub name: &'a str,
    /// 已按 Rust 字符串规则解码的值。标志（flag）使用 `None`。
    pub value: Option<&'a str>,
    /// 此标志或键值对在给定构建中是否为真。
    pub enabled: bool,
}

// @trace 3
/// 调用方对一个模块路径请求提供的模块路径映射（module path mapping）。
#[derive(Clone, Copy)]
pub struct ModulePathMapping<'a> {
    /// 请求所依据的虚拟基准目录（virtual base directory）。
    pub base: &'a VirtualPath,
    /// 默认候选的请求，或已经按 Rust 字符串规则解码的显式请求。
    pub requested: &'a str,
    /// 在文件清单（inventory）中查询的目标虚拟路径（virtual path）。
    pub path: &'a VirtualPath,
}

// @trace 4
/// 一个编译实例（crate instance）的构建上下文（build context）。
#[derive(Clone, Copy)]
pub struct BuildContext<'a> {
    /// 由调用方在工作区会话（workspace session）内分配的编译实例标识。
    pub crate_instance_id: u64,
    /// 库根（crate root）的文件路径，相对部分必须非空。
    pub root: &'a VirtualPath,
    /// 此实例的 Rust 版本（edition）。
    pub edition: RustEdition,
    /// 被分析目标的目标三元组（target triple）。
    pub target_triple: &'a str,
    /// 调用方记录的编译模式（compilation mode）。
    pub compilation_mode: &'a str,
    /// 调用方记录的条件配置来源（configuration source）。
    pub cfg_source: &'a str,
    /// 配置是否齐备。齐备时未列出的项为假，部分配置的未列项为待定。
    pub cfg_complete: bool,
    /// 判定条件编译（conditional compilation）时使用的事实。
    pub cfg: &'a [CfgSetting<'a>],
    /// 用于默认候选和显式请求的模块路径映射（module path mapping）。
    pub path_mappings: &'a [ModulePathMapping<'a>],
}

// @trace 5
/// 模块构建预算（module build budget）。处理下一项会超过上限时保留已有结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ModuleBudget {
    /// 可处理的不同解析键（parse key）数，可为零。
    pub files: u32,
    /// 可保留的模块实例（module instance）数，包含预留的根。
    pub nodes: NonZeroU32,
    /// 可保留的路径候选（path candidate）条数，包含根的显式路径，可为零。
    pub candidates: u32,
}

// @trace 6
/// 一个编译实例（crate instance）的只读逻辑模块树（logical module tree）。
///
/// 用同一份捕获和不同构建上下文（build context）可构建多棵树。结果保留原声明、
/// 可确认的路径和定义，以及阻止继续展开的条件、文件或语法状态。
pub struct ModuleTree<'a> {
    sources: &'a ModuleSources<'a>,
    context: BuildContext<'a>,
    // 先序（preorder）记录，父项在其所有连续后代之前，根位于首项。
    records: Vec<ModuleRecord>,
    // 已选的 Rust 文件按文件标识（file ID）复用捕获内容与采用的大纲。
    files: Vec<ModuleFile<'a>>,
    // 每个模块实例的候选连续保存，保持各自证据的检查顺序。
    candidates: Vec<CandidateRecord<'a>>,
    // 反向索引（reverse index）按先序保留模块记录的下标。按根与原样相对路径
    // 查询候选位置时，直接借用调用方的路径文字作为键，无需分配路径副本。
    file_index: BTreeMap<u64, Vec<usize>>,
    candidate_index: BTreeMap<u64, BTreeMap<String, Vec<usize>>>,
    limit: Option<ModuleLimit>,
}

struct ModuleRecord {
    parent: Option<usize>,
    // 子树之后的首个下标，可等于 records.len()。
    subtree_end: usize,
    // 以文件下标和单文件大纲中的先序下标定位原声明。
    declaration: Option<(usize, usize)>,
    name: ModuleName,
    lexical_scope: Option<SourceSpan>,
    activity: ModuleActivity,
    resolution: ModuleResolution,
    candidates: Range<usize>,
    // 选中的 Rust 文件在 files 中的下标。等待内容时也可有该下标。
    file: Option<usize>,
    // 已读取定义的范围。文件使用整份源码，内联模块使用主体（module body）。
    definition: Option<SourceSpan>,
}

enum ModuleName {
    Absent,
    // 原名已符合 NFC（Normalization Form C），查询时借用去除 r# 后的名称。
    Original,
    // 仅在规范化（normalization）实际改变名称时保存独立字符串。
    Normalized(String),
}

struct ModuleFile<'a> {
    path: &'a VirtualPath,
    content: FileContent<'a>,
    // 复用附入捕获的共享大纲，或持有在同一份已发布原文上建立的大纲。
    outline: Option<Arc<FileOutline>>,
}

struct CandidateRecord<'a> {
    base: VirtualPath,
    requested: String,
    path: Option<VirtualPath>,
    // 查询结果只借用原清单，路径文字可由构建产生并独立持有。
    lookup: Option<InventoryLookup<'a>>,
}

// @trace 7
/// 借用所属逻辑模块树（logical module tree）中的一个模块实例（module instance）。
///
/// 复制时只复制树的借用和位置。原声明和定义继续使用相应的单文件大纲（file outline）。
#[derive(Clone, Copy)]
pub struct ModuleNode<'a> {
    tree: &'a ModuleTree<'a>,
    index: usize,
}

// @trace 8
/// 一个路径候选（path candidate）及其文件清单（inventory）证据。
pub struct ModuleCandidate<'a> {
    /// 请求时使用的基准目录。
    pub base: &'a VirtualPath,
    /// 默认候选的请求，或已经按 Rust 字符串规则解码的显式请求。
    pub requested: &'a str,
    /// 查询所用的虚拟路径（virtual path）。尚无有效解释时为 `None`。
    pub path: Option<&'a VirtualPath>,
    /// 此路径的清单查询证据。还没有路径可查时为 `None`。
    pub lookup: Option<InventoryLookup<'a>>,
}

// @trace 9
/// 已取得的位置、单文件大纲（file outline）及其同源的模块定义（module definition）。
pub struct ModuleDefinition<'a> {
    /// 定义所在的虚拟文件路径。
    pub path: &'a VirtualPath,
    /// 定义文件使用所选 Rust 版本（edition）的单文件大纲。
    pub outline: &'a FileOutline,
    /// 文件定义的整份原文，或内联模块主体（module body）的源码位置（source span）。
    pub span: SourceSpan,
}

// @trace 10
/// 模块实例（module instance）在本次构建中的激活状态（activity）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ModuleActivity {
    /// 控制此实例的条件均确认为真。
    Active,
    /// 至少有一项控制此实例的条件确认为假。
    Inactive,
    /// 尚无足够证据确定条件。
    Pending,
}

// @trace 11
/// 模块解析结果（module resolution），描述定义是否取得及为何停止。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ModuleResolution {
    /// 模块已失活或声明侧条件待定，尚未确定文件或主体。
    NotEvaluated,
    /// 已取得定义。是否可展开由激活状态（activity）一并说明。
    Resolved,
    /// 尚待文件清单（inventory）列齐相关范围。
    WaitingForInventory,
    /// 清单确认所需路径缺失。
    Missing,
    /// 所需路径落在未登记的虚拟根中。
    OutsideRoots,
    /// 两种默认请求均命中已登记条目，包括命中同一条目的情况。
    AmbiguousPath,
    /// 当前请求需要调用方提供模块路径映射（module path mapping）。
    NeedsPathMapping,
    /// 请求无效，例如包含 NUL 或块中的外置声明缺少所需的显式路径。
    InvalidPath,
    /// 影响激活或有效路径的属性（attribute）无效。
    InvalidAttribute {
        /// 无效属性在原文中的源码位置（source span）。
        span: SourceSpan,
    },
    /// 已选择的条目不是登记的 Rust 文件。
    NotRustSource,
    /// 已选择 Rust 文件，仍在等待可用源码。
    WaitingForSource,
    /// 已选择 Rust 文件，仍无可读版本且有编码失败或不可用记录。
    SourceUnavailable,
    /// 语法恢复（error recovery）保留了声明，但无法可靠确定其关系。
    IncompleteSyntax,
    /// 同一父实例、同一词法容器（lexical container）内存在已确认的激活同名项。
    DuplicateName,
    /// 进入外置文件会重新进入当前活跃祖先链中的文件。
    Cycle,
    /// 达到模块构建预算（module build budget），该项尚未完成。
    LimitReached,
}

// @trace 12
/// 停止原因（stop reason），记录首次需要超过模块构建预算（module build budget）的位置。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ModuleLimit {
    /// 需要处理的解析键（parse key）数将超过文件上限。
    Files {
        /// 相关声明的源码位置（source span）。根或没有可确认的位置时为 `None`。
        at: Option<SourceSpan>,
    },
    /// 需要加入的模块实例（module instance）数将超过节点上限。
    Nodes {
        /// 第一个未加入声明的源码位置（source span），如可确认。
        at: Option<SourceSpan>,
    },
    /// 需要保留的路径候选（path candidate）数将超过候选上限。
    Candidates {
        /// 相关声明的源码位置（source span）。根或没有可确认的位置时为 `None`。
        at: Option<SourceSpan>,
    },
}

// @trace 13
/// 在展开前发现的构建输入错误（build input error）。
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ModuleBuildError {
    /// 库根（crate root）的相对路径为空。
    InvalidRoot,
    /// 条件配置项（configuration option）的名称不是一个 Rust 标识符（identifier）。
    InvalidCfg {
        /// 项在输入切片中的下标。
        index: usize,
    },
    /// 同一条件配置项被声明为不同的真假值。
    ConflictingCfg {
        /// 首次指出此条件的输入下标。
        first: usize,
        /// 发生冲突的输入下标。
        second: usize,
    },
    /// 模块路径映射（module path mapping）的请求含 NUL。
    InvalidPathMapping {
        /// 映射在输入切片中的下标。
        index: usize,
    },
    /// 相同的基准及请求对应了不同的路径。
    ConflictingPathMapping {
        /// 首次指出此映射的输入下标。
        first: usize,
        /// 发生冲突的输入下标。
        second: usize,
    },
}

impl<'inventory> ModuleSources<'inventory> {
    // @trace 14
    /// 从同一份文件清单（inventory）和输入会话（input session）捕获模块源码。
    ///
    /// `outlines` 可为空，或按任意顺序提供与最近成功原文同源的大纲。
    /// 返回后可继续写入或释放会话。构建所见的文件状态仍来自这次捕获。
    ///
    /// # 错误（Errors）
    ///
    /// 将 [`DirectoryOutline::capture`] 报告的清单或大纲错误原样返回。
    pub fn capture(
        inventory: &'inventory FileInventory,
        session: &SourceSession,
        outlines: impl IntoIterator<Item = Arc<FileOutline>>,
    ) -> Result<Self, DirectoryOutlineError> {
        // 完整复用目录捕获的身份、发布和同源校验。成功后再保存原清单借用。
        Self::capture_inner(inventory, session, outlines)
    }

    /// 借用同次捕获的目录大纲（directory outline），包括未挂接的文件。
    pub fn directory(&self) -> &DirectoryOutline<'inventory> {
        self.directory_inner()
    }
}

impl<'a> ModuleTree<'a> {
    // @trace 15
    /// 用捕获的模块源码（module sources）构建一个编译实例（crate instance）的树。
    ///
    /// 模块解析使用捕获的清单和源码，按给定条件配置及路径映射解释 Rust 声明。
    /// 每次构建只处理每个已选解析键（parse key）一次。后续遇到该文件的模块实例复用
    /// 先前结果，文件预算只计一次。已提供的同源且版本匹配的单文件大纲由各实例共享。
    /// 构建可能解析已发布的 Rust 源码，沿用 [`crate::syntax::ParsedFile::parse`]
    /// 的资源及恐慌（panic）边界。正常完成或达到预算时均返回可读的树。
    ///
    /// # 错误（Errors）
    ///
    /// 先核对根参数，再依输入顺序核对配置项和路径映射。首个输入错误结束构建。
    /// 源码错误、缺少文件及预算停止保留在成功返回的树中。
    pub fn build(
        sources: &'a ModuleSources<'a>,
        context: BuildContext<'a>,
        budget: ModuleBudget,
    ) -> Result<Self, ModuleBuildError> {
        // 校验后预留根。按父项核对同级条件、路径及重名，再按先序展开可解析定义。
        // 清单查找提供路径证据，目录捕获提供 Rust 文件的内容及匹配版本的大纲。
        // 只在需要源码事实时取得解析结果，复用或建立同源大纲，完成反向索引后交付。
        Self::build_inner(sources, context, budget)
    }

    /// 借用本树采用的构建上下文（build context）。
    pub fn context(&self) -> &BuildContext<'a> {
        self.context_inner()
    }

    /// 读取根模块实例（module instance）。部分结果也包含根。
    pub fn root(&self) -> ModuleNode<'_> {
        self.root_inner()
    }

    /// 从根开始按先序（preorder）迭代（iteration）所有已保留的模块实例。
    pub fn nodes(&self) -> impl Iterator<Item = ModuleNode<'_>> + '_ {
        self.nodes_inner()
    }

    /// 依先序（preorder）查询使用该文件的根、内联模块及已选路径的外置模块。
    ///
    /// 包括已选中但尚在等待内容的 Rust 文件。仅为候选的文件通过路径查找。
    pub fn instances_for_file(&self, file_id: u64) -> impl Iterator<Item = ModuleNode<'_>> + '_ {
        self.instances_for_file_inner(file_id)
    }

    /// 依先序（preorder）查询曾记录该候选路径的模块实例（module instance）。
    ///
    /// 包括证据为待列齐或已确认缺失的路径。每个实例最多返回一次。迭代器（iterator）
    /// 借用树，查询路径可在取得迭代器后释放。
    pub fn candidates_for_path(
        &self,
        path: &VirtualPath,
    ) -> impl Iterator<Item = ModuleNode<'_>> + '_ {
        self.candidates_for_path_inner(path)
    }

    // 同一目录捕获中已发布的 Rust 源码。可查未挂接到逻辑树的生成文件。
    pub(crate) fn published_source(
        &self,
        file_id: u64,
    ) -> Option<(&VirtualPath, &crate::source::SourceText)> {
        self.published_source_inner(file_id)
    }

    /// 返回第一次需要超过预算（budget）时的停止原因（stop reason）。
    pub fn limit_reached(&self) -> Option<ModuleLimit> {
        self.limit_reached_inner()
    }
}

impl<'a> ModuleNode<'a> {
    // @trace 16
    /// 读取去除 `r#` 并以 NFC（Normalization Form C）规范化的逻辑名称。
    ///
    /// 根及无法确认名称的声明返回 `None`。原拼写可通过 [`Self::declaration`] 查询。
    pub fn name(&self) -> Option<&'a str> {
        self.name_inner()
    }

    /// 读取原声明在对应单文件大纲（file outline）中的精确条目。根返回 `None`。
    pub fn declaration(&self) -> Option<OutlineNode<'a>> {
        self.declaration_inner()
    }

    /// 读取声明最近的块作用域（block scope）源码范围，若有可确认的范围。
    pub fn lexical_scope(&self) -> Option<SourceSpan> {
        self.lexical_scope_inner()
    }

    /// 读取直接父模块实例（module instance）。根返回 `None`。
    pub fn parent(&self) -> Option<Self> {
        self.parent_inner()
    }

    /// 按源码顺序迭代（iteration）直接子模块实例（module instance）。
    pub fn children(&self) -> impl Iterator<Item = Self> + 'a {
        self.children_inner()
    }

    /// 按先序（preorder）遍历（traversal）全部后代，从当前实例之后开始。
    pub fn descendants(&self) -> impl Iterator<Item = Self> + 'a {
        self.descendants_inner()
    }

    /// 读取控制该实例的条件所确定的激活状态（activity）。
    pub fn activity(&self) -> ModuleActivity {
        self.activity_inner()
    }

    /// 读取本次构建记录的模块解析结果（module resolution）。
    pub fn resolution(&self) -> ModuleResolution {
        self.resolution_inner()
    }

    /// 依检查顺序读取为该实例保留的路径候选（path candidate）。
    pub fn candidates(&self) -> impl Iterator<Item = ModuleCandidate<'a>> + 'a {
        self.candidates_inner()
    }

    /// 读取已选 Rust 文件的捕获状态与最近成功发布的源码。
    ///
    /// 尚无已选 Rust 文件时为 `None`。内联模块使用其所在文件的状态。
    pub fn content(&self) -> Option<FileContent<'a>> {
        self.content_inner()
    }

    // 只在同一个实际树对象中提供实例位置。跨构建的同名模块有独立身份。
    pub(crate) fn index_in(&self, tree: &ModuleTree<'_>) -> Option<usize> {
        self.index_in_inner(tree)
    }

    /// 读取已取得的同源模块定义（module definition）。
    ///
    /// 可读取已经确认位置的定义，包括其状态目前禁止展开子项时。
    pub fn definition(&self) -> Option<ModuleDefinition<'a>> {
        self.definition_inner()
    }
}

impl fmt::Display for ModuleBuildError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(formatter)
    }
}

impl std::error::Error for ModuleBuildError {}

include!("module_tree_inner.rs");
