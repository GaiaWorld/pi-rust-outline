//! 成组输入（batch input）中的文件内容提交与逐文件发布。
//!
//! 先提供一份已校验的文件清单（inventory）。登记的 Rust 文件可交错接收，
//! 每份通过 UTF-8 校验的源码文本（source text）独立发布。
//! 当前版本的可用入口（API）和接入方式见[库文档][crate]中的成组输入一节。

use std::collections::BTreeMap;
use std::fmt;
use std::sync::Arc;

use crate::inventory::FileInventory;
use crate::source::{FileInput, FileVersion, SourceInputError, SourceText};

// @trace 1
/// 在一份文件清单（inventory）内接收并逐个发布 Rust 文件。
///
/// 文件标识（file ID）和修订号（revision）由调用方分配。同一文件在本会话内的
/// 新版修订号须大于已接纳的最新版，允许零和跳号。文件之间没有提交顺序要求。
/// 写入需要独占借用（exclusive borrow）。释放会话即可中止未完成的接收，调用方已持有的
/// 共享源码文本（source text）仍可读取。所有入口在调用线程同步执行。
pub struct SourceSession {
    // 同一份文件清单（inventory）提供当前会话的身份和 Rust 文件类别。
    inventory: Arc<FileInventory>,
    // 字节上限（byte limit）分别用于每份文件版本（file version）。
    byte_limit: u32,
    // 按文件标识（file ID）记录已接纳提交。缺少记录表示文件仍处于已声明状态。
    files: BTreeMap<u64, FileState>,
}

struct FileState {
    // 最近一次成功发布的源码。新版接收或失败时仍保留这份文本。
    published: Option<Arc<SourceText>>,
    // 为 None 时必有已发布的文本，且该文本就是最新版本。
    unpublished: Option<UnpublishedContent>,
}

enum UnpublishedContent {
    Receiving {
        input: FileInput,
        // 与 FileInput::begin 接到的声明长度（declared length）一致，用于重放和查询。
        expected_bytes: Option<u32>,
    },
    InvalidUtf8 {
        revision: u64,
        valid_up_to: u32,
        error_len: Option<u8>,
    },
    Unavailable {
        revision: u64,
        reason: String,
    },
}

// @trace 2
/// 同一个文件的最新提交状态及最近一次成功发布的文本。
///
/// 接收中或失败的新版可与最近成功文本同时存在。借用受输入会话（input session）约束。
/// 可使用 `Arc::clone` 单独持有共享文本，之后可继续写入会话。
pub struct FileContent<'a> {
    /// 最新提交状态。
    pub latest: FileContentStatus<'a>,
    /// 最近成功发布的源码文本（source text）。从未发布时为 `None`。
    pub published: Option<&'a Arc<SourceText>>,
}

// @trace 3
/// 一个登记的 Rust 文件在输入会话（input session）中的最新状态。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum FileContentStatus<'a> {
    /// 文件已声明，仍待接纳首次提交。
    Declared,
    /// 最新文件版本（file version）的连续字节仍在接收中。
    Receiving {
        /// 当前接收的文件版本（file version）。
        version: FileVersion,
        /// 可选的声明长度（declared length），以字节为单位。
        expected_bytes: Option<u32>,
        /// 已接收字节数（received bytes），即下一块新增内容的偏移。
        received_bytes: u32,
    },
    /// 最新文件版本（file version）已通过 UTF-8 校验并发布。
    Published {
        /// 已发布的文件版本（file version）。
        version: FileVersion,
    },
    /// 最新文件版本（file version）因无效 UTF-8（invalid UTF-8）结束。
    InvalidUtf8 {
        /// 发生编码错误的文件版本（file version）。
        version: FileVersion,
        /// 首个无效序列的原始字节起点。
        valid_up_to: u32,
        /// 无效序列的已知字节数。文件尾处字符不完整时为 `None`。
        error_len: Option<u8>,
    },
    /// 宿主（host）已报告最新文件版本（file version）的内容不可用。
    Unavailable {
        /// 内容不可用的文件版本（file version）。
        version: FileVersion,
        /// 宿主（host）提交的原始原因说明。
        reason: &'a str,
    },
}

// @trace 4
/// 输入会话错误（input session error），包含文件、版本或源码输入的失败原因。
#[derive(Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum SourceSessionError {
    /// 文件标识（file ID）未在本会话的文件清单（inventory）登记。
    UnknownFile {
        /// 未登记的文件标识（file ID）。
        file_id: u64,
    },
    /// 已登记文件未归为 Rust 源码。
    NonRustFile {
        /// 对应的文件标识（file ID）。
        file_id: u64,
    },
    /// 请求的修订号（revision）早于本文件已接纳的最新版。
    StaleVersion {
        /// 本次请求的文件版本（file version）。
        requested: FileVersion,
        /// 本文件已接纳的最新文件版本（file version）。
        latest: FileVersion,
    },
    /// 提交块时缺少同版活动接收，或请求完成时缺少同版活动接收及同版最新发布结果。
    NotReceiving {
        /// 本次操作指定的文件版本（file version）。
        version: FileVersion,
    },
    /// 同一文件版本（file version）的元数据、内容或操作与已接纳的状态冲突。
    VersionConflict {
        /// 发生冲突的文件版本（file version）。
        version: FileVersion,
    },
    /// 源码输入错误（source input error），可读出原始的长度和偏移等字段。
    Input(SourceInputError),
}

impl SourceSession {
    // @trace 5
    /// 使用已校验的文件清单（inventory）建立一个空的输入会话（input session）。
    ///
    /// `byte_limit` 为每份文件版本（file version）的字节上限（byte limit）。零允许空文件。
    /// 初始时所有已登记的 Rust 文件都处于已声明状态。持有清单的共享所有权（shared ownership）。
    pub fn new(inventory: Arc<FileInventory>, byte_limit: u32) -> Self {
        Self {
            inventory,
            byte_limit,
            files: BTreeMap::new(),
        }
    }

    /// 借用本会话绑定的文件清单（inventory）。
    pub fn inventory(&self) -> &FileInventory {
        &self.inventory
    }

    // @trace 6
    /// 借用指定 Rust 文件的最新状态与最近成功文本。
    ///
    /// 对未登记或未归为 Rust 源码的文件标识（file ID）返回 `None`。
    /// 其余文件即使尚未提交，也有可读取的状态。读取保留会话和源码的原状态。
    pub fn content(&self, file_id: u64) -> Option<FileContent<'_>> {
        // FileInventory::path_of 和 lookup 提供精确的 Listed 条目，由 is_rust_source 决定类别。
        // 活动状态通过 FileInput::version 和 received_bytes 读取，已发布版本通过 SourceText::version 读取。
        self.content_inner(file_id)
    }

    // @trace 7
    /// 开始接收一份文件版本（file version），可声明完整的字节数。
    ///
    /// 对于正在接收的同一版本，声明长度（declared length）相同则继续原接收。
    /// 只有新版的接收成功建立后，才释放同一文件的旧版接收缓冲区（buffer）。
    /// 最近成功发布的文本仍可读。
    ///
    /// # 错误（Errors）
    ///
    /// 文件身份或版本无效、长度超过字节上限（byte limit），或已接纳的同版状态与
    /// 本次开始请求冲突时，返回对应错误并保留原状态。
    pub fn begin(
        &mut self,
        version: FileVersion,
        expected_bytes: Option<u32>,
    ) -> Result<(), SourceSessionError> {
        // 核对清单、修订号（revision）及同版重放（replay），由 FileInput::begin 验证声明长度。
        // 新接收建立后再替换记录，保留此前已发布的源码。
        self.begin_inner(version, expected_bytes)
    }

    // @trace 8
    /// 给对应的活动接收提交字节块（byte chunk），返回下一块可追加的字节偏移（byte offset）。
    ///
    /// 新增块按原始字节连续追加。完全落在已接收范围内且字节相同的块可重放（replay）。
    /// 分块可以落在 UTF-8 字符中间。
    ///
    /// # 错误（Errors）
    ///
    /// 文件身份或版本无效、对应接收尚未开始或已经结束、偏移错误、重放冲突、超过长度
    /// 或内存预留失败（allocation failed）时，返回对应错误并保留已接收的字节。
    pub fn push_chunk(
        &mut self,
        version: FileVersion,
        offset: u32,
        bytes: &[u8],
    ) -> Result<u32, SourceSessionError> {
        // 核对身份和活动版本后，由 FileInput::push_chunk 维护连续前缀及下次追加偏移。
        self.push_chunk_inner(version, offset, bytes)
    }

    // @trace 9
    /// 确认对应版本已到文件尾（EOF），通过长度和 UTF-8 校验后发布。
    ///
    /// 对于最新版本已发布的重复结束请求，返回共享同一 `SourceText` 的 `Arc`。
    /// 缺省声明长度（declared length）时，本次请求确认已收的连续字节是全部内容。
    /// UTF-8 通过时保留全部原始字节，包括带有 Rust 语法错误的源码。
    ///
    /// # 错误（Errors）
    ///
    /// 文件身份或版本无效，或缺少对应接收时返回明确错误。尚未收齐（incomplete）保留接收。
    /// 无效 UTF-8（invalid UTF-8）会结束该版，记录错误位置并继续保留最近成功文本。
    pub fn finish(&mut self, version: FileVersion) -> Result<Arc<SourceText>, SourceSessionError> {
        // 仅向仍活动的 FileInput 调用 finish，尚未收齐保留该接收。收齐后转交文本或记录编码错误。
        // 同版已发布的文本由原 Arc 共享。其它版本或状态不执行完成。
        self.finish_inner(version)
    }

    // @trace 10
    /// 提交完整文件字节的所有权（ownership），通过长度及 UTF-8 校验后发布。
    ///
    /// 最新版本已发布时，原样重放（replay）返回同一份共享文本。新版超限时保留原状态。
    /// 长度有效而编码无效时，接纳该版的失败状态并保留最近成功发布的文本。
    ///
    /// # 错误（Errors）
    ///
    /// 文件身份或版本无效、同版字节不同、同版处于其他状态，或长度或 UTF-8 校验失败时，
    /// 返回相应错误。正在接收的同版通过 [`Self::push_chunk`] 和 [`Self::finish`] 完成。
    pub fn submit(
        &mut self,
        version: FileVersion,
        bytes: Vec<u8>,
    ) -> Result<Arc<SourceText>, SourceSessionError> {
        // 先核对文件身份和版本。新版用 SourceText::from_bytes 核查长度、编码并接管字节。
        // 最新已发布版本通过 SourceText::version 和 text 核对原样重放，继续共享该文本。
        self.submit_inner(version, bytes)
    }

    // @trace 11
    /// 按宿主（host）提供的原始原因标记一份文件版本（file version）的内容不可用。
    ///
    /// 可用于首版、新版或当前接收的版本。结束原接收并保留最近成功文本。
    /// 对于当前不可用的同版状态，完全相同的原因可以重放（replay）。
    ///
    /// # 错误（Errors）
    ///
    /// 文件身份或版本无效、同版已发布或编码失败，或同版不可用原因不同，返回相应错误并保留状态。
    pub fn mark_unavailable(
        &mut self,
        version: FileVersion,
        reason: String,
    ) -> Result<(), SourceSessionError> {
        // 状态切换时移交原因并释放待接收字节。文本和文件清单（inventory）均保持可读。
        self.mark_unavailable_inner(version, reason)
    }
}

// @trace 12
impl fmt::Display for SourceSessionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(f)
    }
}

impl std::error::Error for SourceSessionError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Input(error) => Some(error),
            _ => None,
        }
    }
}

include!("submission_inner.rs");
