impl<'inventory> DirectoryOutline<'inventory> {
    fn capture_inner(
        _inventory: &'inventory FileInventory,
        _session: &SourceSession,
        _outlines: impl IntoIterator<Item = Arc<FileOutline>>,
    ) -> Result<Self, DirectoryOutlineError> {
        // 先核对清单，再读取路径及状态，最后检查大纲的发布对象、同源性和重复解析键。
        // 经 capture 核对不同对象的清单不会触发大纲迭代；缺发布、错源和重复各有错误。
        // 不执行的闭包使捕获所需的私有字段及状态可在编译期核对。
        let _ = |state: DirectoryOutline<'_>, record_index: usize, file_index: usize| {
            let DirectoryRecord {
                entry: _entry,
                parent: _parent,
                subtree_end: _subtree_end,
                file: _file,
            } = &state.records[record_index];
            let DirectoryFile {
                latest,
                published: _published,
                outlines: _outlines,
            } = &state.files[file_index];
            match latest {
                DirectoryFileStatus::Declared => {}
                DirectoryFileStatus::Receiving {
                    version: _version,
                    expected_bytes: _expected_bytes,
                    received_bytes: _received_bytes,
                } => {}
                DirectoryFileStatus::Published { version: _version } => {}
                DirectoryFileStatus::InvalidUtf8 {
                    version: _version,
                    valid_up_to: _valid_up_to,
                    error_len: _error_len,
                } => {}
                DirectoryFileStatus::Unavailable {
                    version: _version,
                    reason: _reason,
                } => {}
            }
        };
        let _ = |version, expected_bytes, received_bytes, valid_up_to, error_len, reason| {
            [
                DirectoryFileStatus::Declared,
                DirectoryFileStatus::Receiving {
                    version,
                    expected_bytes,
                    received_bytes,
                },
                DirectoryFileStatus::Published { version },
                DirectoryFileStatus::InvalidUtf8 {
                    version,
                    valid_up_to,
                    error_len,
                },
                DirectoryFileStatus::Unavailable { version, reason },
            ]
        };
        todo!("核对同一文件清单，捕获路径和文件状态，检查并共享单文件大纲")
    }

    fn roots_inner(&self) -> impl Iterator<Item = DirectoryNode<'_>> + '_ {
        // 每次跳过当前根的整棵子树。用空清单及带相同路径的两个根核对顺序和退出。
        std::iter::from_fn(|| todo!("按根标识顺序迭代虚拟根"))
    }

    fn node_inner(&self, _path: &VirtualPath) -> Option<DirectoryNode<'_>> {
        // 二分查找采用建树时的路径段顺序。以多根同路径和未列出路径核对查找结果。
        todo!("查找原样虚拟路径上的目录或文件")
    }
}

impl<'a> DirectoryNode<'a> {
    fn entry_inner(&self) -> &'a InventoryEntry {
        // 从记录借用原条目。经 entry 核对与清单中对应条目为同一个对象。
        let _ = (self.outline, self.index);
        todo!("借用此项对应的原清单条目")
    }

    fn parent_inner(&self) -> Option<Self> {
        // 读取已确定的直接父目录。分别核对虚拟根、推定的祖先和文件的父项。
        todo!("取得当前条目的直接父目录")
    }

    fn children_inner(&self) -> impl Iterator<Item = Self> + 'a {
        // 从第一个后代开始，每次跳到当前子项的子树结束位置。
        // 用 src/a.rs 与 src/a/child.rs 核对直接子项，用文件和空目录核对空结果。
        std::iter::from_fn(|| todo!("按路径段顺序迭代直接子项"))
    }

    fn descendants_inner(&self) -> impl Iterator<Item = Self> + 'a {
        // 遍历当前项之后至子树结束位置之前。核对先父后子、当前项排除和空区间。
        std::iter::from_fn(|| todo!("按先序迭代当前项的全部后代"))
    }

    fn content_inner(&self) -> Option<FileContent<'a>> {
        // 从视图的内容记录借用最近成功文本与原因文字。经 content 核对五种状态、
        // 目录与非 Rust 文件没有内容，以及会话发布新版后旧视图仍读到原值。
        todo!("读取此 Rust 文件捕获时的状态和最近发布源码")
    }

    fn file_outline_inner(&self, _edition: RustEdition) -> Option<&'a Arc<FileOutline>> {
        // 在本文件的共享大纲中按 Rust 版本匹配。核对同一原文的两种 Rust 版本、
        // 未提供版本的 None，以及返回对象与传入 Arc 的身份。
        todo!("借用来自已发布原文且使用所选 Rust 版本的单文件大纲")
    }
}

impl DirectoryOutlineError {
    fn fmt_inner(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 输出对应错误及其可读身份。经 Display 核对请求解析键和已发布版本的角色。
        todo!("说明清单、文件发布、源码身份或大纲解析键错误")
    }
}
