impl TextDiagram {
    fn syntax_inner<'a>(
        _roots: impl IntoIterator<Item = DiagramRoot<SyntaxElement<'a>>>,
        _options: DiagramOptions,
    ) -> Self {
        let _ = SyntaxElement::diagram_children;
        todo!("渲染所选语法元素和可用诊断")
    }

    fn outline_inner<'a>(
        _roots: impl IntoIterator<Item = DiagramRoot<OutlineNode<'a>>>,
        _options: DiagramOptions,
    ) -> Self {
        todo!("渲染所选大纲条目")
    }

    fn file_outline_inner(_file: &FileOutline, _options: DiagramOptions) -> Self {
        todo!("渲染完整单文件大纲")
    }

    fn directory_inner<'a>(
        _roots: impl IntoIterator<Item = DiagramRoot<DirectoryNode<'a>>>,
        _edition: RustEdition,
        _options: DiagramOptions,
    ) -> Self {
        todo!("渲染目录及已有文件大纲")
    }

    fn modules_inner<'a>(
        _tree: &'a ModuleTree<'a>,
        _roots: impl IntoIterator<Item = DiagramRoot<ModuleNode<'a>>>,
        _dependencies: Option<&'a CrateDependencies<'a>>,
        _options: DiagramOptions,
    ) -> Result<Self, DiagramError> {
        todo!("核对真实树和证据后渲染逻辑模块")
    }
}

impl DiagramError {
    fn fmt_inner(&self, _formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        todo!("显示哪个证据或根不属于给定树")
    }
}
