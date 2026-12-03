//! 虚拟路径（virtual path）、Rust 文件类别及文件清单（inventory）。
//!
//! 调用方提供已映射的路径、文件标识（file ID）和已列齐的目录。
//! 文件内容可按同一文件标识通过源码输入单独提交。

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

// @trace 1
/// 以根标识（root ID）和规范化的 UTF-8 相对路径定位清单条目（inventory entry）。
///
/// 按根标识的数值和相对路径的原始字节比较。相等的路径具有相同的散列（hash）。
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct VirtualPath {
    // 根标识（root ID）独立于本机路径和被分析代码的目标平台。
    root_id: u64,
    // 一份原样字符串允许借用文件名和路径段边界上的祖先前缀。
    relative: String,
}

// @trace 2
/// 虚拟路径（virtual path）的规范化校验错误。
#[derive(Debug, Eq, PartialEq)]
pub struct VirtualPathError {
    /// 第一个无效路径段的起始字节，或首个无效段内 NUL 的字节位置。
    pub offset: usize,
}

// @trace 3
/// 文件清单（inventory）中的目录或文件条目。祖先目录也可由构造补足。
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum InventoryEntry {
    /// 目录，包括虚拟根和空目录。
    Directory {
        /// 目录所在的虚拟路径（virtual path）。
        path: VirtualPath,
    },
    /// 已登记路径的文件。文件内容由调用方按文件版本（file version）独立提供。
    File {
        /// 文件所在的虚拟路径（virtual path）。
        path: VirtualPath,
        /// 会话（session）内的文件标识（file ID）。零有效。
        file_id: u64,
        /// 显式 Rust 标记。为 `None` 时依据文件名末段的小写 `.rs` 后缀推定。
        rust: Option<bool>,
    },
}

// @trace 4
/// 按路径查询一份文件清单（inventory）的结果。
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum InventoryLookup<'a> {
    /// 借用已经列出的目录或文件条目。
    Listed(&'a InventoryEntry),
    /// 路径未列出，且位于已列齐的目录子树内。
    Missing,
    /// 路径未列出，所在根已登记，且没有覆盖该路径的列齐范围。
    Unknown,
    /// 路径所属的根尚未登记。
    OutsideRoots,
}

// @trace 5
/// 文件清单（inventory）的构造错误。
#[derive(Debug, Eq, PartialEq)]
pub enum InventoryError {
    /// 同一路径的条目声明互斥，或文件占用了应为目录的路径。
    ConflictingEntry {
        /// 冲突发生的虚拟路径（virtual path）。
        path: VirtualPath,
    },
    /// 同一个文件标识（file ID）用于两个不同路径。
    DuplicateFileId {
        /// 冲突的文件标识（file ID）。
        file_id: u64,
        /// 两个冲突路径中的第一处。
        first: VirtualPath,
        /// 两个冲突路径中的第二处。
        second: VirtualPath,
    },
    /// 列齐声明指向缺失的路径或一个文件。
    InvalidCompleteDirectory {
        /// 列齐声明引用的虚拟路径（virtual path）。
        path: VirtualPath,
    },
}

// @trace 6
/// 一份已校验的有序文件清单（inventory）。
///
/// 成功构造后可反复读取。迭代器（iterator）、路径和条目的借用以这份清单为限。
#[derive(Debug)]
pub struct FileInventory {
    // 条目按根标识和相对路径原始字节排序，是路径和文件标识的权威记录。
    entries: Vec<InventoryEntry>,
    // 文件标识只指向 entries 中的一个文件条目。
    by_file_id: BTreeMap<u64, usize>,
    // 已列齐的目录只保存 entries 中的目录位置。
    complete_dirs: BTreeSet<usize>,
}

impl VirtualPath {
    // @trace 7
    /// 校验路径并返回拥有原始相对路径的虚拟路径（virtual path）。
    ///
    /// 根标识（root ID）由调用方分配，零有效。空字符串表示对应虚拟根。
    /// 其余路径以 `/` 分段，每段均为非空的 UTF-8 名称。反斜杠等字符按原样保存。
    ///
    /// # 错误（Errors）
    ///
    /// 空路径段、`.`、`..` 或 NUL 返回 [`VirtualPathError`]。路径和错误偏移均以
    /// 提交的相对路径为准。末尾分隔符后的空段可定位到输入结尾。
    pub fn new(root_id: u64, relative: &str) -> Result<Self, VirtualPathError> {
        Self::new_inner(root_id, relative)
    }

    /// 读取调用方分配的根标识（root ID）。
    pub fn root_id(&self) -> u64 {
        self.root_id
    }

    /// 借用相对路径的原始拼写。空字符串表示虚拟根。
    pub fn relative(&self) -> &str {
        &self.relative
    }
}

impl InventoryEntry {
    /// 借用目录或文件所在的虚拟路径（virtual path）。
    pub fn path(&self) -> &VirtualPath {
        self.path_inner()
    }

    // @trace 8
    /// 返回该条目是否按 Rust 源码处理。
    ///
    /// 目录返回 `false`。文件优先使用显式标记，其余按文件名末段是否以小写 `.rs` 结尾决定。
    pub fn is_rust_source(&self) -> bool {
        self.is_rust_source_inner()
    }
}

impl FileInventory {
    // @trace 9
    /// 从目录、文件和列齐范围（complete directory scope）建立只读文件清单（inventory）。
    ///
    /// 补足路径中的所有祖先目录。空目录或空根可使用目录条目登记。每个列齐声明
    /// 指向已列出的目录或补足的祖先目录，并覆盖该目录的整个子树。两个迭代器
    /// （iterator）都可以为空，且各自交出有限个元素。
    ///
    /// # 错误（Errors）
    ///
    /// 完全相同的条目合并。同路径的条目种类、文件标识或显式 Rust 标记有差异即为冲突，
    /// 包括默认推定与显式标记得到相同 Rust 文件类别的情形。路径祖先为文件、根路径
    /// 用作文件、同一文件标识（file ID）对应多个路径或无效的列齐范围也返回 [`InventoryError`]。
    /// 多处问题并存时返回其中一处错误。
    /// 本次调用在全部校验通过后才返回清单。
    pub fn new(
        entries: impl IntoIterator<Item = InventoryEntry>,
        complete_dirs: impl IntoIterator<Item = VirtualPath>,
    ) -> Result<Self, InventoryError> {
        // 仅在本次调用持有暂存数据。补齐祖先目录后，再校验列齐声明所指的目录。
        // 完成路径、文件标识和列齐范围的校验后才发布。所有索引（index）均指向排序后的条目位置。
        Self::new_inner(entries, complete_dirs)
    }

    // @trace 10
    /// 按根标识（root ID）及相对路径的 UTF-8 字节顺序借用全部条目。
    pub fn entries(&self) -> impl Iterator<Item = &InventoryEntry> + '_ {
        self.entries.iter()
    }

    // @trace 11
    /// 查一条虚拟路径（virtual path），并区分列齐范围（complete directory scope）。
    ///
    /// 已登记的路径可借用对应条目。在已登记的根内，未列出的路径依据其祖先
    /// 目录的列齐范围报告为缺失或未知。未登记的根报告为 `OutsideRoots`。
    pub fn lookup(&self, path: &VirtualPath) -> InventoryLookup<'_> {
        // 在同一根的有序条目中二分搜索（binary search）。未命中时沿斜线分隔的
        // 完整路径段查询祖先目录的列齐范围。相似前缀的目录不参与判断。
        self.lookup_inner(path)
    }

    // @trace 12
    /// 按文件标识（file ID）借用文件路径。标识未登记时返回 `None`。
    pub fn path_of(&self, file_id: u64) -> Option<&VirtualPath> {
        self.path_of_inner(file_id)
    }
}

impl fmt::Display for VirtualPathError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(f)
    }
}

impl std::error::Error for VirtualPathError {}

impl fmt::Display for InventoryError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.fmt_inner(f)
    }
}

impl std::error::Error for InventoryError {}

include!("inventory_inner.rs");
