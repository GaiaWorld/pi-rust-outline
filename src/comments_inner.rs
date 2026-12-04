fn format_lookup_error_inner(
    _error: CommentLookupError,
    _formatter: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    todo!("写出查找失败原因")
}

fn parse_syntax_inner(
    _source: Arc<SourceText>,
    _edition: RustEdition,
    _options: CommentOptions,
    _callback: Option<&mut CommentCallback<'_>>,
) -> (ParsedFile, CommentExtraction) {
    todo!("解析一次并运行选定的注释提取")
}

fn parse_outline_inner(
    _source: Arc<SourceText>,
    _edition: RustEdition,
    _options: CommentOptions,
    _callback: Option<&mut CommentCallback<'_>>,
) -> (FileOutline, CommentExtraction) {
    todo!("从同一次解析得到独立大纲与提取记录")
}

fn parse_views_inner(
    _source: Arc<SourceText>,
    _edition: RustEdition,
    _options: CommentOptions,
    _callback: Option<&mut CommentCallback<'_>>,
) -> (ParsedFile, FileOutline, CommentExtraction) {
    todo!("生成两种可读取视图并为每组只运行一次提取")
}

impl CommentIndex {
    fn from_syntax_inner(parsed: &ParsedFile) -> Arc<Self> {
        let _ = ParsedFile::shared_input;
        let _ = SyntaxLocation::of;
        let _ = (parsed, ra_ap_rustc_lexer::FrontmatterAllowed::No);
        let _ = |record: &CommentRecord| record.design;
        // 词元要按真实 Rust 规则分类，并保持原文、码位及确切归属证据。
        todo!("从具体语法树一次建立有序注释、分组及索引")
    }

    fn from_outline_inner(_outline: &FileOutline) -> Arc<Self> {
        todo!("按原文和版本重新解析并建立索引")
    }

    fn comments_inner(&self) -> impl ExactSizeIterator<Item = Comment<'_>> + '_ {
        (0..self.comments.len()).map(|_| todo!("借用一条原注释"))
    }

    fn comments_in_inner(
        &self,
        _range: SourceSpan,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        Ok(std::iter::once_with(|| {
            todo!("在已验证的半开范围内迭代词元")
        }))
    }

    fn groups_inner(&self) -> impl ExactSizeIterator<Item = CommentGroup<'_>> + '_ {
        self.groups.iter().map(|_| todo!("借用一个已有分组"))
    }

    fn for_syntax_inner(
        &self,
        element: &SyntaxElement<'_>,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        let _ = (element.parsed(), &self.owners);
        let _ = SyntaxElement::location;
        let _ = SyntaxLocation::key;
        Ok(std::iter::once_with(|| todo!("查询同源语法节点的确切归属")))
    }

    fn for_outline_inner(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        let _ = (OutlineNode::file, OutlineNode::location, node);
        Ok(std::iter::once_with(|| todo!("查询同源大纲条目的确切归属")))
    }

    fn extract_inner(
        self: &Arc<Self>,
        _selection: CommentSelection<'_>,
        _options: CommentOptions,
        _callback: Option<&mut CommentCallback<'_>>,
    ) -> Result<CommentExtraction, CommentLookupError> {
        // 同组位置、预算及诊断一次核对，已提交的组保持可读。
        todo!("同步调用并发布安全的注释提取结果")
    }
}

impl<'a> Comment<'a> {
    fn raw_inner(&self) -> &'a str {
        todo!("借用原始注释词元")
    }

    fn body_inner(&self) -> &'a str {
        todo!("借用注释的原始正文")
    }

    fn owner_inner(&self) -> Option<CommentOwner<'a>> {
        let _ = self.record().owner;
        todo!("定位词元具有证据的主要归属")
    }

    fn lexical_parent_inner(&self) -> Option<CommentOwner<'a>> {
        let _ = self.record().lexical;
        todo!("定位词元直接的语法父项")
    }

    fn outline_context_inner<'outline>(
        &self,
        _outline: &'outline FileOutline,
    ) -> Result<Option<OutlineNode<'outline>>, CommentLookupError> {
        let _ = FileOutline::containing_node;
        todo!("查找包含词元的大纲上下文")
    }
}

impl CommentOwner<'_> {
    fn syntax_inner<'syntax>(
        &self,
        _parsed: &'syntax ParsedFile,
    ) -> Result<SyntaxElement<'syntax>, CommentLookupError> {
        let _ = self.index;
        todo!("验证原文和解析键并取得精确语法节点")
    }

    fn outline_inner<'outline>(
        &self,
        _outline: &'outline FileOutline,
    ) -> Result<OutlineNode<'outline>, CommentLookupError> {
        let _ = FileOutline::node_at_location;
        todo!("取得此节点在大纲中对应的确切条目")
    }
}

impl<'a> CommentGroup<'a> {
    fn comments_inner(&self) -> impl ExactSizeIterator<Item = Comment<'a>> + 'a {
        let _ = self.index;
        (self.start..self.end).map(|_| todo!("逐条借用分组内原注释"))
    }

    fn owner_inner(&self) -> Option<CommentOwner<'a>> {
        todo!("借用分组可用的确切归属")
    }
}

impl CommentExtraction {
    fn records_inner(&self) -> impl ExactSizeIterator<Item = ExtractedComment<'_>> + '_ {
        (0..self.records.len()).map(|_| todo!("按源码次序借用提取记录"))
    }

    fn for_syntax_inner(
        &self,
        _element: &SyntaxElement<'_>,
    ) -> Result<impl Iterator<Item = ExtractedComment<'_>> + '_, CommentLookupError> {
        let _ = &self.owners;
        Ok(std::iter::once_with(|| todo!("查语法节点索引中的提取记录")))
    }

    fn for_outline_inner(
        &self,
        _node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = ExtractedComment<'_>> + '_, CommentLookupError> {
        Ok(std::iter::once_with(|| todo!("查大纲条目索引中的提取记录")))
    }
}

impl<'a> ExtractedComment<'a> {
    fn comments_inner(&self) -> impl ExactSizeIterator<Item = Comment<'a>> + 'a {
        self.record()
            .comments
            .iter()
            .map(|_| todo!("借用准确的源注释词元"))
    }

    fn owner_inner(&self) -> Option<CommentOwner<'a>> {
        let _ = self.record().owner;
        todo!("从记录读取已验证的关联位置")
    }
}
