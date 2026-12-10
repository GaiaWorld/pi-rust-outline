fn parse_outline_inner(
    source: Arc<SourceText>,
    edition: RustEdition,
    options: CommentOptions,
    callback: Option<&mut CommentCallback<'_>>,
) -> (FileOutline, CommentExtraction) {
    let (parsed, extraction) = parse_syntax(source, edition, options, callback);
    let outline = FileOutline::from_parsed_with_comments(&parsed, Arc::clone(extraction.index()));
    (outline, extraction)
}

fn parse_views_inner(
    source: Arc<SourceText>,
    edition: RustEdition,
    options: CommentOptions,
    callback: Option<&mut CommentCallback<'_>>,
) -> (ParsedFile, FileOutline, CommentExtraction) {
    let (parsed, extraction) = parse_syntax(source, edition, options, callback);
    let outline = FileOutline::from_parsed_with_comments(&parsed, Arc::clone(extraction.index()));
    (parsed, outline, extraction)
}

impl CommentIndex {
    fn from_outline_inner(outline: &FileOutline) -> Arc<Self> {
        Self::from_syntax(&outline.parse_syntax())
    }

    fn for_outline_inner(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        Ok(self.for_location(self.outline_location(node)?))
    }

    fn outline_location(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<Option<SyntaxLocation>, CommentLookupError> {
        let file = node.file();
        self.check_source(file.key(), file.source())?;
        Ok(node.location())
    }
}

impl Comment<'_> {
    fn outline_context_inner<'outline>(
        &self,
        outline: &'outline FileOutline,
    ) -> Result<Option<OutlineNode<'outline>>, CommentLookupError> {
        self.check_source(outline.key(), outline.source())?;
        Ok(outline.containing_node(self.span()))
    }
}

impl CommentOwner<'_> {
    fn outline_inner<'outline>(
        &self,
        outline: &'outline FileOutline,
    ) -> Result<OutlineNode<'outline>, CommentLookupError> {
        self.check_source(outline.key(), outline.source())?;
        outline
            .node_at_location(self.archive_location())
            .ok_or(CommentLookupError::NoOutlineNode)
    }
}

impl CommentExtraction {
    fn for_outline_inner(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = ExtractedComment<'_>> + '_, CommentLookupError> {
        Ok(self.records_for(self.index().outline_location(node)?))
    }
}
