impl VirtualPath {
    fn new_inner(_root_id: u64, _relative: &str) -> Result<Self, VirtualPathError> {
        todo!("在相对路径中按原始字节检查路径段，保留有效拼写或交出第一处无效位置")
    }
}

impl InventoryEntry {
    fn path_inner(&self) -> &VirtualPath {
        todo!("从目录或文件条目直接借用已验证的路径")
    }

    fn is_rust_source_inner(&self) -> bool {
        todo!("按目录、显式标记和文件名末段的小写 .rs 后缀读取 Rust 文件类别")
    }
}

impl FileInventory {
    fn new_inner(
        _entries: impl IntoIterator<Item = InventoryEntry>,
        _complete_dirs: impl IntoIterator<Item = VirtualPath>,
    ) -> Result<Self, InventoryError> {
        todo!(
            "合并重复条目并补足祖先目录，检查路径冲突、文件标识和列齐范围，建立指向有序条目的索引"
        )
    }

    fn lookup_inner(&self, _path: &VirtualPath) -> InventoryLookup<'_> {
        let _ = &self.complete_dirs;
        todo!("核对根和精确路径，未列出时沿同一根的祖先目录判断列齐范围")
    }

    fn path_of_inner(&self, _file_id: u64) -> Option<&VirtualPath> {
        let _ = &self.by_file_id;
        todo!("按文件标识找到条目位置，从同一份清单借用文件路径")
    }
}

impl VirtualPathError {
    fn fmt_inner(&self, _f: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("以提交路径中的原始字节偏移显示无效位置")
    }
}

impl InventoryError {
    fn fmt_inner(&self, _f: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("显示对应的路径冲突、文件标识冲突或无效列齐范围")
    }
}
