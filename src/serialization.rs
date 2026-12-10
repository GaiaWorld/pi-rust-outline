//! 可替换编解码器（codec）和五类只读结果的便携档案（archive）。

use crate::comments::{CommentExtraction, CommentIndex};
use crate::dependencies::CrateDependencies;
use crate::diff::{DiffInput, DiffOptions, OutlineDiff, OutlineMapping, SyntaxDiff};
use crate::directory::DirectoryOutline;
use crate::inventory::FileInventory;
use crate::module_tree::ModuleTree;
use crate::outline::{FileOutline, OutlineNode};
use crate::symbols::{SymbolDiff, SymbolIndex, SymbolOccurrence};
use crate::syntax::{ParsedFile, RustEdition, SyntaxElement};
#[cfg(feature = "json")]
use std::borrow::Cow;
use std::sync::Arc;
use std::{fmt, io};

// @trace 1
/// 文件、目录和逻辑模块大纲等既有档案（archive）使用的格式版本。
pub const ARCHIVE_VERSION: u32 = 1;

const MODULE_ARCHIVE_VERSION: u32 = 2;
const SYMBOL_ARCHIVE_VERSION: u32 = 3;

/// 本库接受的档案类别（archive kind）。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ArchiveKind {
    /// 具体语法树（CST）。
    Syntax,
    /// 文件、目录或逻辑模块的大纲。
    Outline,
    /// 两份语法结果的比较。
    SyntaxDiff,
    /// 两份大纲结果的比较。
    OutlineDiff,
    /// 结构化注释提取（comment extraction）。
    CommentExtraction,
    /// 完整单文件具体语法树（CST）的快照补丁（snapshot patch）。
    SyntaxPatch,
    /// 完整单文件大纲（file outline）的快照补丁（snapshot patch）。
    OutlinePatch,
    /// 同一 crate 或工作区（workspace）在一个版本的目录及 Rust 文件结构。
    ModuleSnapshot,
    /// 两份模块树快照（snapshot）的结构差异及可选文件提示。
    ModuleDiff,
    /// 模块树快照（snapshot）的结构补丁（patch）。
    ModulePatch,
    /// 一份完整的符号索引（symbol index）。
    SymbolIndex,
    /// 两份符号索引的语义差异（semantic diff）。
    SymbolDiff,
    /// 可重放到匹配符号索引上的补丁（patch）。
    SymbolPatch,
}

impl ArchiveKind {
    fn format_version(self) -> u32 {
        match self {
            Self::ModuleSnapshot | Self::ModuleDiff | Self::ModulePatch => MODULE_ARCHIVE_VERSION,
            Self::SymbolIndex | Self::SymbolDiff | Self::SymbolPatch => SYMBOL_ARCHIVE_VERSION,
            _ => ARCHIVE_VERSION,
        }
    }
}

// @trace 2
/// 从已经取得的结果中明确选择要保存的内容。
#[non_exhaustive]
pub enum ArchiveInput<'a> {
    /// 选择语法节点或词元，包含其子项和适用诊断。
    Syntax(SyntaxElement<'a>),
    /// 单文件大纲和该次诊断。
    FileOutline(&'a FileOutline),
    /// 目录捕获和已有的单文件大纲。
    Directory {
        /// 原目录大纲。
        directory: &'a DirectoryOutline<'a>,
        /// 从捕获读取大纲所用的 Rust 版本。
        edition: RustEdition,
    },
    /// 逻辑模块树的关系、原声明及可选外部库证据。
    Modules {
        /// 原逻辑模块树。
        tree: &'a ModuleTree<'a>,
        /// 可选的同树证据。
        dependencies: Option<&'a CrateDependencies<'a>>,
    },
    /// 语法比较及独立的两端身份。
    SyntaxDiff(&'a SyntaxDiff<'a>),
    /// 大纲比较及独立的两端身份。
    OutlineDiff(&'a OutlineDiff<'a>),
    /// 注释提取、相关原文和归属证据。
    CommentExtraction(&'a CommentExtraction),
}

/// 一次操作允许的输入、输出和档案规模。零值有效。
///
/// 回读先限制编码字节数，再调用编解码器（codec）。条目和文本限额用于检查返回的
/// 档案（archive）。编解码器在返回前的内存分配由其实现负责。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveLimits {
    /// 由编解码器（codec）接收或产生的编码字节数上限。
    pub encoded_bytes: u32,
    /// 档案（archive）的文件、记录、字段及重复字段成员总数上限。
    pub entries: u32,
    /// 包含原文的独立文本总字节数上限。
    pub text_bytes: u64,
}

impl Default for ArchiveLimits {
    fn default() -> Self {
        Self {
            encoded_bytes: 64 * 1024 * 1024,
            entries: 250_000,
            text_bytes: 32 * 1024 * 1024,
        }
    }
}

/// 最先超过的档案预算（archive limit）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ArchiveLimit {
    /// 编解码调用的原始字节数。
    EncodedBytes,
    /// 档案内的实际对象和成员数。
    Entries,
    /// 完整保存的文本字节数。
    TextBytes,
}

/// 不能构造、验证或绑定档案的原因。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ArchiveError {
    /// 当前库未支持此格式版本。
    Version(u32),
    /// 回读类别与调用方明确期望的类别不一致。
    Kind(ArchiveKind),
    /// 此表项的文件身份、路径或 Rust 版本无效。
    File(u32),
    /// 此记录的所属类别、层级、关联或源码位置无效。
    Record(u32),
    /// 提供的视图与相应文件的版本、规则或原文字节不同。
    Source(u32),
    /// 此记录的注释身份或实际归属与已有索引（index）的证据不符。
    Association(u32),
    /// 该记录归属的语法节点在给出的大纲中没有投影（projection）。
    Projection(u32),
    /// 外部依赖证据属于其它逻辑模块树。
    Dependencies,
    /// 此操作超出明确的资源上限。
    Limit(ArchiveLimit),
}

/// 操作中的档案错误或编解码器（codec）本身的错误。
#[derive(Debug)]
#[non_exhaustive]
pub enum CodecError<E> {
    /// 档案（archive）和本次操作的校验错误。
    Archive(ArchiveError),
    /// 由注入的编解码器产生的原始错误。
    Codec(E),
}

// @trace 3
/// 便携虚拟路径（virtual path）。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArchivePath {
    /// 规范十进制字符串形式的 u64 虚拟根标识。
    pub root_id: String,
    /// 相对原拼写，空字符串表示虚拟根。
    pub relative: String,
}

/// 已知文件身份与可用的完整原文。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArchiveFile {
    /// 规范十进制字符串形式的 u64 文件标识。
    pub file_id: String,
    /// 规范十进制字符串形式的 u64 修订号。
    pub revision: String,
    /// 已知 Rust 版本（edition），使用 2015、2018、2021 或 2024。
    pub edition: Option<u32>,
    /// 有路径证据时保留其完整虚拟身份。
    pub path: Option<ArchivePath>,
    /// 原始 UTF-8 文本。比较端只公开位置时此项为空。
    pub text: Option<String>,
}

/// 指向档案文件表的半开字节范围。存在原文时可核验 UTF-8 边界。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ArchiveSpan {
    /// 文件表的下标。
    pub file: u32,
    /// 原始开始字节，包含。
    pub start: u32,
    /// 原始末尾字节，不包含。
    pub end: u32,
}

/// 可在匹配语法或大纲视图核验的原归属位置。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArchiveAnchor {
    /// 原归属节点的完整源码区间。
    pub span: ArchiveSpan,
    /// 从该文件语法根计算的绝对深度。
    pub depth: u32,
    /// 固定解析器的种类名称。
    pub syntax_kind: String,
    /// 已有归属规则的证据类型。
    pub ownership: String,
}

/// 独立于解析器内部枚举号的档案记录角色。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(rename_all = "snake_case")
)]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum RecordKind {
    /// 具体语法树节点（syntax node）。
    SyntaxNode,
    /// 具体语法树词元（syntax token）。
    SyntaxToken,
    /// 大纲条目，包含声明或物理容器。
    OutlineNode,
    /// 虚拟目录。
    Directory,
    /// 原文件或捕获文件。
    File,
    /// 逻辑模块实例。
    Module,
    /// 已确认外部库。
    Dependency,
    /// 一个逻辑模块的路径候选（path candidate）。
    ModuleCandidate,
    /// 语法或自定义诊断。
    Diagnostic,
    /// 一组比较及完成状态。
    Diff,
    /// 比较的一侧。
    Side,
    /// 一条差异（change）。
    Change,
    /// 一条变化的关联实体。
    Subject,
    /// 不能确认变化的原因和候选。
    Uncertain,
    /// 请求或实际模块路径中的一段。
    PathStep,
    /// 实际构建上下文。
    Build,
    /// 已有配置项。
    Cfg,
    /// 由宿主提供的模块路径映射。
    PathMapping,
    /// 一次注释提取及其总体状态。
    Extraction,
    /// 一条结构化提取结果。
    Extracted,
    /// 实际注释词元（comment token）。
    Comment,
    /// 一个原注释组的运行结果。
    CommentRun,
}

/// 稳定类型的档案字段值。位置始终指向本档案的原文表。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(
        tag = "type",
        content = "value",
        rename_all = "snake_case",
        deny_unknown_fields
    )
)]
#[derive(Clone, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum ArchiveValue {
    /// 文字数据。
    Text(String),
    /// 规范十进制字符串保存的 u64 值。
    Id(String),
    /// 真值。
    Flag(bool),
    /// 32 位无符号计数或长度。
    Count(u32),
    /// 一处位置。
    Span(ArchiveSpan),
    /// 有序的位置集合。
    Spans(Vec<ArchiveSpan>),
    /// 有序的文本集合。
    Texts(Vec<String>),
    /// 可验证的虚拟路径。
    Path(ArchivePath),
    /// 按名称保存的调用方字段。
    Pairs(Vec<(String, String)>),
    /// 本档案中另一个记录的下标。
    Record(u32),
    /// 本档案中一个文件的下标。
    File(u32),
}

/// 单条记录的具名字段。每条记录内的名称唯一。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArchiveField {
    /// 字段的稳定名称。
    pub name: String,
    /// 字段的已知类型和值。
    pub value: ArchiveValue,
}

/// 一条可独立遍历的记录。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArchiveRecord {
    /// 上级记录，位于本记录前。根记录为空。
    pub parent: Option<u32>,
    /// 记录在该视图中的角色。
    pub kind: RecordKind,
    /// 语法种类、声明类型、变化状态或其它明确的文本种类。
    pub type_name: String,
    /// 可读取的原名称。匿名实体保留空值。
    pub name: Option<String>,
    /// 该记录主要对应的原文区间。
    pub span: Option<ArchiveSpan>,
    /// 注释及提取记录已有的归属证据。
    pub owner: Option<ArchiveAnchor>,
    /// 本角色提供的结构字段。
    pub fields: Vec<ArchiveField>,
}

/// 可直接传给其它编解码器的档案（archive）。
#[cfg_attr(
    feature = "json",
    derive(serde::Serialize, serde::Deserialize),
    serde(deny_unknown_fields)
)]
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Archive {
    /// 格式版本。
    pub version: u32,
    /// 原结果类别。
    pub kind: ArchiveKind,
    /// 原文表。各记录通过本表下标区分来源。
    pub files: Vec<ArchiveFile>,
    /// 确定顺序的平坦记录。
    pub records: Vec<ArchiveRecord>,
}

// @trace 7
/// 一个模块实例（module instance）在逻辑模块树（logical module tree）档案中的路径。
#[derive(Debug, Eq, PartialEq)]
pub struct ArchiveModulePath<'a> {
    /// 本档案 `records` 中从零开始的下标（index）。
    pub module_record: u32,
    /// 定义所在文件的虚拟路径（virtual path），借用本档案。
    pub file_path: &'a ArchivePath,
    /// 从根向下排列的模块名，借用本档案。形式同 [`ModuleNode::name`](crate::module_tree::ModuleNode::name)。
    /// 根模块使用空列表。
    pub segments: Vec<&'a str>,
}

// @trace 9
/// 模块树快照（snapshot）的范围。标识由宿主（host）分配，同一范围的各版本共用。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ModuleScope {
    /// 单个编译单元（crate）的稳定标识。
    Crate(u64),
    /// 工作区（workspace）的稳定标识。
    Workspace(u64),
}

/// 同一文件或同一模块树的两份快照（snapshot）之间可独立传输的数据。
#[derive(Debug)]
pub struct SnapshotUpdate {
    /// 单文件比较保留两侧版本和位置。模块树比较保留目录、文件标识及路径的变化。
    pub diff: Archive,
    /// 可应用于匹配旧快照的补丁（patch）。
    pub patch: Archive,
}

// @trace 4
/// 可由调用方实现的线程安全编解码特征（codec trait）。
///
/// 实例通过 Arc 注入并可被并发同步调用。错误由实现返回。库在调用前和交付后按本次预算
/// 检查档案。解码前只检查编码字节数。实现负责自身资源用法及通过输出写入器报告错误。
pub trait Codec: Send + Sync {
    /// 实现自己的可读取错误类型。
    type Error: std::error::Error + Send + Sync + 'static;

    /// 把已经校验的档案写出。写入器按完整编码的字节数限制输出。
    fn encode(&self, archive: &Archive, output: &mut dyn io::Write) -> Result<(), Self::Error>;

    /// 从一份完整编码得到独立数据。返回后仍由库核对档案合同。
    fn decode(&self, input: &[u8]) -> Result<Archive, Self::Error>;
}

/// 持有同一个实际编解码器（codec）和固定预算的操作入口。
pub struct Serializer<C> {
    codec: Arc<C>,
    limits: ArchiveLimits,
}

/// 对指定的原文及视图完成一次核验后的借用。
pub struct ArchiveBinding<'a, T> {
    archive: &'a Archive,
    file: u32,
    view: &'a T,
    index: &'a CommentIndex,
}

/// 与一份视图档案核对过原文证据的符号索引借用。
pub struct SymbolArchiveBinding<'a> {
    archive: &'a Archive,
    index: &'a SymbolIndex,
    sources: Vec<Option<(crate::source::FileVersion, RustEdition)>>,
}

/// 可选的 UTF-8 JSON 默认编解码器（default JSON codec）。
#[cfg(feature = "json")]
#[derive(Default)]
pub struct JsonCodec;

/// gzip 压缩级别。合法级别为 0 到 9，默认值为 6。
#[cfg(feature = "json")]
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct CompressLevel(u8);

#[cfg(feature = "json")]
impl CompressLevel {
    /// 校验并构造压缩级别。0 级仍使用 gzip 格式。
    pub fn new(level: u8) -> pi_result::Result<Self> {
        Self::new_inner(level)
    }
}

#[cfg(feature = "json")]
impl Default for CompressLevel {
    fn default() -> Self {
        Self(6)
    }
}

#[cfg(feature = "json")]
impl Serializer<JsonCodec> {
    /// 将一份经过校验的档案（archive）编码为带包头的传输包，使用 6 级 gzip。
    ///
    /// `ArchiveLimits::encoded_bytes` 同时约束原始 JSON 和传输包的字节数。
    pub fn encode_transport(&self, archive: &Archive) -> pi_result::Result<Vec<u8>> {
        self.encode_transport_with_compression(archive, Some(CompressLevel::default()))
    }

    /// 编码一份档案的传输包。`Some(level)` 使用指定的 gzip 级别，`None` 使用原始 JSON。
    ///
    /// 接收端使用 [`Self::decode_transport`]，从包头识别压缩方式。
    pub fn encode_transport_with_compression(
        &self,
        archive: &Archive,
        compress: Option<CompressLevel>,
    ) -> pi_result::Result<Vec<u8>> {
        // 两种视图及补丁的完整回读见 tests/snapshot_patch.rs 的传输重放测试。
        let payload = self
            .encode(archive)
            .map_err(|error| transport_codec_error(error, ErrorKind::Internal))?;
        self.codec
            .pack_transport(&payload, compress, self.limits.encoded_bytes)
    }

    /// 读取一份完整传输包，按包头解压，再校验档案及可选类别。
    ///
    /// 传输包及展开后的 JSON 都受 `ArchiveLimits::encoded_bytes` 约束。
    /// 损坏的包、未知版本或压缩方式以及超出限额均返回错误。
    pub fn decode_transport(
        &self,
        input: &[u8],
        expected: Option<ArchiveKind>,
    ) -> pi_result::Result<Archive> {
        // 包头、完整 gzip 流及限额见 tests/snapshot_patch.rs 的传输错误测试。
        let payload = self
            .codec
            .unpack_transport(input, self.limits.encoded_bytes)?;
        self.decode(&payload, expected)
            .map_err(|error| transport_codec_error(error, ErrorKind::Corrupted))
    }
}

#[cfg(feature = "json")]
impl JsonCodec {
    fn pack_transport(
        &self,
        payload: &[u8],
        compress: Option<CompressLevel>,
        limit: u32,
    ) -> pi_result::Result<Vec<u8>> {
        self.pack_transport_inner(payload, compress, limit)
    }

    fn unpack_transport<'a>(
        &self,
        input: &'a [u8],
        limit: u32,
    ) -> pi_result::Result<Cow<'a, [u8]>> {
        self.unpack_transport_inner(input, limit)
    }
}

// 内部设计（internal design）。
// 从实际选择取得原文和记录。档案在输入输出两端都检查版本、层级、范围和资源。
// 注释归属先核对整份原文及 Rust 版本，再以实际注释及其归属确认档案（archive）的定位证据。
// 编解码借用一个共享对象，同步执行，输出写入器按本次预算接受字节。
// 模块树快照（snapshot）由已登记的目录和 Rust 文件构成。路径按数字根标识及原相对字节
// 排序，虚拟根挂在档案根下，其余节点的父下标指向直接上级目录。文件标识唯一。差异（diff）逐路径核对，把节点变化写成
// 先子后父的删除与先父后子的新增。修改时间提示只约束两端相同路径上的同一个文件。
// 模块树补丁（patch）校验范围、版本与基础摘要，合并后的输出重建父下标并检查目标摘要。
// 捕获、比较与重放在调用线程完成，每次操作独立检查预算。失败时输入仍可重复读取。

impl<C: Codec> Serializer<C> {
    // @trace 5
    /// 使用调用方提供的编解码器及限额。
    pub fn new(codec: Arc<C>, limits: ArchiveLimits) -> Self {
        Self { codec, limits }
    }

    /// 借用构建时提供的实际共享实例。
    pub fn codec(&self) -> &Arc<C> {
        &self.codec
    }

    /// 从真实视图读取一份独立档案。
    pub fn capture(&self, input: ArchiveInput<'_>) -> Result<Archive, ArchiveError> {
        self.capture_inner(input)
    }

    /// 校验档案并以同一实例编码。只有完整成功时交出字节。
    pub fn encode(&self, archive: &Archive) -> Result<Vec<u8>, CodecError<C::Error>> {
        self.encode_inner(archive)
    }

    /// 限制输入长度，解码后校验格式、结构、范围及可选预期类别。
    pub fn decode(
        &self,
        input: &[u8],
        expected: Option<ArchiveKind>,
    ) -> Result<Archive, CodecError<C::Error>> {
        self.decode_inner(input, expected)
    }

    /// 比较同一文件的两份完整具体语法树（CST），并构造补丁（patch）。
    ///
    /// 两侧文件标识须相同，可以跨越中间修订。相同修订的数据须完全相等。
    /// `options` 控制语义差异（diff）的内容和预算（budget）。补丁重建完整档案，
    /// 包含全部原文、语法元素及诊断。"部分"或"受限"的比较状态在差异档案中保留。
    pub fn capture_syntax_update(
        &self,
        before: DiffInput<&ParsedFile>,
        after: DiffInput<&ParsedFile>,
        options: DiffOptions,
    ) -> pi_result::Result<SnapshotUpdate> {
        self.capture_syntax_update_inner(before, after, options)
    }

    /// 比较同一文件的两份完整单文件大纲（file outline），并构造补丁（patch）。
    ///
    /// `mapping` 适用规则与 [`OutlineDiff::compare`](crate::diff::OutlineDiff::compare) 相同。
    /// 调用方可独立传输可显示的差异（diff）和可应用的补丁。函数体编辑即使没有大纲差异，
    /// 也会通过补丁更新原文、位置和诊断。
    pub fn capture_outline_update<'a>(
        &self,
        before: DiffInput<&'a FileOutline>,
        after: DiffInput<&'a FileOutline>,
        options: DiffOptions,
        mapping: &[OutlineMapping<'a>],
    ) -> pi_result::Result<SnapshotUpdate> {
        self.capture_outline_update_inner(before, after, options, mapping)
    }

    // @trace 10
    /// 将清单中的目录和 Rust 文件捕获为一份模块树快照（snapshot）。
    ///
    /// `input.snapshot` 为宿主在 `scope` 内分配的版本标识。文件保留清单中的文件标识和路径。
    /// 用于反映实际文件系统时，请提供同一观察范围内成功列齐的清单。操作同步运行并检查档案预算。
    pub fn capture_module_snapshot(
        &self,
        scope: ModuleScope,
        input: DiffInput<&FileInventory>,
    ) -> pi_result::Result<Archive> {
        self.capture_module_snapshot_inner(scope, input)
    }

    // @trace 11
    /// 对比同一范围的两份模块树快照（snapshot），产生可独立传输的差异（diff）和补丁（patch）。
    ///
    /// 版本可向前、向后或跨越中间快照。相同版本必须具有相同结构。节点变化以删除或新增表达。
    /// `files_with_changed_mtime` 在比较同一版本时须为空。其余情况下，其中的标识须在两侧
    /// 指向相同路径上的同一个文件。
    /// 这些标识只在差异中提示文件内容可能变化。操作同步运行，借用两端并检查预算。
    pub fn capture_module_update(
        &self,
        before: &Archive,
        after: &Archive,
        files_with_changed_mtime: &[u64],
    ) -> pi_result::Result<SnapshotUpdate> {
        self.capture_module_update_inner(before, after, files_with_changed_mtime)
    }

    /// 将完整的只读索引捕获为便携档案（archive）。
    pub fn capture_symbol_index(&self, index: &SymbolIndex) -> pi_result::Result<Archive> {
        self.capture_symbol_index_inner(index)
    }

    /// 由同一次比较产生可独立发送的符号差异（diff）和补丁（patch）。
    pub fn capture_symbol_update(&self, diff: &SymbolDiff<'_>) -> pi_result::Result<SnapshotUpdate> {
        self.capture_symbol_update_inner(diff)
    }

    /// 验证档案并恢复独立的只读索引。只读取档案携带的语义关系和位置。
    pub fn restore_symbol_index(&self, archive: &Archive) -> pi_result::Result<SymbolIndex> {
        self.restore_symbol_index_inner(archive)
    }

    /// 将收到的补丁（patch）应用到匹配的旧档案（archive）。
    ///
    /// 单文件补丁核对文件版本、Rust 版本（edition）、结构及内容摘要。模块树补丁核对
    /// 范围、基础快照版本、目录及文件结构的摘要。符号补丁核对对应范围及新旧索引摘要。
    /// 成功时返回新版完整档案。借用输入，应用失败时可继续读取旧档案。
    pub fn apply_patch(&self, before: &Archive, patch: &Archive) -> pi_result::Result<Archive> {
        match patch.kind {
            ArchiveKind::ModulePatch => self.apply_module_patch_inner(before, patch),
            ArchiveKind::SymbolPatch => self.apply_symbol_patch_inner(before, patch),
            _ => self.apply_patch_inner(before, patch),
        }
    }
}

impl<C> Clone for Serializer<C> {
    fn clone(&self) -> Self {
        Self {
            codec: Arc::clone(&self.codec),
            limits: self.limits,
        }
    }
}

impl Archive {
    /// 一次性核对大纲或语法档案与索引的所涉文件。随后可按本档案的记录编号查询。
    pub fn bind_symbols<'a>(&'a self, index: &'a SymbolIndex) -> pi_result::Result<SymbolArchiveBinding<'a>> {
        self.bind_symbols_inner(index)
    }
    // @trace 6
    /// 从指定文件表位置借用合法的 UTF-8 半开区间。只有位置证据时返回空。
    pub fn source_text(&self, span: ArchiveSpan) -> Option<&str> {
        self.source_text_inner(span)
    }

    // @trace 8
    /// 在 `ArchiveInput::Modules` 生成的档案中按文件标识查询模块路径（module path）。
    ///
    /// `file_id` 是 [`FileVersion::file_id`](crate::source::FileVersion::file_id)。结果按模块记录
    /// 顺序，包含根、具有名称路径的内联模块及已选中文件的外置模块。已选中的文件可以仍在
    /// 等待内容。当前档案无匹配时返回空列表。格式、视图或查询所需的证据有误时返回
    /// `pi_result` 错误，保留原始 [`ArchiveError`]。
    ///
    /// 在调用线程同步运行，纯读档案。结果分配列表，借用档案中的路径和名称。
    /// 扫描 `R` 条记录，查找 `P` 个需要候选的已选模块，排序至多 `K` 个命中，并读出
    /// `D` 段模块名。结构处理用时为 `O(R log(P+2) + K log(K+1) + D)`，另计字段
    /// 及路径字节的检查。临时空间与结果合计 `O(P + K + D + L)`，`L` 是文件路径
    /// 核验使用的相对路径字节数。调用可重复，无解析、回调（callback）、锁（lock）或 I/O。
    ///
    /// ```
    /// use pi_rust_outline::serialization::Archive;
    ///
    /// fn paths(archive: &Archive, file_id: u64) -> pi_result::Result<Vec<String>> {
    ///     Ok(archive.module_paths_for_file(file_id)?.into_iter().map(|path| {
    ///         std::iter::once("crate").chain(path.segments).collect::<Vec<_>>().join("::")
    ///     }).collect())
    /// }
    /// ```
    pub fn module_paths_for_file(&self, file_id: u64) -> pi_result::Result<Vec<ArchiveModulePath<'_>>> {
        self.module_paths_for_file_inner(file_id)
    }

    /// 核对注释档案（comment archive）的文件身份、Rust 版本和完整原文字节。
    /// 索引（index）须来自该语法结果使用的同一份原文。绑定和查询不解析源码或运行回调。
    pub fn bind_syntax<'a>(
        &'a self,
        file: u32,
        parsed: &'a ParsedFile,
        index: &'a CommentIndex,
    ) -> Result<ArchiveBinding<'a, ParsedFile>, ArchiveError> {
        self.bind_syntax_inner(file, parsed, index)
    }

    /// 核对注释档案（comment archive）的文件身份、Rust 版本和完整原文字节。
    /// 索引（index）须来自该大纲使用的同一份原文。绑定和查询不解析源码或运行回调。
    pub fn bind_outline<'a>(
        &'a self,
        file: u32,
        outline: &'a FileOutline,
        index: &'a CommentIndex,
    ) -> Result<ArchiveBinding<'a, FileOutline>, ArchiveError> {
        self.bind_outline_inner(file, outline, index)
    }
}

impl<'a> SymbolArchiveBinding<'a> {
    /// 读取指定记录内的符号。大纲使用名称或签名范围，语法档案使用所选元素的范围。
    pub fn in_record(&self, record: u32) -> pi_result::Result<Vec<SymbolOccurrence<'a>>> {
        self.in_record_inner(record)
    }
}

impl<'a> ArchiveBinding<'a, ParsedFile> {
    /// 从注释记录或提取记录定位真实语法归属。确实无归属时返回 `Ok(None)`。
    /// 记录无效或证据不符时返回错误。
    pub fn owner(&self, record: u32) -> Result<Option<SyntaxElement<'a>>, ArchiveError> {
        self.syntax_owner_inner(record)
    }
}

impl<'a> ArchiveBinding<'a, FileOutline> {
    /// 从注释记录或提取记录定位实际大纲投影（outline projection）。
    /// 确实无归属时返回 `Ok(None)`。已核归属缺少投影时返回 `ArchiveError::Projection`。
    pub fn owner(&self, record: u32) -> Result<Option<OutlineNode<'a>>, ArchiveError> {
        self.outline_owner_inner(record)
    }
}

impl fmt::Display for ArchiveError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(formatter)
    }
}

impl std::error::Error for ArchiveError {}

impl<E: fmt::Display> fmt::Display for CodecError<E> {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(formatter)
    }
}

impl<E: std::error::Error + 'static> std::error::Error for CodecError<E> {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        self.source_inner()
    }
}

#[cfg(feature = "json")]
impl Codec for JsonCodec {
    type Error = serde_json::Error;

    fn encode(&self, archive: &Archive, output: &mut dyn io::Write) -> Result<(), Self::Error> {
        json_encode_inner(archive, output)
    }

    fn decode(&self, input: &[u8]) -> Result<Archive, Self::Error> {
        json_decode_inner(input)
    }
}

include!("serialization_inner.rs");

#[cfg(feature = "json")]
include!("serialization_transport.rs");
