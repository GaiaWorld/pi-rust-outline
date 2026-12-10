//! 从同源语法视图读取 Rust 注释（comment），按需同步验证及提取正文。
//!
//! 使用 `syntax` 功能开关（feature）及 [`crate::syntax`] 的编译配置。
//! 回调（callback）仅在显式构造或提取操作中执行。读取原文和定位结果是只读操作。

use std::sync::Arc;

use crate::outline::{FileOutline, OutlineNode};
use crate::source::SourceText;
use crate::syntax::{ParsedFile, RustEdition, SyntaxLocation};

#[path = "comments_index.rs"]
pub(crate) mod index;

pub use index::{
    parse_syntax, Comment, CommentCallback, CommentCapture, CommentDiagnostic, CommentExtraction,
    CommentGroup, CommentIndex, CommentIssue, CommentKind, CommentLimit, CommentLookupError,
    CommentOptions, CommentOwner, CommentOwnership, CommentResponse, CommentRun, CommentSelection,
    CommentStatus, ExtractedComment, ExtractedKind,
};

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
    /// 按该大纲的原文与 Rust 版本（edition）重新解析并索引注释。
    pub fn from_outline(outline: &FileOutline) -> Arc<Self> {
        Self::from_outline_inner(outline)
    }

    /// 读取以此大纲条目（outline node）为确切归属的注释。
    pub fn for_outline(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        self.for_outline_inner(node)
    }
}

impl Comment<'_> {
    /// 查找注释位置在当前大纲内最接近的包含条目，并核对原文来源。
    pub fn outline_context<'outline>(
        &self,
        outline: &'outline FileOutline,
    ) -> Result<Option<OutlineNode<'outline>>, CommentLookupError> {
        self.outline_context_inner(outline)
    }
}

impl CommentOwner<'_> {
    /// 从同源单文件大纲返回确切投影（projection）。
    pub fn outline<'outline>(
        &self,
        outline: &'outline FileOutline,
    ) -> Result<OutlineNode<'outline>, CommentLookupError> {
        self.outline_inner(outline)
    }
}

impl CommentExtraction {
    /// 从同源大纲条目（outline node）读取已关联的提取记录。
    pub fn for_outline(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = ExtractedComment<'_>> + '_, CommentLookupError> {
        self.for_outline_inner(node)
    }
}

include!("comments_inner.rs");
