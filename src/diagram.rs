//! 具体语法树（CST）与大纲的有界字符图（text diagram）。

use crate::dependencies::CrateDependencies;
use crate::directory::DirectoryNode;
use crate::module_tree::{ModuleNode, ModuleTree};
use crate::outline::{FileOutline, OutlineNode};
use crate::syntax::{RustEdition, SyntaxElement};
use std::fmt;

// @trace 1
/// 一个选区（selection）的起点。可以按需要组合多个选区。
pub enum DiagramRoot<T> {
    /// 只显示此节点或词元。
    Node(T),
    /// 显示此元素及所选详细程度允许的后代。
    Subtree(T),
}

/// 字符图（text diagram）的连接符与标签编码。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DiagramStyle {
    /// 使用 ASCII 字符。非 ASCII 标签字符以转义形式显示。
    Ascii,
    /// 使用 UTF-8 树线和可见 Unicode 字符。
    Utf8,
}

/// 按调用指定的详细程度（level of detail）。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DiagramDetail {
    /// 主要语法节点、声明及模块关系。
    Structure,
    /// 增加可读取的原始字节位置。
    Positions,
    /// 增加词元（token）、大纲签名（signature）及诊断（diagnostic）。
    ///
    /// 全文件子树显示该文件的全部诊断。局部子树仅显示与其半开范围相交的已定位诊断。
    /// 零宽诊断按其点位置判断是否落入半开范围。单节点选区只显示节点本身。
    Full,
}

// @trace 2
/// 每次渲染（rendering）的样式、范围及资源上限。零值有效。
///
/// 全部选区读完且无深度剪枝时结果完整，即使恰好用完预算。发现新元素时先检查元素预算和根的来源，
/// 再按详情判断显示及剪枝。对可显示的行先查行数，再尝试写入字节。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct DiagramOptions {
    /// 连接符和标签编码。
    pub style: DiagramStyle,
    /// 各类型可见的信息级别。
    pub detail: DiagramDetail,
    /// 相对根深度。各选区的显式根深度为零。
    pub max_depth: u32,
    /// 可检查的视图元素数，包含未显示的词元和诊断候选。
    pub max_elements: u32,
    /// 可输出的完整行数。
    pub max_rows: u32,
    /// 可返回的 UTF-8 字节数，包含缩进和 LF。
    pub max_bytes: u32,
}

impl Default for DiagramOptions {
    fn default() -> Self {
        Self {
            style: DiagramStyle::Utf8,
            detail: DiagramDetail::Structure,
            max_depth: 64,
            max_elements: 10_000,
            max_rows: 2_000,
            max_bytes: 256 * 1024,
        }
    }
}

/// 首个终止预算，或完成遍历时发现的深度剪枝。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DiagramLimit {
    /// 至少一个可显示的子项超过相对深度。相同或较浅的分支仍可显示。
    Depth,
    /// 需要继续检查元素，已经达到元素上限。
    Elements,
    /// 需要再输出一行，已经达到行数上限。
    Rows,
    /// 需要再输出一行，该行无法完整写入剩余字节。
    Bytes,
}

// @trace 3
/// 逻辑大纲字符图输入的来源不匹配。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
#[non_exhaustive]
pub enum DiagramError {
    /// 外部依赖证据来自其它逻辑模块树。
    Dependencies,
    /// 此下标的已读取根来自其它逻辑模块树。
    Root(usize),
}

/// 同一次只读渲染（rendering）得到的文本。
///
/// 文本可以独立持有和复用。行以 LF 结束，限制原因为空时已完全显示所选范围。
pub struct TextDiagram {
    text: String,
    rows: u32,
    limit: Option<DiagramLimit>,
}

// 内部设计（internal design）。
// 统一的迭代栈按深度读取实际子项，隐藏适用信息或跳过超过深度的后代。
// 每行完整写入后计数。根和证据沿实际树对象核验，输出只持有文本。

impl TextDiagram {
    // @trace 4
    /// 从所选语法元素（syntax element）渲染。用解析文件的根选择整份语法树。
    ///
    /// 依次读取调用方给出的选区。显式词元根可单独显示。读取在语法元素所在的当前线程同步完成。
    pub fn syntax<'a>(
        roots: impl IntoIterator<Item = DiagramRoot<SyntaxElement<'a>>>,
        options: DiagramOptions,
    ) -> Self {
        Self::syntax_inner(roots, options)
    }

    // @trace 5
    /// 渲染所选单文件大纲条目（outline node），按传入顺序读取各自的子项。
    pub fn outline<'a>(
        roots: impl IntoIterator<Item = DiagramRoot<OutlineNode<'a>>>,
        options: DiagramOptions,
    ) -> Self {
        Self::outline_inner(roots, options)
    }

    /// 输出完整单文件大纲（file outline），包含文件根和此档详情适用的诊断。
    pub fn file_outline(file: &FileOutline, options: DiagramOptions) -> Self {
        Self::file_outline_inner(file, options)
    }

    // @trace 6
    /// 输出所选目录条目及所选 Rust 版本（edition）中已经捕获的声明。
    pub fn directory<'a>(
        roots: impl IntoIterator<Item = DiagramRoot<DirectoryNode<'a>>>,
        edition: RustEdition,
        options: DiagramOptions,
    ) -> Self {
        Self::directory_inner(roots, edition, options)
    }

    // @trace 7
    /// 输出指定逻辑模块及可选的已确认外部库。
    ///
    /// 可选证据先核对。实际纳入检查预算的根随后按给定顺序核对来源。
    /// 输出包括已确认的定义路径和实际解析状态。输入来自本次捕获的视图。
    /// 已确认外部库只从已激活、已解析且具有定义的模块读取。
    pub fn modules<'a>(
        tree: &'a ModuleTree<'a>,
        roots: impl IntoIterator<Item = DiagramRoot<ModuleNode<'a>>>,
        dependencies: Option<&'a CrateDependencies<'a>>,
        options: DiagramOptions,
    ) -> Result<Self, DiagramError> {
        Self::modules_inner(tree, roots, dependencies, options)
    }

    /// 借用本次输出。空选区或零预算可以返回空字符串。
    pub fn text(&self) -> &str {
        &self.text
    }

    /// 取得已输出的完整行数。
    pub fn rows(&self) -> u32 {
        self.rows
    }

    /// 读取发生的剪枝或停止原因。完整输出返回空值。
    pub fn limit(&self) -> Option<DiagramLimit> {
        self.limit
    }

    /// 取得本次输出的字符串所有权（ownership）。
    pub fn into_text(self) -> String {
        self.text
    }
}

impl fmt::Display for DiagramError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(formatter)
    }
}

impl std::error::Error for DiagramError {}

include!("diagram_inner.rs");
