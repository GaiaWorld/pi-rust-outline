//! 只读快照（snapshot）、两类视图、按需语法定位及分页（pagination）。

use crate::directory::{DirectoryOutline, DirectoryOutlineError};
use crate::inventory::FileInventory;
use crate::module_tree::{BuildContext, ModuleBudget, ModuleBuildError, ModuleSources, ModuleTree};
use crate::outline::{FileOutline, OutlineLinkError, OutlineNode};
use crate::submission::SourceSession;
use crate::syntax::{ParsedFile, RustEdition, SyntaxElement, SyntaxLocation};
use std::collections::BTreeMap;
use std::fmt;
use std::num::NonZeroUsize;
use std::sync::Arc;

// @trace 1
/// 本次快照（snapshot）明确保留的视图种类。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RetainedViews {
    /// 保留具体语法树（CST）。
    Syntax,
    /// 保留单文件大纲（file outline）。
    Outline,
    /// 以共享原文同时保留两种视图。
    Both,
}

/// 保存一个已登记 Rust 文件在明确解析规则下使用的视图。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ViewRequest {
    /// 已登记的 Rust 文件标识（file ID）。
    pub file_id: u64,
    /// 此次请求所用 Rust 版本（edition）。
    pub edition: RustEdition,
    /// 选择要保留的视图。
    pub views: RetainedViews,
}

// @trace 2
/// 保存静态视图的预算（budget）。零值允许只捕获目录状态及原文。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CacheBudget {
    /// 可接纳的文件及 Rust 版本组合数。
    pub files: u32,
    /// 各接纳原文长度的总字节上限。
    pub source_bytes: u64,
}

/// 已保留视图的来源。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CacheUse {
    /// 由本次构造生成。
    Built,
    /// 复用已提供的旧快照（snapshot）中同源对象。
    Reused,
}

/// 对一项缓存请求的处理结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum CacheStatus {
    /// 已达到预算，保留原目录项及其状态。
    Budget,
    /// 当前没有已经成功发布的 Rust 原文。
    Unavailable,
    /// 已保留当前请求选择的视图。每个来源可独立读取。
    Retained {
        /// 语法结果的保存情况。
        syntax: Option<CacheUse>,
        /// 大纲的保存情况。
        outline: Option<CacheUse>,
    },
}

/// 一项请求与本次实际缓存结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CacheEntry {
    /// 按原样记录的文件、Rust 版本及选择。
    pub request: ViewRequest,
    /// 此次请求的处理结果。
    pub status: CacheStatus,
}

// @trace 3
/// 使用一份文件清单（inventory）和一次会话捕获的不可变视图集合。
///
/// 快照可在原输入会话推进或释放后继续使用。只保存明确要求的完整语法树，并通过
/// 同次目录大纲保留原文和要求的大纲。多个逻辑模块树可读取同一份捕获。
pub struct ViewSnapshot<'a> {
    id: u64,
    inventory: &'a FileInventory,
    sources: ModuleSources<'a>,
    syntax: BTreeMap<u64, Vec<Arc<ParsedFile>>>,
    cache: Vec<CacheEntry>,
}

// @trace 4
/// 从快照确认过的大纲细节。持有同源语法结果及目标位置。
pub struct SyntaxDetail {
    parsed: Arc<ParsedFile>,
    location: SyntaxLocation,
}

// @trace 5
/// 建立或读取视图时发现的输入不一致或缺失。
#[derive(Debug)]
#[non_exhaustive]
pub enum ViewError {
    /// 提供的清单与输入会话或目录捕获不一致。
    Capture(DirectoryOutlineError),
    /// 请求引用未登记或未标为 Rust 的文件。
    File(u64),
    /// 第一次请求出现后又提供相同文件及 Rust 版本。
    DuplicateRequest {
        /// 首条请求下标。
        first: usize,
        /// 重复请求下标。
        second: usize,
    },
    /// 可定位此目录条目，当前没有成功发布的原文。
    SourceUnavailable(u64),
    /// 读取尚未保留的视图需要超过字节上限。
    ByteLimit {
        /// 目标原文的大小。
        bytes: u32,
        /// 本次调用允许的大小。
        limit: u32,
    },
    /// 大纲与语法的位置或对象来源不符。
    Link(OutlineLinkError),
}

// @trace 6
/// 提供下一页结果的原迭代器。选择、借用期和游标（cursor）由此对象持有。
pub struct Pages<I> {
    entries: I,
    complete: bool,
}

/// 本页何时停止。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum PageStatus {
    /// 已达到本次条数限制。下页可继续确认是否有剩余元素。
    Full,
    /// 原迭代器已完成。
    Complete,
    /// 调用方的停止回调（callback）指示停下。仍可继续请求下一页。
    Cancelled,
}

/// 一次请求中实际读取的元素及状态。
pub struct Page<T> {
    /// 保持原迭代器产生的顺序。
    pub items: Vec<T>,
    /// 此页停止的原因。
    pub status: PageStatus,
}

// 内部设计（internal design）。
// 捕获先核清单对象、Rust 文件身份和重复键，再按请求顺序读会话。原文对象不同时
// 新建视图。只存大纲时依次生成语法和大纲，再释放语法。共用只发生在同一 Rust 版本。
// 只在条目和字节都能成功计入时创建缓存项。目录捕获携带实际保留的大纲并独立公布。
// 借用旧快照只用于比较原文对象和复制 Arc。新快照无旧目录或会话的写权限。
// 单文件读取先查缓存。未缓存时验证目标字节数，再选择重建这一文件的语法或大纲。
// 定位使用原大纲的文件、共用原文和确切位置。页从实际迭代器消费，不与其他页共享游标。

impl<'a> ViewSnapshot<'a> {
    // @trace 7
    /// 捕获会话及明确要求的保留视图。
    ///
    /// `id` 由调用方在其工作区会话（workspace session）内分配。按请求顺序处理。
    /// 首次将超过 `budget` 时停止接受新的缓存结果。仍可查询全部登记文件。
    /// 原文不可用的请求无需消耗缓存预算。已明确接纳的原文与旧快照同对象且 Rust 版本
    /// 相同时可以复用相应视图。新快照不持有旧快照。未保留的视图可通过按需查询重建。
    pub fn capture(
        id: u64,
        inventory: &'a FileInventory,
        session: &SourceSession,
        previous: Option<&ViewSnapshot<'_>>,
        requests: &[ViewRequest],
        budget: CacheBudget,
    ) -> Result<Self, ViewError> {
        Self::capture_inner(id, inventory, session, previous, requests, budget)
    }

    /// 调用方分配的快照标识（snapshot ID）。
    pub fn id(&self) -> u64 {
        self.id
    }

    /// 目录大纲（directory outline）和当时捕获的已发布原文。
    pub fn directory(&self) -> &DirectoryOutline<'a> {
        self.directory_inner()
    }

    /// 查看实际处理的缓存请求及其顺序。
    pub fn cache(&self) -> &[CacheEntry] {
        &self.cache
    }

    // @trace 8
    /// 从同次捕获构建使用所选条件配置的逻辑模块树（logical module tree）。
    pub fn modules<'tree>(
        &'tree self,
        context: BuildContext<'tree>,
        budget: ModuleBudget,
    ) -> Result<ModuleTree<'tree>, ModuleBuildError> {
        self.modules_inner(context, budget)
    }

    // @trace 9
    /// 独立取得语法结果。仅在需要新建此结果时检查文件字节上限。
    pub fn syntax(
        &self,
        file_id: u64,
        edition: RustEdition,
        byte_limit: u32,
    ) -> Result<Arc<ParsedFile>, ViewError> {
        self.syntax_inner(file_id, edition, byte_limit)
    }

    /// 独立取得大纲。仅在需要新建时检查文件字节上限，可复用缓存的语法结果。
    pub fn outline(
        &self,
        file_id: u64,
        edition: RustEdition,
        byte_limit: u32,
    ) -> Result<Arc<FileOutline>, ViewError> {
        self.outline_inner(file_id, edition, byte_limit)
    }

    // @trace 10
    /// 从同源大纲条目取得相应语法节点的位置和只读访问。
    ///
    /// 允许相邻快照共享的同一份原文。文件标识及修订号相同但对象不同的输入会被拒绝。
    pub fn details(
        &self,
        target: &OutlineNode<'_>,
        byte_limit: u32,
    ) -> Result<SyntaxDetail, ViewError> {
        self.details_inner(target, byte_limit)
    }
}

impl SyntaxDetail {
    /// 借用此次定位持有的解析结果及诊断（diagnostic）。
    pub fn parsed(&self) -> &ParsedFile {
        &self.parsed
    }

    /// 读取对应的确切语法节点。
    pub fn node(&self) -> Option<SyntaxElement<'_>> {
        self.node_inner()
    }
}

// @trace 11
/// 从给定语法元素按先序（preorder）迭代节点及词元。返回相对于选区根的深度。
///
/// 根的深度为零。词元作为根时只有它自己。迭代器（iterator）和语法元素在
/// 同一线程使用，并借用取得原元素的解析结果。
///
/// ```compile_fail
/// use pi_rust_outline::syntax::ParsedFile;
/// use pi_rust_outline::views::syntax_walk;
///
/// fn require_send<T: Send>(_: T) {}
/// fn try_move(file: &ParsedFile) {
///     require_send(syntax_walk(file.root()));
/// }
/// ```
pub fn syntax_walk(
    root: SyntaxElement<'_>,
) -> impl Iterator<Item = (usize, SyntaxElement<'_>)> + '_ {
    syntax_walk_inner(root)
}

impl<I: Iterator> Pages<I> {
    // @trace 12
    /// 取得一份迭代器的独立页状态。未读取原迭代器。
    pub fn new(entries: I) -> Self {
        Self::new_inner(entries)
    }

    /// 最多读取 `limit` 个元素。在取得下个元素前可由同步回调请求停止。
    ///
    /// 已读元素随本页返回。页满后不预读下一页。确认完成后始终返回完成。
    /// 确认完成前，先调用停止回调，再查询原迭代器是否有下一个元素。
    /// 已完成的页不再执行回调。
    /// 回调、原迭代器的恐慌（panic）及资源耗尽沿实际类型和构建配置。
    pub fn next_page(
        &mut self,
        limit: NonZeroUsize,
        stop: Option<&mut dyn FnMut() -> bool>,
    ) -> Page<I::Item> {
        self.next_page_inner(limit, stop)
    }
}

impl fmt::Display for ViewError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(formatter)
    }
}

impl std::error::Error for ViewError {}

include!("views_inner.rs");
