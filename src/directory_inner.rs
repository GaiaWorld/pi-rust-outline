use crate::submission::FileContentStatus;

// 排序与二分查找（binary search）共用虚拟路径（virtual path）的比较规则。
fn compare_virtual_paths(left: &VirtualPath, right: &VirtualPath) -> std::cmp::Ordering {
    left.root_id().cmp(&right.root_id()).then_with(|| {
        left.relative()
            .split_terminator('/')
            .cmp(right.relative().split_terminator('/'))
    })
}

impl<'inventory> DirectoryOutline<'inventory> {
    fn capture_inner(
        inventory: &'inventory FileInventory,
        session: &SourceSession,
        outlines: impl IntoIterator<Item = Arc<FileOutline>>,
    ) -> Result<Self, DirectoryOutlineError> {
        // 先核对文件清单（inventory）身份，再进入调用方的迭代（iteration）代码。
        // 由 test_checks_inventory_before_starting_outline_input 核对。
        if !std::ptr::eq(inventory, session.inventory()) {
            return Err(DirectoryOutlineError::InventoryMismatch);
        }

        let mut entries: Vec<_> = inventory.entries().collect();
        // 完整路径段作为排序单位，使目录与所有后代形成连续子树（subtree）。
        // test_virtual_roots_and_segment_preorder 核对 a/leaf.rs 与 a.rs 的父目录和先序（preorder）。
        entries.sort_unstable_by(|left, right| compare_virtual_paths(left.path(), right.path()));

        let entry_count = entries.len();
        let mut records: Vec<DirectoryRecord<'inventory>> = Vec::with_capacity(entry_count);
        let mut ancestors: Vec<usize> = Vec::new();
        let mut files = Vec::new();
        for entry in entries {
            let path = entry.path();
            let parent_relative = path
                .relative()
                .rsplit_once('/')
                .map_or("", |(parent, _)| parent);
            let index = records.len();

            // 先序（preorder）中的直接父项一定已经记录。退出的每棵子树（subtree）到当前下标为止，
            // 留在祖先栈（stack）中的最后一批记录使用整个条目数作为结束位置。
            while let Some(&ancestor) = ancestors.last() {
                let candidate = records[ancestor].entry.path();
                if candidate.root_id() == path.root_id() && candidate.relative() == parent_relative
                {
                    break;
                }
                records[ancestor].subtree_end = index;
                ancestors.pop();
            }

            let file = match entry {
                InventoryEntry::File { file_id, .. } if entry.is_rust_source() => {
                    session.content(*file_id).map(|content| {
                        // 捕获的文件内容状态（captured file content status）与最近成功发布独立保存。
                        // 原因文字归本视图，源码仍为发布的同一对象。由 test_captured_file_content_states 核对。
                        let latest = match content.latest {
                            FileContentStatus::Declared => DirectoryFileStatus::Declared,
                            FileContentStatus::Receiving {
                                version,
                                expected_bytes,
                                received_bytes,
                            } => DirectoryFileStatus::Receiving {
                                version,
                                expected_bytes,
                                received_bytes,
                            },
                            FileContentStatus::Published { version } => {
                                DirectoryFileStatus::Published { version }
                            }
                            FileContentStatus::InvalidUtf8 {
                                version,
                                valid_up_to,
                                error_len,
                            } => DirectoryFileStatus::InvalidUtf8 {
                                version,
                                valid_up_to,
                                error_len,
                            },
                            FileContentStatus::Unavailable { version, reason } => {
                                DirectoryFileStatus::Unavailable {
                                    version,
                                    reason: reason.to_owned(),
                                }
                            }
                        };
                        let file = files.len();
                        files.push(DirectoryFile {
                            latest,
                            published: content.published.cloned(),
                            outlines: Vec::new(),
                        });
                        file
                    })
                }
                _ => None,
            };

            records.push(DirectoryRecord {
                entry,
                parent: ancestors.last().copied(),
                subtree_end: entry_count,
                file,
            });
            ancestors.push(index);
        }

        // 迭代器（iterator）先于暂存视图创建。提前返回时，Rust 按声明逆序释放局部值，
        // 因此调用方的析构（drop）在暂存视图清理后执行。由 test_releases_temporary_outlines_before_dropping_input 核对。
        let mut outline_input = outlines.into_iter();
        let mut captured = Self { records, files };
        for outline in &mut outline_input {
            let key = outline.key();
            let file_index = inventory
                .path_of(key.version.file_id)
                .and_then(|path| {
                    let index = captured
                        .records
                        .binary_search_by(|record| compare_virtual_paths(record.entry.path(), path))
                        .ok()?;
                    captured.records[index].file
                })
                .ok_or(DirectoryOutlineError::NoPublishedSource { key })?;
            let file = &mut captured.files[file_index];
            let published = file
                .published
                .as_deref()
                .ok_or(DirectoryOutlineError::NoPublishedSource { key })?;
            if !std::ptr::eq(outline.source(), published) {
                return Err(DirectoryOutlineError::SourceMismatch {
                    key,
                    published: published.version(),
                });
            }
            if file.outlines.iter().any(|original| original.key() == key) {
                return Err(DirectoryOutlineError::DuplicateOutline { key });
            }
            file.outlines.push(outline);
        }
        Ok(captured)
    }

    fn roots_inner(&self) -> impl Iterator<Item = DirectoryNode<'_>> + '_ {
        let outline: &DirectoryOutline<'_> = self;
        let mut index = 0;
        std::iter::from_fn(move || {
            let current = index;
            index = outline.records.get(current)?.subtree_end;
            Some(DirectoryNode {
                outline,
                index: current,
            })
        })
    }

    fn node_inner(&self, path: &VirtualPath) -> Option<DirectoryNode<'_>> {
        let index = self
            .records
            .binary_search_by(|record| compare_virtual_paths(record.entry.path(), path))
            .ok()?;
        Some(DirectoryNode {
            outline: self,
            index,
        })
    }
}

impl<'a> DirectoryNode<'a> {
    fn entry_inner(&self) -> &'a InventoryEntry {
        self.outline.records[self.index].entry
    }

    fn parent_inner(&self) -> Option<Self> {
        self.outline.records[self.index].parent.map(|index| Self {
            outline: self.outline,
            index,
        })
    }

    fn children_inner(&self) -> impl Iterator<Item = Self> + 'a {
        let outline = self.outline;
        let mut index = self.index + 1;
        let subtree_end = outline.records[self.index].subtree_end;
        std::iter::from_fn(move || {
            if index >= subtree_end {
                return None;
            }
            // 跳过子项的整个子树（subtree），使迭代（iteration）只交出直接子项。
            let current = index;
            index = outline.records[current].subtree_end;
            Some(Self {
                outline,
                index: current,
            })
        })
    }

    fn descendants_inner(&self) -> impl Iterator<Item = Self> + 'a {
        let outline = self.outline;
        let subtree_end = outline.records[self.index].subtree_end;
        (self.index + 1..subtree_end).map(move |index| Self { outline, index })
    }

    fn content_inner(&self) -> Option<FileContent<'a>> {
        let file = &self.outline.files[self.outline.records[self.index].file?];
        let latest = match &file.latest {
            DirectoryFileStatus::Declared => FileContentStatus::Declared,
            DirectoryFileStatus::Receiving {
                version,
                expected_bytes,
                received_bytes,
            } => FileContentStatus::Receiving {
                version: *version,
                expected_bytes: *expected_bytes,
                received_bytes: *received_bytes,
            },
            DirectoryFileStatus::Published { version } => {
                FileContentStatus::Published { version: *version }
            }
            DirectoryFileStatus::InvalidUtf8 {
                version,
                valid_up_to,
                error_len,
            } => FileContentStatus::InvalidUtf8 {
                version: *version,
                valid_up_to: *valid_up_to,
                error_len: *error_len,
            },
            DirectoryFileStatus::Unavailable { version, reason } => {
                FileContentStatus::Unavailable {
                    version: *version,
                    reason,
                }
            }
        };
        Some(FileContent {
            latest,
            published: file.published.as_ref(),
        })
    }

    fn file_outline_inner(&self, edition: RustEdition) -> Option<&'a Arc<FileOutline>> {
        let file = &self.outline.files[self.outline.records[self.index].file?];
        file.outlines
            .iter()
            .find(|outline| outline.key().edition == edition)
    }
}

impl DirectoryOutlineError {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InventoryMismatch => formatter.write_str("文件清单对象与输入会话持有的清单不同"),
            Self::NoPublishedSource { key } => {
                write!(
                    formatter,
                    "单文件大纲所属文件没有已发布源码，解析键 {key:?}"
                )
            }
            Self::SourceMismatch { key, published } => write!(
                formatter,
                "大纲的源码对象与已发布源码不同，解析键 {key:?}，已发布文件版本 {published:?}",
            ),
            Self::DuplicateOutline { key } => {
                write!(formatter, "单文件大纲的解析键重复，解析键 {key:?}")
            }
        }
    }
}
