impl VirtualPath {
    fn new_inner(root_id: u64, relative: &str) -> Result<Self, VirtualPathError> {
        if !relative.is_empty() {
            let mut offset = 0;
            for segment in relative.split('/') {
                if matches!(segment, "" | "." | "..") {
                    return Err(VirtualPathError { offset });
                }
                if let Some(nul) = segment.find('\0') {
                    return Err(VirtualPathError {
                        offset: offset + nul,
                    });
                }
                // 偏移量沿原始 UTF-8 字节前进，每个段之间只有一个斜线字节。
                offset += segment.len() + 1;
            }
        }
        Ok(Self {
            root_id,
            relative: relative.to_owned(),
        })
    }
}

impl InventoryEntry {
    fn path_inner(&self) -> &VirtualPath {
        match self {
            Self::Directory { path } | Self::File { path, .. } => path,
        }
    }

    fn is_rust_source_inner(&self) -> bool {
        match self {
            Self::Directory { .. } => false,
            Self::File { path, rust, .. } => {
                // 后缀不含斜线，检查相对路径末尾即可判定文件名末段。
                rust.unwrap_or_else(|| path.relative().ends_with(".rs"))
            }
        }
    }
}

impl FileInventory {
    fn new_inner(
        entries: impl IntoIterator<Item = InventoryEntry>,
        complete_dirs: impl IntoIterator<Item = VirtualPath>,
    ) -> Result<Self, InventoryError> {
        let mut entries: Vec<_> = entries.into_iter().collect();
        entries.sort_unstable_by(|left, right| left.path().cmp(right.path()));
        // 相同虚拟路径（virtual path）相邻，先验证清单条目（inventory entry）一致，再合并重复声明。
        for pair in entries.windows(2) {
            let first = &pair[0];
            let second = &pair[1];
            if first.path() == second.path() && first != second {
                return Err(InventoryError::ConflictingEntry {
                    path: first.path().clone(),
                });
            }
        }
        entries.dedup();

        let inferred = Self::inferred_directories(&entries)?;
        if !inferred.is_empty() {
            entries.extend(inferred);
            entries.sort_unstable_by(|left, right| left.path().cmp(right.path()));
        }

        // 只在顺序固定后记录条目索引（index），避免构造过程使位置失效。
        let mut by_file_id = BTreeMap::new();
        for (index, entry) in entries.iter().enumerate() {
            if let InventoryEntry::File { path, file_id, .. } = entry {
                if let Some(first) = by_file_id.insert(*file_id, index) {
                    return Err(InventoryError::DuplicateFileId {
                        file_id: *file_id,
                        first: entries[first].path().clone(),
                        second: path.clone(),
                    });
                }
            }
        }

        let mut complete = BTreeSet::new();
        for path in complete_dirs {
            match Self::entry_index(&entries, path.root_id(), path.relative()) {
                Some(index) if matches!(entries[index], InventoryEntry::Directory { .. }) => {
                    complete.insert(index);
                }
                _ => return Err(InventoryError::InvalidCompleteDirectory { path }),
            }
        }
        Ok(Self {
            entries,
            by_file_id,
            complete_dirs: complete,
        })
    }

    // 清单条目（inventory entry）已排序并去重。收集其中尚未登记的祖先目录。
    fn inferred_directories(
        entries: &[InventoryEntry],
    ) -> Result<Vec<InventoryEntry>, InventoryError> {
        let mut inferred = BTreeSet::new();
        for entry in entries {
            let path = entry.path();
            let root_id = path.root_id();
            let mut relative = path.relative();
            if relative.is_empty() && matches!(entry, InventoryEntry::File { .. }) {
                return Err(InventoryError::ConflictingEntry { path: path.clone() });
            }
            while let Some(parent) = parent_relative(relative) {
                if let Some(index) = Self::entry_index(entries, root_id, parent) {
                    let ancestor = &entries[index];
                    if matches!(ancestor, InventoryEntry::File { .. }) {
                        return Err(InventoryError::ConflictingEntry {
                            path: ancestor.path().clone(),
                        });
                    }
                    // 显式祖先的路径前缀更短，已经先于当前条目校验并补齐。
                    break;
                }
                if !inferred.insert((root_id, parent)) {
                    // 已推导的目录及其祖先在此前的条目中已经处理。
                    break;
                }
                relative = parent;
            }
        }
        // 父路径是已验证路径的完整段前缀，去重后才为每个目录保存其原始拼写。
        Ok(inferred
            .into_iter()
            .map(|(root_id, relative)| InventoryEntry::Directory {
                path: VirtualPath {
                    root_id,
                    relative: relative.to_owned(),
                },
            })
            .collect())
    }

    fn lookup_inner(&self, path: &VirtualPath) -> InventoryLookup<'_> {
        let root_id = path.root_id();
        let mut relative = path.relative();
        if let Some(index) = Self::entry_index(&self.entries, root_id, relative) {
            return InventoryLookup::Listed(&self.entries[index]);
        }
        let Some(root_index) = Self::entry_index(&self.entries, root_id, "") else {
            return InventoryLookup::OutsideRoots;
        };
        if self.complete_dirs.contains(&root_index) {
            return InventoryLookup::Missing;
        }

        // 根已检查。只沿完整的路径段向上查找列齐范围（complete directory scope）。
        while let Some(parent) = parent_relative(relative) {
            if parent.is_empty() {
                break;
            }
            if Self::entry_index(&self.entries, root_id, parent)
                .is_some_and(|index| self.complete_dirs.contains(&index))
            {
                return InventoryLookup::Missing;
            }
            relative = parent;
        }
        InventoryLookup::Unknown
    }

    fn path_of_inner(&self, file_id: u64) -> Option<&VirtualPath> {
        let &index = self.by_file_id.get(&file_id)?;
        Some(self.entries[index].path())
    }

    // 比较借用的路径前缀，使用与 VirtualPath 相同的排序规则。
    fn entry_index(entries: &[InventoryEntry], root_id: u64, relative: &str) -> Option<usize> {
        entries
            .binary_search_by(|entry| {
                let path = entry.path();
                (path.root_id(), path.relative()).cmp(&(root_id, relative))
            })
            .ok()
    }
}

// 单段路径的父目录为根，根没有父目录。
fn parent_relative(relative: &str) -> Option<&str> {
    if relative.is_empty() {
        return None;
    }
    Some(relative.rsplit_once('/').map_or("", |(parent, _)| parent))
}

impl VirtualPathError {
    fn fmt_inner(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "虚拟路径无效，字节偏移 {}", self.offset)
    }
}

impl InventoryError {
    fn fmt_inner(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        // 诊断（diagnostic）中的路径标签保留拼写，并转义换行等控制字符。
        match self {
            Self::ConflictingEntry { path } => write!(
                f,
                "虚拟路径冲突，根标识 {}，路径 {:?}",
                path.root_id(),
                path.relative(),
            ),
            Self::DuplicateFileId {
                file_id,
                first,
                second,
            } => write!(
                f,
                "文件标识 {} 对应根 {} 的路径 {:?} 和根 {} 的路径 {:?}",
                file_id,
                first.root_id(),
                first.relative(),
                second.root_id(),
                second.relative(),
            ),
            Self::InvalidCompleteDirectory { path } => write!(
                f,
                "列齐声明须指向已登记的目录，根标识 {}，路径 {:?}",
                path.root_id(),
                path.relative(),
            ),
        }
    }
}
