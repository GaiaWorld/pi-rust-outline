impl FileReferences {
    fn from_syntax_inner(parsed: &ParsedFile) -> Self {
        let _ = parsed;
        todo!("按语法角色提取位置及模块范围")
    }

    fn from_outline_inner(outline: &FileOutline) -> Self {
        let _ = outline;
        todo!("从大纲对应原文构建源码引用")
    }

    fn from_fragment_inner(
        source: Arc<SourceText>,
        span: SourceSpan,
        edition: crate::syntax::RustEdition,
        fragment: ExpansionFragment,
    ) -> Option<Self> {
        let _ = (source, span, edition, fragment);
        todo!("按生成片段上下文读取引用")
    }

    fn references_inner(&self) -> std::iter::Empty<SourceReference<'_>> {
        todo!("按序借用原引用")
    }

    fn in_syntax_inner(
        &self,
        element: &SyntaxElement<'_>,
    ) -> Option<std::iter::Empty<SourceReference<'_>>> {
        let _ = element;
        todo!("核对同源语法范围")
    }

    fn in_outline_inner(
        &self,
        node: &OutlineNode<'_>,
    ) -> Option<std::iter::Empty<SourceReference<'_>>> {
        let _ = node;
        todo!("核对同源大纲范围")
    }
}

impl<'a> SourceReference<'a> {
    fn kind_inner(&self) -> ReferenceKind {
        self.file.records[self.index].kind
    }

    fn span_inner(&self) -> SourceSpan {
        self.file.records[self.index].location.span
    }

    fn path_parts_inner(&self) -> &'a [SourceSpan] {
        &self.file.records[self.index].parts
    }

    fn head_inner(&self) -> Option<SourceSpan> {
        self.file.records[self.index].head
    }

    fn alias_inner(&self) -> Option<SourceSpan> {
        self.file.records[self.index].alias
    }

    fn lexical_block_inner(&self) -> Option<SourceSpan> {
        self.file.records[self.index].lexical_block
    }

    fn recovered_inner(&self) -> bool {
        self.file.records[self.index].recovered
    }

    fn syntax_inner<'parsed>(&self, parsed: &'parsed ParsedFile) -> Option<SyntaxElement<'parsed>> {
        let _ = parsed;
        todo!("核对原文和解析键后定位语法节点")
    }
}

impl<'a> CrateDependencies<'a> {
    fn capture_inner(
        tree: &'a ModuleTree<'a>,
        declarations: &'a [CargoDependency<'a>],
        files: impl IntoIterator<Item = &'a FileReferences>,
        facts: DependencyFacts<'a, '_>,
    ) -> Result<Self, DependencyError> {
        let _ = (tree, declarations, files, facts);
        todo!("核对编译实例及证据后建立只读索引")
    }

    fn references_inner(
        &self,
        module: ModuleNode<'_>,
    ) -> Result<std::iter::Empty<ResolvedReference<'a>>, DependencyError> {
        let _ = (module, &self.tree, &self.files, &self.bindings);
        todo!("读取模块的文件及范围")
    }

    fn external_crates_inner(
        &self,
        module: ModuleNode<'_>,
    ) -> Result<std::iter::Empty<ExternalCrate<'a>>, DependencyError> {
        let _ = (module, &self.external);
        todo!("读取模块的外部库身份")
    }

    fn references_to_inner(
        &self,
        module: ModuleNode<'_>,
        external: ExternalCrate<'a>,
    ) -> Result<std::iter::Empty<ResolvedReference<'a>>, DependencyError> {
        let _ = (module, external);
        todo!("读取外部库的确认引用")
    }

    fn coverage_inner(
        &self,
        module: ModuleNode<'_>,
    ) -> Result<std::iter::Empty<EvidenceCoverage<'a>>, DependencyError> {
        let _ = (module, &self.coverage);
        todo!("借用宿主报告的已检查范围")
    }

    fn generated_files_inner(&self) -> std::iter::Empty<GeneratedFileEvidence<'a>> {
        let _ = &self.generated_files;
        todo!("借用同次构建的生成文件")
    }

    fn binding_inner(
        &self,
        module: ModuleNode<'_>,
        reference: SourceReference<'_>,
        expansion: Option<SourceReference<'_>>,
    ) -> Result<Option<ResolvedReference<'a>>, DependencyError> {
        let _ = (module, reference, expansion);
        todo!("读取一个确切引用的绑定")
    }

    fn references_in_expansion_inner(
        &self,
        module: ModuleNode<'_>,
        call: SourceReference<'_>,
    ) -> Result<Option<std::iter::Empty<ResolvedReference<'a>>>, DependencyError> {
        let _ = (module, call);
        todo!("沿确切调用读取其已生成引用")
    }

    fn expansion_inner(
        &self,
        module: ModuleNode<'_>,
        call: SourceReference<'_>,
    ) -> Result<Option<ExpansionEvidence<'a>>, DependencyError> {
        let _ = (module, call, &self.expansions);
        todo!("读取指定宏调用的已提供来源")
    }
}

impl DependencyError {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}

// 骨架的类型连接由函数项检查。此处没有运行时调用或默认资料。
const _: fn(&FileReferences) = |file| {
    let _ = (&file.scopes, file.fragment);
};
const _: for<'a, 'tree> fn(
    &'tree ModuleTree<'a>,
    u64,
) -> Option<(&'tree VirtualPath, &'tree SourceText)> =
    |tree, file_id| tree.published_source(file_id);
const _: for<'a, 'tree> fn(&ModuleNode<'a>, &ModuleTree<'tree>) -> Option<usize> =
    |node, tree| node.index_in(tree);
