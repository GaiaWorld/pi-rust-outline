impl<'inventory> ModuleSources<'inventory> {
    fn capture_inner(
        _inventory: &'inventory FileInventory,
        _session: &SourceSession,
        _outlines: impl IntoIterator<Item = Arc<FileOutline>>,
    ) -> Result<Self, DirectoryOutlineError> {
        // 复用 DirectoryOutline::capture。用不同清单和重复解析键（parse key）核对
        // 错误，用会话释放后仍可读的目录与文件核对捕获的所有权（ownership）。
        todo!("固定同一次目录捕获及其原清单")
    }

    fn directory_inner(&self) -> &DirectoryOutline<'inventory> {
        let _ = (self.inventory, &self.directory);
        todo!("借用模块源码中同次捕获的目录大纲")
    }
}

impl<'a> ModuleTree<'a> {
    fn build_inner(
        _sources: &'a ModuleSources<'a>,
        _context: BuildContext<'a>,
        _budget: ModuleBudget,
    ) -> Result<Self, ModuleBuildError> {
        // 核对输入并预留根。用显式栈（stack）处理同级范围和后续展开。
        // 首次处理解析键（parse key）时计入文件预算，保存捕获状态和同源大纲供后续实例复用。
        // 跨文件入口检查活跃祖先。完成或停止时都收束索引。
        // 用双候选、两种条件配置、共用文件、残缺语法及各类预算的边界验证。
        let _ = |tree: &Self, record_index: usize, file_index: usize, candidate_index: usize| {
            let Self {
                sources: _sources,
                context: _context,
                records,
                files,
                candidates,
                file_index: _file_index,
                candidate_index: _candidate_index,
                limit: _limit,
            } = tree;
            let ModuleRecord {
                parent: _parent,
                subtree_end: _subtree_end,
                declaration: _declaration,
                name,
                lexical_scope: _lexical_scope,
                activity: _activity,
                resolution: _resolution,
                candidates: _candidates,
                file: _file,
                definition: _definition,
            } = &records[record_index];
            let ModuleFile {
                path: _path,
                content: _content,
                outline: _outline,
            } = &files[file_index];
            let CandidateRecord {
                base: _base,
                requested: _requested,
                path: _path,
                lookup: _lookup,
            } = &candidates[candidate_index];
            match name {
                ModuleName::Absent | ModuleName::Original => {}
                ModuleName::Normalized(_normalized) => {}
            }
        };
        let _ = |normalized| {
            [
                ModuleName::Absent,
                ModuleName::Original,
                ModuleName::Normalized(normalized),
            ]
        };
        todo!("构建并收束单个编译实例的逻辑模块树")
    }

    fn context_inner(&self) -> &BuildContext<'a> {
        todo!("借用此树采用的构建上下文")
    }

    fn root_inner(&self) -> ModuleNode<'_> {
        todo!("读取预留在首项的根模块实例")
    }

    fn nodes_inner(&self) -> impl Iterator<Item = ModuleNode<'_>> + '_ {
        std::iter::from_fn(|| todo!("从根开始按先序迭代模块实例"))
    }

    fn instances_for_file_inner(&self, _file_id: u64) -> impl Iterator<Item = ModuleNode<'_>> + '_ {
        // 核对已选但未发布的文件、同文件的内联模块及兄弟实例都可按先序查回。
        std::iter::from_fn(|| todo!("从文件索引按先序取得模块实例"))
    }

    fn candidates_for_path_inner(
        &self,
        _path: &VirtualPath,
    ) -> impl Iterator<Item = ModuleNode<'_>> + '_ {
        // 用根标识及原样相对路径定位有序下标。核对同一目标两次命中仍只返回一次。
        std::iter::from_fn(|| todo!("从候选路径索引读取已记录的模块实例"))
    }

    fn limit_reached_inner(&self) -> Option<ModuleLimit> {
        todo!("读取第一次需要超过预算的位置")
    }
}

impl<'a> ModuleNode<'a> {
    fn name_inner(&self) -> Option<&'a str> {
        let _ = (self.tree, self.index);
        // 优先借用去除原始标识符（raw identifier）前缀的源码，只有规范名称变化才另存。
        todo!("读取此实例的逻辑名称")
    }

    fn declaration_inner(&self) -> Option<OutlineNode<'a>> {
        // 以来源文件和先序下标借用原大纲。核对同文件中相同拼写的两个声明不会混淆。
        todo!("借用单文件大纲中与此实例对应的原声明")
    }

    fn lexical_scope_inner(&self) -> Option<SourceSpan> {
        todo!("读取该声明最近的块作用域")
    }

    fn parent_inner(&self) -> Option<Self> {
        todo!("从父下标读取同树中的直接父项")
    }

    fn children_inner(&self) -> impl Iterator<Item = Self> + 'a {
        std::iter::from_fn(|| todo!("以子树的结束位置按序访问直接子项"))
    }

    fn descendants_inner(&self) -> impl Iterator<Item = Self> + 'a {
        std::iter::from_fn(|| todo!("按先序遍历当前实例之后的全部后代"))
    }

    fn activity_inner(&self) -> ModuleActivity {
        todo!("读取控制此实例的条件结论")
    }

    fn resolution_inner(&self) -> ModuleResolution {
        todo!("读取此模块实例的解析结果")
    }

    fn candidates_inner(&self) -> impl Iterator<Item = ModuleCandidate<'a>> + 'a {
        std::iter::from_fn(|| todo!("借用此实例保留的候选范围及查询证据"))
    }

    fn content_inner(&self) -> Option<FileContent<'a>> {
        // 最新状态与最近成功文本分别读取。核对接收或失败的新版与原可读版本同时存在。
        todo!("借用已选 Rust 文件在捕获时的内容状态")
    }

    fn definition_inner(&self) -> Option<ModuleDefinition<'a>> {
        // 原文范围必须与采用的大纲解析键（parse key）一致。分别核对整文件和内联主体。
        todo!("借用同源的模块定义及所在文件")
    }
}

impl ModuleBuildError {
    fn fmt_inner(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("显示无效或冲突的构建输入及对应下标")
    }
}
