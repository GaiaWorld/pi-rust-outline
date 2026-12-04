impl<'a> ViewSnapshot<'a> {
    fn capture_inner(
        id: u64,
        inventory: &'a FileInventory,
        session: &SourceSession,
        previous: Option<&ViewSnapshot<'_>>,
        requests: &[ViewRequest],
        budget: CacheBudget,
    ) -> Result<Self, ViewError> {
        let _ = (id, inventory, session, previous, requests, budget);
        todo!("从同一次提交状态建立只读快照")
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
        let _ = (file_id, edition, byte_limit, &self.syntax, self.inventory);
        todo!("复用或从同一原文重建语法结果")
    }

    fn outline_inner(
        &self,
        file_id: u64,
        edition: RustEdition,
        byte_limit: u32,
    ) -> Result<Arc<FileOutline>, ViewError> {
        let _ = (file_id, edition, byte_limit);
        todo!("复用或从同一原文取得大纲")
    }

    fn details_inner(
        &self,
        target: &OutlineNode<'_>,
        byte_limit: u32,
    ) -> Result<SyntaxDetail, ViewError> {
        let _ = (target, byte_limit);
        todo!("核验同源大纲位置")
    }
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
        stop: Option<&mut dyn FnMut() -> bool>,
    ) -> Page<I::Item> {
        let _ = (limit, stop, &self.entries, self.complete);
        todo!("消费原迭代器，不读取多于已选元素")
    }
}

impl ViewError {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}
