//! 一份文件版本（file version）的字节接收、原始源码读取及范围验证。
//!
//! 调用方可独立推进不同文件版本的接收。收到的文本保留原始 UTF-8 字节。

use std::fmt;

// @trace 1
/// 文件版本（file version）由调用方在同一会话（session）内分配。
///
/// 同一身份应始终表示同一份已完成源码。两个值均允许为零。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct FileVersion {
    /// 文件标识（file ID）。
    pub file_id: u64,
    /// 修订号（revision）。
    pub revision: u64,
}

// @trace 2
/// 文件接收（file input）保存一份文件版本的连续字节。
///
/// 写入需要独占借用（exclusive borrow）。释放接收对象即可中止本次接收，
/// 已经交出的源码文本（source text）仍由其持有方管理。
pub struct FileInput {
    // 文件版本（file version）在接收期间固定。
    version: FileVersion,
    // 声明长度（declared length）以字节计，缺省时只检查字节上限。
    expected_bytes: Option<u32>,
    // 字节上限（byte limit）约束源码内容的长度。
    byte_limit: u32,
    // 缓冲区（buffer）为 Some 时保存连续前缀，为 None 时表示已结束。
    buffer: Option<Vec<u8>>,
}

// @trace 3
/// 源码文本（source text）拥有一份已验证的原始 UTF-8 源码。
///
/// 文本保留字节顺序标记（BOM）、CRLF 和解释器声明（shebang）等原始内容。
pub struct SourceText {
    // 文件版本（file version）随完成时移交的数据保存。
    version: FileVersion,
    // 原始源码以有效的 UTF-8 文本保存。
    text: String,
}

// @trace 4
/// 源码位置（source span）是同一文件版本内经过验证的半开字节范围。
///
/// 两端都位于 UTF-8 字符边界。相等的端点表示空范围。
#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
pub struct SourceSpan {
    // 文件版本（file version）限定字节位置的作用域。
    version: FileVersion,
    // 起始字节（start byte），含端点。
    start_byte: u32,
    // 结束字节（end byte），不含端点。
    end_byte: u32,
}

// @trace 5
/// 源码输入错误（source input error）说明输入未能接收或完成的原因。
#[derive(Debug, Eq, PartialEq)]
pub enum SourceInputError {
    /// 超过字节上限（byte limit exceeded）。
    ByteLimitExceeded {
        /// 调用方设置的字节上限（byte limit）。
        limit: u32,
    },
    /// 超过声明长度（declared length exceeded）。
    DeclaredLengthExceeded {
        /// 当前文件版本的声明长度（declared length）。
        expected_bytes: u32,
    },
    /// 非预期偏移（unexpected offset），块留有空洞或跨越已接收字节的末尾。
    UnexpectedOffset {
        /// 下一块新增内容的字节偏移（byte offset）。
        expected_offset: u32,
        /// 本次块提交的字节偏移（byte offset）。
        offset: u32,
    },
    /// 重放冲突（replay conflict），块内容与已收到的字节不同。
    ReplayConflict {
        /// 第一处不同的原始字节偏移（byte offset）。
        offset: u32,
    },
    /// 尚未收齐（incomplete），接收对象可继续补块。
    Incomplete {
        /// 当前文件版本的声明长度（declared length）。
        expected_bytes: u32,
        /// 请求完成时的已接收字节数（received bytes）。
        received_bytes: u32,
    },
    /// 无效 UTF-8（invalid UTF-8），完整输入中的错误以原始字节定位。
    InvalidUtf8 {
        /// 首个无效序列的起点（error offset）。
        valid_up_to: u32,
        /// 无效序列的已知字节数（error length）。`None` 表示文件尾的字符不完整。
        error_len: Option<u8>,
    },
    /// 内存预留失败（allocation failed），接收对象保留先前的字节。
    AllocationFailed,
    /// 已结束（closed），本次操作要求接收对象仍处于接收中。
    Closed,
}

impl FileInput {
    /// 开始接收一份文件版本（file version）。
    ///
    /// `expected_bytes` 是可选声明长度（declared length）。`byte_limit`
    /// 是此版本的字节上限（byte limit），为零时允许空内容。
    ///
    /// # 错误（Errors）
    ///
    /// 声明长度超过字节上限时返回
    /// [`SourceInputError::ByteLimitExceeded`]。
    pub fn begin(
        version: FileVersion,
        expected_bytes: Option<u32>,
        byte_limit: u32,
    ) -> Result<Self, SourceInputError> {
        begin_inner(version, expected_bytes, byte_limit)
    }

    /// 提交从 `offset` 开始的字节块（byte chunk），返回下一块可追加的字节偏移（byte offset）。
    ///
    /// 第一块从零开始。后续新增块的起点等于当前的已接收字节数（received bytes）。
    /// 完全位于已接收范围内且内容相同的块可重放（replay）。块可以切在 UTF-8 字符中间。
    ///
    /// # 错误（Errors）
    ///
    /// 已结束、偏移留空洞、块跨过已接收末尾、内容冲突、超出长度限制或无法预留
    /// 内存时返回对应的 [`SourceInputError`]。错误发生后仍可读取此前接收的状态。
    pub fn push_chunk(&mut self, offset: u32, bytes: &[u8]) -> Result<u32, SourceInputError> {
        // 接收时先检查状态和偏移。完全位于前缀内的重放只比较字节。
        // 新增字节依次检查字节上限（byte limit）、声明长度（declared length）和内存预留。
        // 字节到齐前可跨 UTF-8 字符切分。通过检查后才写入缓冲区（buffer）。
        push_chunk_inner(
            &mut self.buffer,
            self.expected_bytes,
            self.byte_limit,
            offset,
            bytes,
        )
    }

    // @trace 6
    /// 请求完成并取得已验证的源码文本（source text）。
    ///
    /// 完整输入会检查 UTF-8。成功后，接收对象进入已结束（closed）状态，
    /// 返回的文本由调用方持有。
    ///
    /// # 错误（Errors）
    ///
    /// 已知长度未收齐时返回 [`SourceInputError::Incomplete`]，可继续提交字节。
    /// 完整输入编码无效时返回 [`SourceInputError::InvalidUtf8`]，并结束接收。
    /// 已结束的接收对象返回 [`SourceInputError::Closed`]。
    pub fn finish(&mut self) -> Result<SourceText, SourceInputError> {
        // 完成时先检查状态和长度，再转交已拥有的存储。未收齐的缓冲区保留。
        // 长度符合后接收即结束，整文件入口负责 UTF-8 检查及失败清理。
        let bytes = finish_inner(&mut self.buffer, self.expected_bytes)?;
        SourceText::from_bytes(self.version, bytes, self.byte_limit)
    }

    /// 返回该接收对象绑定的文件版本（file version）。
    pub fn version(&self) -> FileVersion {
        self.version
    }

    /// 返回接收中的已接收字节数（received bytes）。已结束时返回 `None`。
    pub fn received_bytes(&self) -> Option<u32> {
        // 任何已接收的缓冲区长度都在 u32 字节上限内。
        self.buffer.as_ref().map(|buffer| buffer.len() as u32)
    }
}

impl SourceText {
    /// 消费完整的原始字节。先检查字节上限（byte limit），再验证 UTF-8 并保存文本。
    ///
    /// 输入上限以字节计。空文件有效。检查与输入长度成正比。
    ///
    /// # 错误（Errors）
    ///
    /// 内容超限时返回 [`SourceInputError::ByteLimitExceeded`]。
    /// 编码无效时返回 [`SourceInputError::InvalidUtf8`]。
    /// 失败的输入字节随返回释放。
    pub fn from_bytes(
        version: FileVersion,
        bytes: Vec<u8>,
        byte_limit: u32,
    ) -> Result<Self, SourceInputError> {
        from_bytes_inner(version, bytes, byte_limit)
    }

    /// 返回源码文本对应的文件版本（file version）。
    pub fn version(&self) -> FileVersion {
        self.version
    }

    /// 借用原始源码文本（source text）。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 用原始字节偏移验证并创建源码位置（source span）。
    ///
    /// 起始字节（start byte）包含于范围，结束字节（end byte）不包含于范围。
    /// 端点逆序、超出源码长度或落在 UTF-8 字符内部时返回 `None`。
    /// 文件尾的空范围有效。
    pub fn span(&self, start_byte: u32, end_byte: u32) -> Option<SourceSpan> {
        span_inner(self, start_byte, end_byte)
    }

    /// 借用源码位置（source span）所指的文本。
    ///
    /// 调用方应在同一会话（session）的身份范围内使用位置。
    /// 文件版本不符或字节范围无效时返回 `None`。
    pub fn slice(&self, span: SourceSpan) -> Option<&str> {
        slice_inner(self, span)
    }
}

impl SourceSpan {
    /// 返回该位置所属的文件版本（file version）。
    pub fn version(&self) -> FileVersion {
        self.version
    }

    /// 返回起始字节（start byte）的偏移，包含于范围。
    pub fn start_byte(&self) -> u32 {
        self.start_byte
    }

    /// 返回结束字节（end byte）的偏移，在范围之外。
    pub fn end_byte(&self) -> u32 {
        self.end_byte
    }
}

impl fmt::Display for SourceInputError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt_inner(self, formatter)
    }
}

impl std::error::Error for SourceInputError {}

include!("source_inner.rs");
