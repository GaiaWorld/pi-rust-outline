use ra_ap_rustc_lexer::{is_whitespace, tokenize, DocStyle, FrontmatterAllowed, TokenKind};
use ra_ap_syntax::ast::HasName;
use ra_ap_syntax::{ast, AstNode, AstToken, SyntaxKind, SyntaxNode, SyntaxToken, TextRange};

fn format_lookup_error_inner(
    error: CommentLookupError,
    formatter: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    let message = match error {
        CommentLookupError::ParseKeyMismatch => "注释索引和目标的解析键不同",
        CommentLookupError::SourceMismatch => "注释索引和目标的原文对象不同",
        CommentLookupError::InvalidRange => "所选范围超出原文或不在 UTF-8 字符边界",
        CommentLookupError::OwnerUnavailable => "无法确认确切的归属节点",
        CommentLookupError::NoOutlineNode => "此语法节点没有对应的大纲条目",
    };
    formatter.write_str(message)
}

fn parse_syntax_inner(
    source: Arc<SourceText>,
    edition: RustEdition,
    options: CommentOptions,
    callback: Option<&mut CommentCallback<'_>>,
) -> (ParsedFile, CommentExtraction) {
    let parsed = ParsedFile::parse(source, edition);
    let index = CommentIndex::from_syntax(&parsed);
    let extraction = extract_groups(&index, 0..index.comments.len(), None, options, callback);
    (parsed, extraction)
}

fn parse_outline_inner(
    source: Arc<SourceText>,
    edition: RustEdition,
    options: CommentOptions,
    callback: Option<&mut CommentCallback<'_>>,
) -> (FileOutline, CommentExtraction) {
    let (parsed, extraction) = parse_syntax_inner(source, edition, options, callback);
    (FileOutline::from_parsed(&parsed), extraction)
}

fn parse_views_inner(
    source: Arc<SourceText>,
    edition: RustEdition,
    options: CommentOptions,
    callback: Option<&mut CommentCallback<'_>>,
) -> (ParsedFile, FileOutline, CommentExtraction) {
    let (parsed, extraction) = parse_syntax_inner(source, edition, options, callback);
    let outline = FileOutline::from_parsed(&parsed);
    (parsed, outline, extraction)
}

impl CommentIndex {
    fn from_syntax_inner(parsed: &ParsedFile) -> Arc<Self> {
        let (source, root) = parsed.shared_input();
        let mut comments = root
            .syntax()
            .descendants_with_tokens()
            .filter_map(|element| ast::AnyComment::cast(element.into_token()?))
            .filter_map(|token| comment_record(&source, token))
            .collect::<Vec<_>>();
        attach_design_comments(&source, root.syntax(), &mut comments);

        let mut groups: Vec<Range<usize>> = Vec::new();
        let mut owners = BTreeMap::<_, Vec<_>>::new();
        for (position, record) in comments.iter().enumerate() {
            if let Some((location, _)) = record.owner {
                owners.entry(location.key()).or_default().push(position);
            }
            if position > 0 && same_doc_group(&source, &comments[position - 1], record) {
                groups.last_mut().expect("已有前一组").end = position + 1;
            } else {
                groups.push(position..position + 1);
            }
        }
        Arc::new(Self {
            source,
            key: parsed.key(),
            comments,
            groups,
            owners,
        })
    }

    fn from_outline_inner(outline: &FileOutline) -> Arc<Self> {
        Self::from_syntax(&outline.parse_syntax())
    }

    fn comments_inner(&self) -> impl ExactSizeIterator<Item = Comment<'_>> + '_ {
        self.comment_range(0..self.comments.len())
    }

    fn comments_in_inner(
        &self,
        range: SourceSpan,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        Ok(self.comment_range(self.range_indices(range)?))
    }

    fn groups_inner(&self) -> impl ExactSizeIterator<Item = CommentGroup<'_>> + '_ {
        self.groups
            .iter()
            .cloned()
            .map(|range| self.comment_group(range))
    }

    fn for_syntax_inner(
        &self,
        element: &SyntaxElement<'_>,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        let indices = self.owner_indices(self.syntax_location(element)?);
        Ok(indices.iter().map(|&position| Comment {
            index: self,
            position,
        }))
    }

    fn for_outline_inner(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = Comment<'_>> + '_, CommentLookupError> {
        let indices = self.owner_indices(self.outline_location(node)?);
        Ok(indices.iter().map(|&position| Comment {
            index: self,
            position,
        }))
    }

    fn extract_inner(
        self: &Arc<Self>,
        selection: CommentSelection<'_>,
        options: CommentOptions,
        callback: Option<&mut CommentCallback<'_>>,
    ) -> Result<CommentExtraction, CommentLookupError> {
        let (range, owner) = match selection {
            CommentSelection::All => (0..self.comments.len(), None),
            CommentSelection::Range(span) => (self.range_indices(span)?, None),
            CommentSelection::One(comment) => {
                self.check_index(comment.index)?;
                (self.range_indices(comment.span())?, None)
            }
            CommentSelection::Group(group) => {
                self.check_index(group.index)?;
                (group.start..group.end, None)
            }
            CommentSelection::Owner(owner) => {
                self.check_index(owner.index)?;
                // 同一原组的所有记录具有相同文档归属。用已有索引限制扫描区间。
                let matches = self.owner_indices(Some(owner.location));
                let range = match (matches.first(), matches.last()) {
                    (Some(&start), Some(&end)) => start..end + 1,
                    _ => 0..0,
                };
                (range, Some(owner.location))
            }
        };
        Ok(extract_groups(self, range, owner, options, callback))
    }

    fn check_source(&self, key: ParseKey, source: &SourceText) -> Result<(), CommentLookupError> {
        if self.key != key {
            return Err(CommentLookupError::ParseKeyMismatch);
        }
        if !std::ptr::eq(self.source.as_ref(), source) {
            return Err(CommentLookupError::SourceMismatch);
        }
        Ok(())
    }

    fn check_index(&self, index: &Self) -> Result<(), CommentLookupError> {
        self.check_source(index.key, &index.source)
    }

    fn syntax_location(
        &self,
        element: &SyntaxElement<'_>,
    ) -> Result<Option<SyntaxLocation>, CommentLookupError> {
        let parsed = element.parsed();
        self.check_source(parsed.key(), parsed.source())?;
        Ok(element.location())
    }

    fn outline_location(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<Option<SyntaxLocation>, CommentLookupError> {
        let file = node.file();
        self.check_source(file.key(), file.source())?;
        Ok(node.location())
    }

    fn range_indices(&self, span: SourceSpan) -> Result<Range<usize>, CommentLookupError> {
        self.source
            .slice(span)
            .ok_or(CommentLookupError::InvalidRange)?;
        let start = self
            .comments
            .partition_point(|record| record.span.end_byte() <= span.start_byte());
        let end = self.comments.partition_point(|record| {
            if span.start_byte() == span.end_byte() {
                record.span.start_byte() <= span.end_byte()
            } else {
                record.span.start_byte() < span.end_byte()
            }
        });
        Ok(start..end)
    }

    fn comment_range(
        &self,
        range: Range<usize>,
    ) -> impl ExactSizeIterator<Item = Comment<'_>> + '_ {
        range.map(|position| Comment {
            index: self,
            position,
        })
    }

    fn comment_group(&self, range: Range<usize>) -> CommentGroup<'_> {
        CommentGroup {
            index: self,
            start: range.start,
            end: range.end,
        }
    }

    fn owner_indices(&self, location: Option<SyntaxLocation>) -> &[usize] {
        location
            .and_then(|location| self.owners.get(&location.key()))
            .map_or(&[], Vec::as_slice)
    }

    fn owner_handle(&self, entry: (SyntaxLocation, CommentOwnership)) -> CommentOwner<'_> {
        CommentOwner {
            index: self,
            location: entry.0,
            ownership: entry.1,
        }
    }
}

impl<'a> Comment<'a> {
    fn raw_inner(&self) -> &'a str {
        self.index
            .source
            .slice(self.span())
            .expect("已校验的注释范围")
    }

    fn body_inner(&self) -> &'a str {
        self.index
            .source
            .slice(self.body_span())
            .expect("已校验的注释正文范围")
    }

    fn owner_inner(&self) -> Option<CommentOwner<'a>> {
        self.record()
            .owner
            .map(|entry| self.index.owner_handle(entry))
    }

    fn lexical_parent_inner(&self) -> Option<CommentOwner<'a>> {
        self.record().lexical.map(|location| {
            self.index
                .owner_handle((location, CommentOwnership::Lexical))
        })
    }

    fn outline_context_inner<'outline>(
        &self,
        outline: &'outline FileOutline,
    ) -> Result<Option<OutlineNode<'outline>>, CommentLookupError> {
        self.index.check_source(outline.key(), outline.source())?;
        Ok(outline.containing_node(self.span()))
    }
}

impl CommentOwner<'_> {
    fn syntax_inner<'syntax>(
        &self,
        parsed: &'syntax ParsedFile,
    ) -> Result<SyntaxElement<'syntax>, CommentLookupError> {
        self.index.check_source(parsed.key(), parsed.source())?;
        parsed
            .node_at(self.location.span, self.location.depth, self.location.kind)
            .ok_or(CommentLookupError::OwnerUnavailable)
    }

    fn outline_inner<'outline>(
        &self,
        outline: &'outline FileOutline,
    ) -> Result<OutlineNode<'outline>, CommentLookupError> {
        self.index.check_source(outline.key(), outline.source())?;
        outline
            .node_at_location(self.location)
            .ok_or(CommentLookupError::NoOutlineNode)
    }
}

impl<'a> CommentGroup<'a> {
    fn comments_inner(&self) -> impl ExactSizeIterator<Item = Comment<'a>> + 'a {
        self.index.comment_range(self.start..self.end)
    }

    fn owner_inner(&self) -> Option<CommentOwner<'a>> {
        self.index.comments[self.start]
            .owner
            .map(|entry| self.index.owner_handle(entry))
    }

    fn span(&self) -> SourceSpan {
        let start = self.index.comments[self.start].span.start_byte();
        let end = self.index.comments[self.end - 1].span.end_byte();
        self.index
            .source
            .span(start, end)
            .expect("非空分组的两个注释边界")
    }
}

impl CommentExtraction {
    fn records_inner(&self) -> impl ExactSizeIterator<Item = ExtractedComment<'_>> + '_ {
        (0..self.records.len()).map(|position| ExtractedComment {
            extraction: self,
            position,
        })
    }

    fn for_syntax_inner(
        &self,
        element: &SyntaxElement<'_>,
    ) -> Result<impl Iterator<Item = ExtractedComment<'_>> + '_, CommentLookupError> {
        Ok(self.records_for(self.index.syntax_location(element)?))
    }

    fn for_outline_inner(
        &self,
        node: &OutlineNode<'_>,
    ) -> Result<impl Iterator<Item = ExtractedComment<'_>> + '_, CommentLookupError> {
        Ok(self.records_for(self.index.outline_location(node)?))
    }

    fn records_for(
        &self,
        location: Option<SyntaxLocation>,
    ) -> impl Iterator<Item = ExtractedComment<'_>> + '_ {
        location
            .and_then(|location| self.owners.get(&location.key()))
            .into_iter()
            .flatten()
            .map(|&position| ExtractedComment {
                extraction: self,
                position,
            })
    }
}

impl<'a> ExtractedComment<'a> {
    fn comments_inner(&self) -> impl ExactSizeIterator<Item = Comment<'a>> + 'a {
        let index = self.extraction.index.as_ref();
        self.record()
            .comments
            .iter()
            .map(move |&position| Comment { index, position })
    }

    fn owner_inner(&self) -> Option<CommentOwner<'a>> {
        self.record()
            .owner
            .map(|entry| self.extraction.index.owner_handle(entry))
    }
}

fn comment_record(source: &SourceText, comment: ast::AnyComment) -> Option<CommentRecord> {
    let token = comment.syntax();
    let span = source_span(source, token.text_range())?;
    let raw = source.slice(span)?;
    let (shape, style) = (comment.shape().is_line(), comment.doc_kind());
    let kind = match (shape, style) {
        (true, None) => CommentKind::Line,
        (false, None) => CommentKind::Block,
        (true, Some(ast::AttrKind::Outer)) => CommentKind::OuterLineDoc,
        (false, Some(ast::AttrKind::Outer)) => CommentKind::OuterBlockDoc,
        (true, Some(ast::AttrKind::Inner)) => CommentKind::InnerLineDoc,
        (false, Some(ast::AttrKind::Inner)) => CommentKind::InnerBlockDoc,
    };
    let doc_style = style.map(|style| match style {
        ast::AttrKind::Outer => DocStyle::Outer,
        ast::AttrKind::Inner => DocStyle::Inner,
    });
    let lexeme = tokenize(raw, FrontmatterAllowed::No).next();
    let (closed, mut issue) = match lexeme
        .filter(|item| item.len as usize == raw.len())
        .map(|item| item.kind)
    {
        Some(TokenKind::LineComment { doc_style: style }) if shape && style == doc_style => {
            (false, None)
        }
        Some(TokenKind::BlockComment {
            doc_style: style,
            terminated,
        }) if !shape && style == doc_style => (
            terminated,
            (!terminated).then_some(CommentIssue::UnterminatedBlock),
        ),
        _ => (false, Some(CommentIssue::InvalidToken)),
    };
    let start = span.start_byte() + comment.prefix().len() as u32;
    let mut end = span.end_byte();
    if closed {
        end -= 2;
    }
    if shape && raw.ends_with('\r') && source.text().as_bytes().get(end as usize) == Some(&b'\n') {
        end -= 1;
    }
    let body = source.span(start, end)?;
    let body_text = source.slice(body)?;
    let lexical = token
        .parent()
        .and_then(|node| SyntaxLocation::of(source, &node));
    let owner = match doc_style {
        None => lexical.map(|location| (location, CommentOwnership::Lexical)),
        Some(style) => {
            if issue.is_none() && has_bare_carriage_return(body_text) {
                issue = Some(CommentIssue::BareCarriageReturn);
            }
            match doc_owner(token, style).and_then(|node| {
                SyntaxLocation::of(source, &node).ok_or(CommentIssue::UnresolvedDocPlacement)
            }) {
                Ok(location) => Some((location, CommentOwnership::RustDoc)),
                Err(problem) => {
                    issue.get_or_insert(problem);
                    None
                }
            }
        }
    };
    let design = if kind == CommentKind::Line && issue.is_none() {
        design_marker(source, body, body_text)
    } else {
        None
    };
    Some(CommentRecord {
        kind,
        span,
        body,
        issue,
        lexical,
        owner,
        design,
    })
}

fn source_span(source: &SourceText, range: TextRange) -> Option<SourceSpan> {
    source.span(range.start().into(), range.end().into())
}

fn has_bare_carriage_return(text: &str) -> bool {
    let bytes = text.as_bytes();
    bytes
        .iter()
        .enumerate()
        .any(|(index, &value)| value == b'\r' && bytes.get(index + 1) != Some(&b'\n'))
}

fn doc_owner(token: &SyntaxToken, style: DocStyle) -> Result<SyntaxNode, CommentIssue> {
    use SyntaxKind as Kind;
    // 文档包装可出现在词元树或恢复区域，必须另外确认 Rust 中允许的属性角色。
    if token
        .parent_ancestors()
        .any(|node| matches!(node.kind(), Kind::TOKEN_TREE | Kind::ERROR))
    {
        return Err(CommentIssue::UnresolvedDocPlacement);
    }
    let container = token
        .parent()
        .filter(|wrapper| wrapper.kind() == Kind::DOC_COMMENT)
        .and_then(|wrapper| wrapper.parent())
        .ok_or(CommentIssue::InvalidDocPlacement)?;
    if style == DocStyle::Outer {
        if !named_target_exists(&container) {
            return Err(CommentIssue::UnresolvedDocPlacement);
        }
        return outer_doc_position(&container)
            .then_some(container)
            .ok_or(CommentIssue::InvalidDocPlacement);
    }

    match container.kind() {
        Kind::SOURCE_FILE => Ok(container),
        Kind::ITEM_LIST => container
            .parent()
            .filter(|parent| parent.kind() == Kind::MODULE)
            .ok_or(CommentIssue::InvalidDocPlacement),
        Kind::ASSOC_ITEM_LIST => container
            .parent()
            .filter(|parent| matches!(parent.kind(), Kind::TRAIT | Kind::IMPL))
            .ok_or(CommentIssue::InvalidDocPlacement),
        Kind::EXTERN_ITEM_LIST => container
            .parent()
            .filter(|parent| parent.kind() == Kind::EXTERN_BLOCK)
            .ok_or(CommentIssue::InvalidDocPlacement),
        Kind::STMT_LIST => {
            let block = container
                .parent()
                .filter(|node| node.kind() == Kind::BLOCK_EXPR)
                .ok_or(CommentIssue::InvalidDocPlacement)?;
            let parent = block.parent().ok_or(CommentIssue::InvalidDocPlacement)?;
            if parent.kind() == Kind::FN {
                Ok(parent)
            } else if standalone_expression(&block) {
                Ok(block)
            } else {
                Err(CommentIssue::InvalidDocPlacement)
            }
        }
        _ => Err(CommentIssue::InvalidDocPlacement),
    }
}

fn named_target_exists(node: &SyntaxNode) -> bool {
    ast::AnyHasName::cast(node.clone()).is_none_or(|named| {
        named.name().is_some()
            || ast::Const::cast(node.clone()).is_some_and(|item| item.underscore_token().is_some())
    })
}

fn outer_doc_position(node: &SyntaxNode) -> bool {
    use SyntaxKind as Kind;
    let kind = node.kind();
    if ast::Item::can_cast(kind) {
        return match node.parent().map(|parent| parent.kind()) {
            Some(Kind::ASSOC_ITEM_LIST) => ast::AssocItem::can_cast(kind),
            Some(Kind::EXTERN_ITEM_LIST) => ast::ExternItem::can_cast(kind),
            _ => true,
        };
    }
    if ast::Expr::can_cast(kind) {
        return outer_expression_docs(node);
    }
    matches!(
        kind,
        Kind::VARIANT
            | Kind::RECORD_FIELD
            | Kind::RECORD_EXPR_FIELD
            | Kind::TUPLE_FIELD
            | Kind::MATCH_ARM
            | Kind::LET_STMT
            | Kind::TYPE_PARAM
            | Kind::LIFETIME_PARAM
            | Kind::CONST_PARAM
    )
}

fn standalone_expression(node: &SyntaxNode) -> bool {
    use SyntaxKind as Kind;
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        Kind::STMT_LIST => true,
        Kind::EXPR_STMT => parent
            .parent()
            .is_some_and(|node| node.kind() == Kind::STMT_LIST),
        _ => false,
    }
}

fn outer_expression_docs(node: &SyntaxNode) -> bool {
    use SyntaxKind as Kind;
    if matches!(
        node.kind(),
        Kind::BIN_EXPR | Kind::RANGE_EXPR | Kind::CAST_EXPR
    ) {
        return false;
    }
    let Some(parent) = node.parent() else {
        return false;
    };
    match parent.kind() {
        Kind::ARG_LIST | Kind::TUPLE_EXPR => true,
        Kind::ARRAY_EXPR => {
            ast::ArrayExpr::cast(parent).is_some_and(|array| array.semicolon_token().is_none())
        }
        _ => standalone_expression(node),
    }
}

fn same_doc_group(source: &SourceText, previous: &CommentRecord, next: &CommentRecord) -> bool {
    let same_direction = matches!(
        (previous.kind, next.kind),
        (
            CommentKind::OuterLineDoc | CommentKind::OuterBlockDoc,
            CommentKind::OuterLineDoc | CommentKind::OuterBlockDoc
        ) | (
            CommentKind::InnerLineDoc | CommentKind::InnerBlockDoc,
            CommentKind::InnerLineDoc | CommentKind::InnerBlockDoc
        )
    );
    same_direction
        && previous.owner.is_some()
        && previous.owner == next.owner
        && adjacent_gap(source, previous.span.end_byte(), next.span.start_byte())
}

fn adjacent_gap(source: &SourceText, start: u32, end: u32) -> bool {
    source
        .text()
        .get(start as usize..end as usize)
        .is_some_and(|between| {
            let mut breaks = 0;
            between.chars().all(|character| match character {
                '\n' => {
                    breaks += 1;
                    breaks <= 1
                }
                _ => is_whitespace(character),
            })
        })
}

fn horizontal(character: char) -> bool {
    matches!(character, ' ' | '\t')
}

fn design_marker(
    source: &SourceText,
    body: SourceSpan,
    text: &str,
) -> Option<(SourceSpan, SourceSpan)> {
    const MARKER: &str = "@to_design";
    let trimmed = text.trim_start_matches(horizontal);
    let post = trimmed.strip_prefix(MARKER)?;
    if post
        .chars()
        .next()
        .is_some_and(|character| !horizontal(character) && character != ':')
    {
        return None;
    }
    let content = post
        .strip_prefix(':')
        .unwrap_or(post)
        .trim_start_matches(horizontal);
    let marker_start = body.start_byte() + (text.len() - trimmed.len()) as u32;
    let content_start = body.end_byte() - content.len() as u32;
    let marker = source.span(marker_start, marker_start + MARKER.len() as u32)?;
    let part = source.span(
        content_start,
        content_start + content.trim_end_matches(horizontal).len() as u32,
    )?;
    Some((marker, part))
}

fn attach_design_comments(source: &SourceText, root: &SyntaxNode, comments: &mut [CommentRecord]) {
    use SyntaxKind as Kind;
    if !comments.iter().any(|comment| comment.design.is_some()) {
        return;
    }
    for node in root.descendants().filter(|node| {
        matches!(
            node.kind(),
            Kind::FN | Kind::STRUCT | Kind::ENUM | Kind::UNION | Kind::TRAIT | Kind::TYPE_ALIAS
        )
    }) {
        if !outer_doc_position(&node)
            || !named_target_exists(&node)
            || node.ancestors().any(|node| node.kind() == Kind::ERROR)
        {
            continue;
        }
        let mut attributes = Vec::new();
        let mut first_content = None;
        for child in node.children_with_tokens() {
            match child.kind() {
                Kind::WHITESPACE | Kind::COMMENT => {}
                Kind::ATTR | Kind::DOC_COMMENT => {
                    if let Some(attribute) = child.into_node() {
                        attributes.push(attribute);
                    }
                }
                _ => {
                    first_content = match child {
                        ra_ap_syntax::SyntaxElement::Node(node) => node.first_token(),
                        ra_ap_syntax::SyntaxElement::Token(token) => Some(token),
                    };
                    break;
                }
            }
        }
        let Some(first) = first_content else { continue };
        let mut next = u32::from(first.text_range().start());
        let mut cursor = first.prev_token();
        let mut location = None;

        // 只越过本声明的前置属性及已知设计标记。每次检查原文空行和实际词法容器。
        while let Some(token) = cursor {
            if token.kind() == Kind::WHITESPACE {
                cursor = token.prev_token();
                continue;
            }
            let start = u32::from(token.text_range().start());
            let end = u32::from(token.text_range().end());
            if !adjacent_gap(source, end, next) {
                break;
            }
            if attributes
                .last()
                .is_some_and(|attribute| attribute.text_range().end() == token.text_range().end())
            {
                let attribute = attributes.pop().expect("已匹配前置属性范围");
                if ast::Attr::cast(attribute.clone())
                    .is_some_and(|item| item.excl_token().is_some())
                    || token.kind() == Kind::INNER_DOC_COMMENT
                {
                    break;
                }
                next = u32::from(attribute.text_range().start());
                cursor = attribute.first_token().and_then(|token| token.prev_token());
                continue;
            }
            let parent = token.parent();
            if parent.as_ref() != Some(&node) && parent != node.parent() {
                break;
            }
            let Ok(index) =
                comments.binary_search_by_key(&start, |record| record.span.start_byte())
            else {
                break;
            };
            if comments[index].design.is_none() || !stands_alone(source, start) {
                break;
            }
            let owner = *location.get_or_insert_with(|| SyntaxLocation::of(source, &node));
            comments[index].owner =
                owner.map(|location| (location, CommentOwnership::AdjacentDeclaration));
            next = start;
            cursor = token.prev_token();
        }
    }
}

fn stands_alone(source: &SourceText, start: u32) -> bool {
    let prefix = &source.text()[..start as usize];
    let before = match prefix.rsplit_once('\n') {
        Some((_, current_line)) => current_line,
        None => prefix.strip_prefix('\u{feff}').unwrap_or(prefix),
    };
    before.chars().all(is_whitespace)
}

fn extract_groups(
    index: &Arc<CommentIndex>,
    selected: Range<usize>,
    owner: Option<SyntaxLocation>,
    options: CommentOptions,
    mut callback: Option<&mut CommentCallback<'_>>,
) -> CommentExtraction {
    let mut output = CommentExtraction {
        index: Arc::clone(index),
        records: Vec::new(),
        owners: BTreeMap::new(),
        runs: Vec::new(),
        limit: None,
    };
    let mut available_records = options.max_records;
    let mut available_bytes = options.max_output_bytes;
    let first = index
        .groups
        .partition_point(|range| range.end <= selected.start);
    for range in &index.groups[first..] {
        if range.start >= selected.end || selected.is_empty() {
            break;
        }
        let start = range.start.max(selected.start);
        if let Some(owner) = owner {
            if index.comments[start].owner.map(|entry| entry.0) != Some(owner) {
                continue;
            }
        }
        let group = index.comment_group(start..range.end.min(selected.end));
        let span = group.span();
        if output.runs.len() == options.max_groups {
            output.limit = Some(CommentLimit::Groups(span));
            break;
        }
        let Some((run, mut records)) = run_group(group, options.builtins, callback.as_deref_mut())
        else {
            output.limit = Some(CommentLimit::Cancelled(span));
            break;
        };
        let record_count = records.len().saturating_add(run.diagnostics.len());
        if record_count > available_records {
            output.limit = Some(CommentLimit::Records(span));
            break;
        }
        let bytes = output_bytes(&run, &records);
        if bytes > available_bytes {
            output.limit = Some(CommentLimit::Bytes(span));
            break;
        }
        available_records -= record_count;
        available_bytes -= bytes;
        records.sort_by_key(|record| {
            record
                .marker
                .or_else(|| record.parts.first().copied())
                .map(|span| span.start_byte())
        });
        for mut record in records {
            if let Some((location, _)) = record.owner {
                output
                    .owners
                    .entry(location.key())
                    .or_default()
                    .push(output.records.len());
            }
            // 字节预算（byte budget）通过后，才为独立正文分配内存。
            for (part, span) in record.parts.iter().enumerate() {
                if part > 0 {
                    record.text.push('\n');
                }
                record
                    .text
                    .push_str(index.source.slice(*span).expect("已核对提取片段范围"));
            }
            output.records.push(record);
        }
        output.runs.push(run);
    }
    output
}

fn run_group(
    group: CommentGroup<'_>,
    builtins: bool,
    callback: Option<&mut CommentCallback<'_>>,
) -> Option<(CommentRun, Vec<ExtractedRecord>)> {
    let mut run = CommentRun {
        span: group.span(),
        status: CommentStatus::NotRun,
        unclosed_mermaid: None,
        diagnostics: Vec::new(),
    };
    let mut records = Vec::new();
    if let Some((span, issue)) = group
        .comments()
        .find_map(|item| item.issue().map(|issue| (item.span(), issue)))
    {
        run.status = CommentStatus::Skipped { span, issue };
        return Some((run, records));
    }
    if builtins {
        run.unclosed_mermaid = builtin_captures(group, &mut records);
    }
    let Some(callback) = callback else {
        return Some((run, records));
    };
    // 回调（callback）及内置结果在同一组中提交。显式停止或失败不泄漏本组片段。
    match callback(group) {
        Ok(CommentResponse::Stop) => return None,
        Ok(CommentResponse::NotApplicable) => run.status = CommentStatus::NotApplicable,
        Ok(CommentResponse::Applied {
            captures,
            diagnostics,
        }) => match custom_captures(group, captures, &diagnostics) {
            Some(additional) => {
                run.status = if diagnostics.is_empty() {
                    CommentStatus::Passed
                } else {
                    CommentStatus::Violations
                };
                run.diagnostics = diagnostics;
                records.extend(additional);
            }
            None => run.status = CommentStatus::InvalidResponse,
        },
        Err(error) => run.status = CommentStatus::Failed(error),
    }
    if matches!(
        run.status,
        CommentStatus::InvalidResponse | CommentStatus::Failed(_)
    ) {
        records.clear();
        run.unclosed_mermaid = None;
    }
    Some((run, records))
}

fn custom_captures(
    group: CommentGroup<'_>,
    captures: Vec<CommentCapture>,
    diagnostics: &[CommentDiagnostic],
) -> Option<Vec<ExtractedRecord>> {
    for diagnostic in diagnostics {
        member_within(group, diagnostic.span)?;
    }
    let owner = group.index.comments[group.start].owner;
    let mut records = Vec::new();
    for capture in captures {
        if capture.category.is_empty() || capture.parts.is_empty() {
            return None;
        }
        let mut comments = Vec::new();
        let mut previous_end = 0;
        for part in &capture.parts {
            if part.start_byte() < previous_end {
                return None;
            }
            let index = member_within(group, *part)?;
            previous_end = part.end_byte();
            if comments.last() != Some(&index) {
                comments.push(index);
            }
        }
        records.push(ExtractedRecord {
            kind: ExtractedKind::Custom(capture.category),
            marker: None,
            parts: capture.parts,
            comments,
            text: String::new(),
            fields: capture.fields,
            owner,
        });
    }
    Some(records)
}

fn member_within(group: CommentGroup<'_>, span: SourceSpan) -> Option<usize> {
    group.index.source.slice(span)?;
    let items = &group.index.comments[group.start..group.end];
    let index = items
        .partition_point(|item| item.body.start_byte() <= span.start_byte())
        .checked_sub(1)?;
    (span.end_byte() <= items[index].body.end_byte()).then_some(group.start + index)
}

fn output_bytes(run: &CommentRun, records: &[ExtractedRecord]) -> usize {
    const POSITION_BYTES: usize = 24;
    let mut bytes = POSITION_BYTES; // 已提交组的源码范围。
    match &run.status {
        CommentStatus::Skipped { .. } => bytes += POSITION_BYTES,
        CommentStatus::Failed(message) => bytes = bytes.saturating_add(message.len()),
        _ => {}
    }
    if run.unclosed_mermaid.is_some() {
        bytes = bytes.saturating_add(POSITION_BYTES);
    }
    for diagnostic in &run.diagnostics {
        bytes = bytes
            .saturating_add(POSITION_BYTES)
            .saturating_add(diagnostic.message.len());
    }
    for record in records {
        if let ExtractedKind::Custom(category) = &record.kind {
            bytes = bytes.saturating_add(category.len());
        }
        if record.marker.is_some() {
            bytes = bytes.saturating_add(POSITION_BYTES);
        }
        bytes = bytes
            .saturating_add(record.parts.len().saturating_sub(1))
            .saturating_add(record.comments.len().saturating_mul(POSITION_BYTES));
        for part in &record.parts {
            bytes = bytes
                .saturating_add(POSITION_BYTES)
                .saturating_add((part.end_byte() - part.start_byte()) as usize);
        }
        for (name, content) in &record.fields {
            bytes = bytes
                .saturating_add(name.len())
                .saturating_add(content.len());
        }
    }
    bytes
}

fn builtin_captures(
    group: CommentGroup<'_>,
    records: &mut Vec<ExtractedRecord>,
) -> Option<SourceSpan> {
    let record = &group.index.comments[group.start];
    if let Some((marker, part)) = record.design {
        records.push(ExtractedRecord {
            kind: ExtractedKind::Design,
            marker: Some(marker),
            parts: vec![part],
            comments: vec![group.start],
            text: String::new(),
            fields: BTreeMap::new(),
            owner: record
                .owner
                .filter(|entry| entry.1 == CommentOwnership::AdjacentDeclaration),
        });
        return None;
    }
    if !matches!(record.owner, Some((_, CommentOwnership::RustDoc))) {
        return None;
    }
    let source = group.index.source();
    let mut fence: Option<DocFence> = None;
    let mut markdown = DocMarkdown::default();
    for comment in group.comments() {
        let body = comment.body();
        let mut line_start = comment.body_span().start_byte();
        let block = matches!(
            comment.kind(),
            CommentKind::OuterBlockDoc | CommentKind::InnerBlockDoc
        );
        for (line_index, input) in body.split('\n').enumerate() {
            let line = input.strip_suffix('\r').unwrap_or(input);
            let doc_line = doc_line_text(line, block && line_index > 0);
            let start = line_start + (line.len() - doc_line.len()) as u32;
            line_start += input.len() as u32
                + u32::from(line_start + (input.len() as u32) < comment.body_span().end_byte());

            // 任一语言的围栏内只寻找自身关闭标记，避免把示例文字当成新围栏。
            if let Some(open) = &mut fence {
                if is_closing_fence(doc_line, open) {
                    if open.mermaid {
                        records.push(ExtractedRecord {
                            kind: ExtractedKind::Mermaid,
                            marker: Some(open.marker),
                            parts: std::mem::take(&mut open.parts),
                            comments: (open.comment..=comment.position).collect(),
                            text: String::new(),
                            fields: BTreeMap::new(),
                            owner: record.owner,
                        });
                    }
                    fence = None;
                } else if open.mermaid {
                    let skip = doc_line
                        .bytes()
                        .take(open.indent)
                        .take_while(|&byte| byte == b' ')
                        .count() as u32;
                    let end = start + doc_line.len() as u32;
                    let span = source.span(start + skip, end).expect("文档行的原始范围");
                    open.parts.push(span);
                }
            } else if let Some((symbol, indent, width, rest)) =
                direct_fence(doc_line, &mut markdown)
            {
                if symbol == 0x60 && rest.as_bytes().contains(&0x60) {
                    continue;
                }
                let end = start + doc_line.trim_end_matches(horizontal).len() as u32;
                let marker = source
                    .span(start + indent as u32, end)
                    .expect("围栏起始行的原始范围");
                fence = Some(DocFence {
                    symbol,
                    width,
                    indent,
                    mermaid: rest.split_ascii_whitespace().next() == Some("mermaid"),
                    marker,
                    comment: comment.position,
                    parts: Vec::new(),
                });
            }
        }
    }
    fence
        .filter(|fence| fence.mermaid)
        .map(|fence| fence.marker)
}

struct DocList {
    content_indent: usize,
    after_blank: bool,
}

#[derive(Default)]
struct DocMarkdown {
    list: Option<DocList>,
    html: Option<HtmlBlock>,
    paragraph: bool,
}

fn direct_fence<'a>(
    line: &'a str,
    markdown: &mut DocMarkdown,
) -> Option<(u8, usize, usize, &'a str)> {
    let mut indent = 0;
    for byte in line.bytes() {
        match byte {
            b' ' => indent += 1,
            b'\t' => indent += 4 - indent % 4,
            _ => break,
        }
    }
    let text = line.trim_start_matches(horizontal);
    if let Some(block) = markdown.html {
        if block.ends(line) {
            markdown.html = None;
        }
        return None;
    }
    if let Some(item) = &mut markdown.list {
        if text.is_empty() {
            item.after_blank = true;
            return None;
        }
        if indent >= item.content_indent {
            item.after_blank = false;
            return None;
        }
        // 普通未缩进文字可能延续列表段落。围栏、标题或独立段落开始新的文档块。
        if item.after_blank || text.starts_with(['#', '>']) || fence_prefix(line).is_some() {
            markdown.list = None;
        }
    }
    if indent <= 3 {
        if let Some(block) = html_block_start(text, markdown.paragraph) {
            markdown.html = (!block.ends(line)).then_some(block);
            markdown.list = None;
            markdown.paragraph = false;
            return None;
        }
        if let Some(width) = list_content_width(text) {
            markdown.list = Some(DocList {
                content_indent: indent + width,
                after_blank: false,
            });
            markdown.paragraph = false;
            return None;
        }
    }
    let fence = fence_prefix(line);
    markdown.paragraph = fence.is_none() && !text.is_empty() && !text.starts_with(['#', '>']);
    fence
}

#[derive(Clone, Copy)]
enum HtmlBlock {
    Delimiter(&'static str),
    RawTag,
    UntilBlank,
}

impl HtmlBlock {
    fn ends(self, line: &str) -> bool {
        match self {
            Self::Delimiter(end) => line.contains(end),
            Self::UntilBlank => line.trim_matches(horizontal).is_empty(),
            Self::RawTag => ["</pre>", "</script>", "</style>", "</textarea>"]
                .iter()
                .any(|end| {
                    line.as_bytes()
                        .windows(end.len())
                        .any(|window| window.eq_ignore_ascii_case(end.as_bytes()))
                }),
        }
    }
}

fn html_block_start(text: &str, paragraph: bool) -> Option<HtmlBlock> {
    let tag = text.strip_prefix('<')?;
    for (start, end) in [("!--", "-->"), ("?", "?>"), ("![CDATA[", "]]>")] {
        if tag.starts_with(start) {
            return Some(HtmlBlock::Delimiter(end));
        }
    }
    if tag
        .strip_prefix('!')
        .and_then(|body| body.as_bytes().first())
        .is_some_and(u8::is_ascii_alphabetic)
    {
        return Some(HtmlBlock::Delimiter(">"));
    }
    let name_start = tag.strip_prefix('/').unwrap_or(tag);
    if !name_start
        .as_bytes()
        .first()
        .is_some_and(u8::is_ascii_alphabetic)
    {
        return None;
    }
    let name_end = name_start
        .bytes()
        .take_while(|byte| byte.is_ascii_alphanumeric() || *byte == b'-')
        .count();
    let (name, rest) = name_start.split_at(name_end);
    let raw = ["pre", "script", "style", "textarea"]
        .iter()
        .any(|tag| name.eq_ignore_ascii_case(tag));
    if raw && !tag.starts_with('/') && (rest.is_empty() || rest.starts_with([' ', '\t', '>'])) {
        return Some(HtmlBlock::RawTag);
    }
    // 这些 HTML 标签与普通 Markdown 段落分界，空行结束相应的 HTML 块。
    const BLOCK_TAGS: &[&str] = &[
        "address",
        "article",
        "aside",
        "base",
        "basefont",
        "blockquote",
        "body",
        "caption",
        "center",
        "col",
        "colgroup",
        "dd",
        "details",
        "dialog",
        "dir",
        "div",
        "dl",
        "dt",
        "fieldset",
        "figcaption",
        "figure",
        "footer",
        "form",
        "frame",
        "frameset",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "head",
        "header",
        "hr",
        "html",
        "iframe",
        "legend",
        "li",
        "link",
        "main",
        "menu",
        "menuitem",
        "nav",
        "noframes",
        "ol",
        "optgroup",
        "option",
        "p",
        "param",
        "search",
        "section",
        "summary",
        "table",
        "tbody",
        "td",
        "tfoot",
        "th",
        "thead",
        "title",
        "tr",
        "track",
        "ul",
    ];
    if !(rest.is_empty() || rest.starts_with([' ', '\t', '>']) || rest.starts_with("/>")) {
        return None;
    }
    if BLOCK_TAGS.iter().any(|tag| name.eq_ignore_ascii_case(tag))
        || (!paragraph && !raw && standalone_html_tag(rest))
    {
        return Some(HtmlBlock::UntilBlank);
    }
    None
}

fn standalone_html_tag(rest: &str) -> bool {
    let mut quote = None;
    for (index, byte) in rest.bytes().enumerate() {
        if let Some(open) = quote {
            if open == byte {
                quote = None;
            }
            continue;
        }
        match byte {
            b'\'' | b'"' => quote = Some(byte),
            b'>' => return rest[index + 1..].trim_matches(horizontal).is_empty(),
            b'<' => return false,
            _ => {}
        }
    }
    false
}

fn list_content_width(text: &str) -> Option<usize> {
    let bytes = text.as_bytes();
    let marker = match *bytes.first()? {
        symbol @ (b'+' | b'-' | b'*') => {
            if symbol != b'+'
                && bytes
                    .iter()
                    .filter(|&&byte| !matches!(byte, b' ' | b'\t'))
                    .count()
                    >= 3
                && bytes
                    .iter()
                    .all(|&byte| byte == symbol || matches!(byte, b' ' | b'\t'))
            {
                return None;
            }
            1
        }
        b'0'..=b'9' => {
            let digits = bytes
                .iter()
                .take_while(|digit| digit.is_ascii_digit())
                .count();
            if digits > 9 || !matches!(bytes.get(digits), Some(b'.' | b')')) {
                return None;
            }
            digits + 1
        }
        _ => return None,
    };
    let rest = &text[marker..];
    let space = rest.len() - rest.trim_start_matches(horizontal).len();
    if space == 0 && !rest.is_empty() {
        return None;
    }
    let padding = if (1..=4).contains(&space) { space } else { 1 };
    Some(marker + padding)
}

fn doc_line_text(line: &str, block_continuation: bool) -> &str {
    if block_continuation {
        if let Some(rest) = line.trim_start_matches(horizontal).strip_prefix('*') {
            return strip_first_horizontal(rest);
        }
        return line;
    }
    strip_first_horizontal(line)
}

fn strip_first_horizontal(text: &str) -> &str {
    match text.as_bytes().first() {
        Some(b' ' | b'\t') => &text[1..],
        _ => text,
    }
}

struct DocFence {
    symbol: u8,
    width: usize,
    indent: usize,
    mermaid: bool,
    marker: SourceSpan,
    comment: usize,
    parts: Vec<SourceSpan>,
}

fn fence_prefix(line: &str) -> Option<(u8, usize, usize, &str)> {
    let bytes = line.as_bytes();
    let indent = bytes.iter().take_while(|&&byte| byte == b' ').count();
    let symbol = *bytes.get(indent)?;
    if indent > 3 || !matches!(symbol, b'~' | 0x60) {
        return None;
    }
    let width = bytes[indent..]
        .iter()
        .take_while(|&&byte| byte == symbol)
        .count();
    (width >= 3).then(|| (symbol, indent, width, &line[indent + width..]))
}

fn is_closing_fence(line: &str, open: &DocFence) -> bool {
    fence_prefix(line).is_some_and(|(symbol, _, width, rest)| {
        symbol == open.symbol && width >= open.width && rest.trim_matches(horizontal).is_empty()
    })
}
