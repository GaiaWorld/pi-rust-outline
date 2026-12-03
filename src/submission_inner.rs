use std::collections::btree_map::Entry;

use crate::inventory::InventoryLookup;

impl SourceSession {
    fn content_inner(&self, file_id: u64) -> Option<FileContent<'_>> {
        self.check_file(file_id).ok()?;
        let Some(state) = self.files.get(&file_id) else {
            return Some(FileContent {
                latest: FileContentStatus::Declared,
                published: None,
            });
        };

        let latest = match &state.unpublished {
            Some(UnpublishedContent::Receiving {
                input,
                expected_bytes,
            }) => FileContentStatus::Receiving {
                version: input.version(),
                expected_bytes: *expected_bytes,
                received_bytes: input.received_bytes().expect("接收中的文件仍持有连续前缀"),
            },
            Some(UnpublishedContent::InvalidUtf8 {
                revision,
                valid_up_to,
                error_len,
            }) => FileContentStatus::InvalidUtf8 {
                version: FileVersion {
                    file_id,
                    revision: *revision,
                },
                valid_up_to: *valid_up_to,
                error_len: *error_len,
            },
            Some(UnpublishedContent::Unavailable { revision, reason }) => {
                FileContentStatus::Unavailable {
                    version: FileVersion {
                        file_id,
                        revision: *revision,
                    },
                    reason,
                }
            }
            None => FileContentStatus::Published {
                version: state.published_source().version(),
            },
        };
        Some(FileContent {
            latest,
            published: state.published.as_ref(),
        })
    }

    fn begin_inner(
        &mut self,
        version: FileVersion,
        expected_bytes: Option<u32>,
    ) -> Result<(), SourceSessionError> {
        let byte_limit = self.byte_limit;
        let entry = match self.checked_entry(version)? {
            (Entry::Occupied(entry), true) => {
                return match &entry.get().unpublished {
                    Some(UnpublishedContent::Receiving {
                        expected_bytes: declared,
                        ..
                    }) if *declared == expected_bytes => Ok(()),
                    _ => Err(SourceSessionError::VersionConflict { version }),
                };
            }
            (entry, _) => entry,
        };

        // 声明长度（declared length）通过校验后，新接收才可替换同文件此前的接收。
        let input = FileInput::begin(version, expected_bytes, byte_limit)
            .map_err(SourceSessionError::Input)?;
        store_unpublished(
            entry,
            UnpublishedContent::Receiving {
                input,
                expected_bytes,
            },
        );
        Ok(())
    }

    fn push_chunk_inner(
        &mut self,
        version: FileVersion,
        offset: u32,
        bytes: &[u8],
    ) -> Result<u32, SourceSessionError> {
        let (Entry::Occupied(mut entry), true) = self.checked_entry(version)? else {
            return Err(SourceSessionError::NotReceiving { version });
        };
        let Some(UnpublishedContent::Receiving { input, .. }) = &mut entry.get_mut().unpublished
        else {
            return Err(SourceSessionError::NotReceiving { version });
        };
        input
            .push_chunk(offset, bytes)
            .map_err(SourceSessionError::Input)
    }

    fn finish_inner(
        &mut self,
        version: FileVersion,
    ) -> Result<Arc<SourceText>, SourceSessionError> {
        let (Entry::Occupied(mut entry), true) = self.checked_entry(version)? else {
            return Err(SourceSessionError::NotReceiving { version });
        };
        let result = match &mut entry.get_mut().unpublished {
            Some(UnpublishedContent::Receiving { input, .. }) => input.finish(),
            None => return Ok(Arc::clone(entry.get().published_source())),
            _ => return Err(SourceSessionError::NotReceiving { version }),
        };
        publish_result(Entry::Occupied(entry), version, result)
    }

    fn submit_inner(
        &mut self,
        version: FileVersion,
        bytes: Vec<u8>,
    ) -> Result<Arc<SourceText>, SourceSessionError> {
        let byte_limit = self.byte_limit;
        let entry = match self.checked_entry(version)? {
            (Entry::Occupied(entry), true) => {
                return match entry.get() {
                    FileState {
                        published: Some(source),
                        unpublished: None,
                    } if source.text().as_bytes() == bytes => Ok(Arc::clone(source)),
                    _ => Err(SourceSessionError::VersionConflict { version }),
                };
            }
            (entry, _) => entry,
        };
        publish_result(
            entry,
            version,
            SourceText::from_bytes(version, bytes, byte_limit),
        )
    }

    fn mark_unavailable_inner(
        &mut self,
        version: FileVersion,
        reason: String,
    ) -> Result<(), SourceSessionError> {
        // 活动接收可由同版不可用状态结束。同版同原因重放（replay）直接复用现状。
        let entry = match self.checked_entry(version)? {
            (Entry::Occupied(entry), true) => match &entry.get().unpublished {
                Some(UnpublishedContent::Receiving { .. }) => Entry::Occupied(entry),
                Some(UnpublishedContent::Unavailable {
                    reason: previous, ..
                }) if *previous == reason => return Ok(()),
                _ => return Err(SourceSessionError::VersionConflict { version }),
            },
            (entry, _) => entry,
        };
        store_unpublished(
            entry,
            UnpublishedContent::Unavailable {
                revision: version.revision,
                reason,
            },
        );
        Ok(())
    }

    fn check_file(&self, file_id: u64) -> Result<(), SourceSessionError> {
        let path = self
            .inventory
            .path_of(file_id)
            .ok_or(SourceSessionError::UnknownFile { file_id })?;
        match self.inventory.lookup(path) {
            InventoryLookup::Listed(entry) if entry.is_rust_source() => Ok(()),
            _ => Err(SourceSessionError::NonRustFile { file_id }),
        }
    }

    // 先检查文件清单（inventory）和修订号（revision）。条目入口保留查找位置，接纳前无状态写入。
    // true 表示请求的文件版本（file version）与该文件最新接纳的版本相同。
    fn checked_entry(
        &mut self,
        version: FileVersion,
    ) -> Result<(Entry<'_, u64, FileState>, bool), SourceSessionError> {
        self.check_file(version.file_id)?;
        let entry = self.files.entry(version.file_id);
        let Entry::Occupied(current) = &entry else {
            return Ok((entry, false));
        };
        let revision = current.get().latest_revision();
        if version.revision < revision {
            return Err(SourceSessionError::StaleVersion {
                requested: version,
                latest: FileVersion {
                    file_id: version.file_id,
                    revision,
                },
            });
        }
        Ok((entry, version.revision == revision))
    }
}

impl FileState {
    fn latest_revision(&self) -> u64 {
        match &self.unpublished {
            Some(UnpublishedContent::Receiving { input, .. }) => input.version().revision,
            Some(
                UnpublishedContent::InvalidUtf8 { revision, .. }
                | UnpublishedContent::Unavailable { revision, .. },
            ) => *revision,
            None => self.published_source().version().revision,
        }
    }

    // 仅在未发布状态为空时读取。该情形由成功发布同时建立并保存源码文本（source text）。
    fn published_source(&self) -> &Arc<SourceText> {
        self.published.as_ref().expect("已发布版本持有源码文本")
    }
}

fn store_unpublished(entry: Entry<'_, u64, FileState>, unpublished: UnpublishedContent) {
    // 最近成功的源码文本（source text）仍由同一记录共享持有。
    match entry {
        Entry::Occupied(mut entry) => entry.get_mut().unpublished = Some(unpublished),
        Entry::Vacant(entry) => {
            entry.insert(FileState {
                published: None,
                unpublished: Some(unpublished),
            });
        }
    }
}

fn publish_result(
    entry: Entry<'_, u64, FileState>,
    version: FileVersion,
    result: Result<SourceText, SourceInputError>,
) -> Result<Arc<SourceText>, SourceSessionError> {
    match result {
        Ok(source) => {
            let source = Arc::new(source);
            // 已验证文本及清除后的未发布状态一同成为当前的文件状态（file state）。
            let state = FileState {
                published: Some(Arc::clone(&source)),
                unpublished: None,
            };
            match entry {
                Entry::Occupied(mut entry) => {
                    entry.insert(state);
                }
                Entry::Vacant(entry) => {
                    entry.insert(state);
                }
            }
            Ok(source)
        }
        Err(error) => {
            // 编码失败结束该版。未收齐或超限由下层拒绝，原接收和旧文本继续可读。
            if let SourceInputError::InvalidUtf8 {
                valid_up_to,
                error_len,
            } = error
            {
                store_unpublished(
                    entry,
                    UnpublishedContent::InvalidUtf8 {
                        revision: version.revision,
                        valid_up_to,
                        error_len,
                    },
                );
            }
            Err(SourceSessionError::Input(error))
        }
    }
}

impl SourceSessionError {
    fn fmt_inner(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::UnknownFile { file_id } => write!(f, "文件标识 {file_id} 未登记"),
            Self::NonRustFile { file_id } => write!(f, "文件标识 {file_id} 未归为 Rust 源码"),
            Self::StaleVersion { requested, latest } => write!(
                f,
                "文件标识 {} 的修订号 {} 早于最新接纳的修订号 {}",
                requested.file_id, requested.revision, latest.revision,
            ),
            Self::NotReceiving { version } => write!(
                f,
                "文件标识 {} 的修订号 {} 无适用的活动接收",
                version.file_id, version.revision,
            ),
            Self::VersionConflict { version } => write!(
                f,
                "文件标识 {} 的修订号 {} 与已接纳的状态或内容冲突",
                version.file_id, version.revision,
            ),
            Self::Input(error) => fmt::Display::fmt(error, f),
        }
    }
}
