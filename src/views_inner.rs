use crate::source::SourceText;
use crate::syntax::ParseKey;

impl<'a> ViewSnapshot<'a> {
    fn capture_inner(
        id: u64,
        inventory: &'a FileInventory,
        session: &SourceSession,
        previous: Option<&ViewSnapshot<'_>>,
        requests: &[ViewRequest],
        budget: CacheBudget,
    ) -> Result<Self, ViewError> {
        if !std::ptr::eq(inventory, session.inventory()) {
            return Err(ViewError::Capture(DirectoryOutlineError::InventoryMismatch));
        }

        let mut keys: BTreeMap<u64, Vec<(RustEdition, usize)>> = BTreeMap::new();
        for (index, request) in requests.iter().enumerate() {
            if session.content(request.file_id).is_none() {
                return Err(ViewError::File(request.file_id));
            }
            let editions = keys.entry(request.file_id).or_default();
            if let Some(&(_, first)) = editions
                .iter()
                .find(|&(edition, _)| *edition == request.edition)
            {
                return Err(ViewError::DuplicateRequest {
                    first,
                    second: index,
                });
            }
            editions.push((request.edition, index));
        }

        let mut syntax: BTreeMap<u64, Vec<Arc<ParsedFile>>> = BTreeMap::new();
        let mut outlines = Vec::new();
        let mut cache = Vec::with_capacity(requests.len());
        let mut files_left = budget.files;
        let mut bytes_left = budget.source_bytes;
        let mut stopped = false;
        for &request in requests {
            let Some(source) = session
                .content(request.file_id)
                .and_then(|content| content.published)
            else {
                cache.push(CacheEntry {
                    request,
                    status: CacheStatus::Unavailable,
                });
                continue;
            };
            let bytes = source.text().len() as u64;
            if stopped || files_left == 0 || bytes > bytes_left {
                // 保留已按顺序接纳的请求，预算停止后无需考虑后续请求的原文大小。
                stopped = true;
                cache.push(CacheEntry {
                    request,
                    status: CacheStatus::Budget,
                });
                continue;
            }
            files_left -= 1;
            bytes_left -= bytes;

            let mut parsed = previous
                .and_then(|old| old.retained_syntax(request.file_id, request.edition))
                .filter(|parsed| std::ptr::eq(parsed.source(), source.as_ref()))
                .cloned();
            let saved_syntax =
                if matches!(request.views, RetainedViews::Syntax | RetainedViews::Both) {
                    let state = if parsed.is_some() {
                        CacheUse::Reused
                    } else {
                        CacheUse::Built
                    };
                    let tree = parsed.get_or_insert_with(|| {
                        Arc::new(ParsedFile::parse(Arc::clone(source), request.edition))
                    });
                    syntax
                        .entry(request.file_id)
                        .or_default()
                        .push(Arc::clone(tree));
                    Some(state)
                } else {
                    None
                };
            let saved_outline =
                if matches!(request.views, RetainedViews::Outline | RetainedViews::Both) {
                    let original = previous
                        .and_then(|old| old.retained_outline(request.file_id, request.edition))
                        .filter(|outline| std::ptr::eq(outline.source(), source.as_ref()));
                    if let Some(outline) = original {
                        outlines.push(Arc::clone(outline));
                        Some(CacheUse::Reused)
                    } else {
                        let tree = parsed.get_or_insert_with(|| {
                            Arc::new(ParsedFile::parse(Arc::clone(source), request.edition))
                        });
                        outlines.push(Arc::new(FileOutline::from_parsed(tree)));
                        Some(CacheUse::Built)
                    }
                } else {
                    None
                };
            cache.push(CacheEntry {
                request,
                status: CacheStatus::Retained {
                    syntax: saved_syntax,
                    outline: saved_outline,
                },
            });
        }
        let sources =
            ModuleSources::capture(inventory, session, outlines).map_err(ViewError::Capture)?;
        Ok(Self {
            id,
            inventory,
            sources,
            syntax,
            cache,
        })
    }

    fn directory_inner(&self) -> &DirectoryOutline<'a> {
        self.sources.directory()
    }

    fn modules_inner<'tree>(
        &'tree self,
        context: BuildContext<'tree>,
        budget: ModuleBudget,
    ) -> Result<ModuleTree<'tree>, ModuleBuildError> {
        ModuleTree::build(&self.sources, context, budget)
    }

    fn syntax_inner(
        &self,
        file_id: u64,
        edition: RustEdition,
        byte_limit: u32,
    ) -> Result<Arc<ParsedFile>, ViewError> {
        if let Some(parsed) = self.retained_syntax(file_id, edition) {
            return Ok(Arc::clone(parsed));
        }
        let source = self.published(file_id)?;
        check_source_limit(source, byte_limit)?;
        Ok(Arc::new(ParsedFile::parse(Arc::clone(source), edition)))
    }

    fn outline_inner(
        &self,
        file_id: u64,
        edition: RustEdition,
        byte_limit: u32,
    ) -> Result<Arc<FileOutline>, ViewError> {
        if let Some(outline) = self.retained_outline(file_id, edition) {
            return Ok(Arc::clone(outline));
        }
        let source = self.published(file_id)?;
        check_source_limit(source, byte_limit)?;
        let parsed = self.syntax(file_id, edition, byte_limit)?;
        Ok(Arc::new(FileOutline::from_parsed(&parsed)))
    }

    fn details_inner(
        &self,
        target: &OutlineNode<'_>,
        byte_limit: u32,
    ) -> Result<SyntaxDetail, ViewError> {
        let file = target.file();
        let key = file.key();
        let source = self.published(key.version.file_id)?;
        let actual = ParseKey {
            version: source.version(),
            edition: key.edition,
        };
        if actual != key {
            return Err(ViewError::Link(OutlineLinkError::ParseKeyMismatch {
                expected: key,
                actual,
            }));
        }
        if !std::ptr::eq(file.source(), source.as_ref()) {
            return Err(ViewError::Link(OutlineLinkError::SourceMismatch));
        }
        let location = target
            .location()
            .ok_or(ViewError::Link(OutlineLinkError::NodeUnavailable))?;
        let parsed = self.syntax(key.version.file_id, key.edition, byte_limit)?;
        target.syntax(&parsed).map_err(ViewError::Link)?;
        Ok(SyntaxDetail { parsed, location })
    }

    fn retained_syntax(&self, file_id: u64, edition: RustEdition) -> Option<&Arc<ParsedFile>> {
        self.syntax
            .get(&file_id)?
            .iter()
            .find(|parsed| parsed.key().edition == edition)
    }

    fn retained_outline(&self, file_id: u64, edition: RustEdition) -> Option<&Arc<FileOutline>> {
        let path = self.inventory.path_of(file_id)?;
        self.directory().node(path)?.file_outline(edition)
    }

    fn published(&self, file_id: u64) -> Result<&Arc<SourceText>, ViewError> {
        let content = self
            .inventory
            .path_of(file_id)
            .and_then(|path| self.directory().node(path))
            .and_then(|node| node.content())
            .ok_or(ViewError::File(file_id))?;
        content
            .published
            .ok_or(ViewError::SourceUnavailable(file_id))
    }
}

fn check_source_limit(source: &SourceText, byte_limit: u32) -> Result<(), ViewError> {
    // SourceText 在接纳源码时已限制字节数量为 u32。
    let bytes = source.text().len() as u32;
    if bytes > byte_limit {
        return Err(ViewError::ByteLimit {
            bytes,
            limit: byte_limit,
        });
    }
    Ok(())
}

impl SyntaxDetail {
    fn node_inner(&self) -> Option<SyntaxElement<'_>> {
        let location = self.location;
        self.parsed
            .node_at(location.span, location.depth, location.kind)
    }
}

fn syntax_walk_inner(
    root: SyntaxElement<'_>,
) -> impl Iterator<Item = (usize, SyntaxElement<'_>)> + '_ {
    root.walk_elements()
}

impl<I: Iterator> Pages<I> {
    fn new_inner(entries: I) -> Self {
        Self {
            entries,
            complete: false,
        }
    }

    fn next_page_inner(
        &mut self,
        limit: NonZeroUsize,
        mut stop: Option<&mut dyn FnMut() -> bool>,
    ) -> Page<I::Item> {
        let mut items = Vec::new();
        if self.complete {
            return Page {
                items,
                status: PageStatus::Complete,
            };
        }
        for _ in 0..limit.get() {
            // 先询问停止回调（callback），以免取消时提前消费原迭代器。
            if stop.as_mut().is_some_and(|check| check()) {
                return Page {
                    items,
                    status: PageStatus::Cancelled,
                };
            }
            let Some(item) = self.entries.next() else {
                self.complete = true;
                return Page {
                    items,
                    status: PageStatus::Complete,
                };
            };
            items.push(item);
        }
        Page {
            items,
            status: PageStatus::Full,
        }
    }
}

impl ViewError {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Capture(error) => fmt::Display::fmt(error, formatter),
            Self::File(file_id) => write!(formatter, "文件 {file_id} 未登记为 Rust 源码"),
            Self::DuplicateRequest { first, second } => write!(
                formatter,
                "请求 {first} 和 {second} 使用相同的文件及 Rust 版本"
            ),
            Self::SourceUnavailable(file_id) => {
                write!(formatter, "文件 {file_id} 当前没有已发布原文")
            }
            Self::ByteLimit { bytes, limit } => {
                write!(formatter, "重建需要读取 {bytes} 字节，超过上限 {limit}")
            }
            Self::Link(error) => fmt::Display::fmt(error, formatter),
        }
    }
}
