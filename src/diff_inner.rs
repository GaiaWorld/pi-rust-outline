impl<'a> SyntaxDiff<'a> {
    fn compare_inner(
        before: DiffInput<SyntaxElement<'a>>,
        after: DiffInput<SyntaxElement<'a>>,
        options: DiffOptions,
    ) -> Self {
        let _ = (before.view.syntax_kind(), after.view.syntax_kind(), options);
        todo!("在预算内比较两端真实语法结构")
    }
}

impl<'a> OutlineDiff<'a> {
    fn compare_inner(
        before: DiffInput<OutlineSelection<'a>>,
        after: DiffInput<OutlineSelection<'a>>,
        options: DiffOptions,
        mapping: &[OutlineMapping<'a>],
    ) -> Result<Self, DiffError<'a>> {
        let _ = (before, after, options, mapping);
        // 这些函数项在骨架阶段只验证下层稳定出口的类型。
        let _ = OutlineNode::index_in;
        let _ = CrateDependencies::is_for;
        todo!("核对选区及映射并比较大纲")
    }
}

impl<'a> TextPatch<'a> {
    fn between_inner(before: &'a SourceText, after: &'a SourceText) -> Self {
        let _ = (before, after);
        todo!("确认共同边界及旧版替换区间")
    }

    fn apply_inner(
        &self,
        source: &SourceText,
        byte_limit: u32,
    ) -> Result<String, DiffError<'static>> {
        let _ = (source, byte_limit);
        todo!("按已验证的旧位置重放原文")
    }
}

impl DiffError<'_> {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(formatter, "{self:?}")
    }
}
