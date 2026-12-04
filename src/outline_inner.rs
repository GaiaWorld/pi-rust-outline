use ra_ap_syntax::{
    ast::{self, HasAttrs, HasName},
    AstNode, SyntaxNode, TextRange, WalkEvent,
};

fn extract_inner(
    source: &SourceText,
    tree: &SourceFile,
) -> (Vec<OutlineRecord>, Vec<ByteRange>, usize) {
    let mut attributes: Vec<_> = tree
        .attrs()
        // 语法错误恢复（error recovery）可能把孤立外层属性（outer attribute）留在文件根下。
        // 只有内层属性（inner attribute）归属整个文件。
        .filter(|attribute| attribute.kind().is_inner())
        .filter_map(|attribute| ast_range(source, Some(attribute)))
        .collect();
    let file_attribute_end = attributes.len();
    let mut records: Vec<OutlineRecord> = Vec::new();
    let mut parents: Vec<usize> = Vec::new();
    let mut depth = 0;

    // Rowan 按具体语法树（CST）发出进入和离开事件。栈（stack）中保存未离开的大纲条目
    // （outline node）。语法包装节点的深度也参与按需定位（on-demand lookup）。
    for event in tree.syntax().preorder() {
        match event {
            WalkEvent::Enter(node) => {
                if let Some(record) = outline_record(
                    source,
                    &node,
                    parents.last().copied(),
                    depth,
                    &mut attributes,
                ) {
                    parents.push(records.len());
                    records.push(record);
                }
                depth += 1;
            }
            WalkEvent::Leave(_) => {
                depth -= 1;
                let Some(index) = parents.last().copied() else {
                    continue;
                };
                if records[index].syntax_depth != depth {
                    continue;
                }
                parents.pop();
                if matches!(
                    records[index].syntax_kind,
                    SyntaxKind::BLOCK_EXPR | SyntaxKind::ERROR
                ) && records.len() == index + 1
                {
                    // 块作用域（block scope）仅为需要归属的下级保留。无下级的块
                    // 位于两个表的末尾，可以撤去且不改变已交付记录的相对位置。
                    attributes.truncate(records[index].attributes.start);
                    records.pop();
                } else {
                    records[index].subtree_end = records.len();
                }
            }
        }
    }
    (records, attributes, file_attribute_end)
}

fn outline_record(
    source: &SourceText,
    node: &SyntaxNode,
    parent: Option<usize>,
    syntax_depth: usize,
    attributes: &mut Vec<ByteRange>,
) -> Option<OutlineRecord> {
    let syntax_kind = node.kind();
    let mut kind_fields = OutlineKindFields {
        module_form: None,
        use_tree_form: None,
        trait_alias: false,
        path: None,
        alias: None,
        for_span: None,
        trait_span: None,
        self_type_span: None,
    };
    let body = match syntax_kind {
        SyntaxKind::MODULE => {
            let module = ast::Module::cast(node.clone())?;
            let items = module.item_list();
            kind_fields.module_form = Some(if items.is_some() {
                ModuleForm::Inline
            } else if module.semicolon_token().is_some() {
                ModuleForm::OutOfLine
            } else {
                ModuleForm::Incomplete
            });
            ast_range(source, items)
        }
        SyntaxKind::FN => ast_range(source, ast::Fn::cast(node.clone())?.body()),
        SyntaxKind::STRUCT | SyntaxKind::UNION | SyntaxKind::VARIANT => {
            // 花括号字段列表属于主体（body）。元组字段列表保留在原始签名（signature）内。
            ast_range(source, node.children().find_map(ast::RecordFieldList::cast))
        }
        SyntaxKind::ENUM => ast_range(source, ast::Enum::cast(node.clone())?.variant_list()),
        SyntaxKind::TRAIT => {
            let declaration = ast::Trait::cast(node.clone())?;
            kind_fields.trait_alias = declaration.eq_token().is_some();
            ast_range(source, declaration.assoc_item_list())
        }
        SyntaxKind::IMPL => {
            let implementation = ast::Impl::cast(node.clone())?;
            kind_fields.for_span = implementation
                .for_token()
                .and_then(|token| byte_range(source, token.text_range()));
            kind_fields.trait_span = ast_range(source, implementation.trait_());
            kind_fields.self_type_span = ast_range(source, implementation.self_ty());
            ast_range(source, implementation.assoc_item_list())
        }
        SyntaxKind::CONST => ast_range(source, ast::Const::cast(node.clone())?.body()),
        SyntaxKind::STATIC => ast_range(source, ast::Static::cast(node.clone())?.body()),
        SyntaxKind::USE_TREE => {
            let branch = ast::UseTree::cast(node.clone())?;
            let path = branch.path();
            let group = branch.use_tree_list();
            kind_fields.use_tree_form = Some(if group.is_some() {
                UseTreeForm::Group
            } else if branch.star_token().is_some() {
                UseTreeForm::Glob
            } else if path.as_ref().is_some_and(|path| {
                // 残缺的中间路径段也可能有一个可读的末段。逐段确认名称。
                std::iter::once(path.clone())
                    .chain(path.qualifiers())
                    .all(|part| {
                        part.segment()
                            .and_then(|segment| segment.name_ref())
                            .is_some()
                    })
            }) {
                UseTreeForm::Path
            } else {
                UseTreeForm::Incomplete
            });
            // 绝对组导入（grouped import）和通配导入（glob import）的独立前缀
            // :: 是直接词元（token），常规路径内的 :: 则随路径一起保留。
            kind_fields.path = if path.is_some() {
                ast_range(source, path)
            } else {
                branch
                    .coloncolon_token()
                    .and_then(|token| byte_range(source, token.text_range()))
            };
            kind_fields.alias = branch.rename().map(|rename| alias_range(source, rename));
            ast_range(source, group)
        }
        SyntaxKind::EXTERN_CRATE => {
            let declaration = ast::ExternCrate::cast(node.clone())?;
            kind_fields.path = ast_range(source, declaration.name_ref());
            kind_fields.alias = declaration
                .rename()
                .map(|rename| alias_range(source, rename));
            None
        }
        SyntaxKind::EXTERN_BLOCK => ast_range(
            source,
            ast::ExternBlock::cast(node.clone())?.extern_item_list(),
        ),
        SyntaxKind::MACRO_DEF => {
            let mut trees = node.children().filter_map(ast::TokenTree::cast);
            let first = trees.next();
            // 括号开头的第一棵词元树（token tree）是参数。即使缺失下一棵树，
            // 参数仍属于签名（signature）。花括号开头的唯一词元树（token tree）是主体（body）。
            let body = if first
                .as_ref()
                .is_some_and(|tree| tree.l_paren_token().is_some())
            {
                trees.next()
            } else {
                first
            };
            ast_range(source, body)
        }
        SyntaxKind::MACRO_RULES => {
            ast_range(source, ast::MacroRules::cast(node.clone())?.token_tree())
        }
        SyntaxKind::MACRO_CALL => {
            let call = ast::MacroCall::cast(node.clone())?;
            kind_fields.path = ast_range(source, call.path());
            ast_range(source, call.token_tree())
        }
        SyntaxKind::BLOCK_EXPR => {
            // 函数体已有函数条目承接。签名（signature）中的内层块各自作为词法容器（lexical container）。
            if node
                .parent()
                .is_some_and(|parent| parent.kind() == SyntaxKind::FN)
            {
                return None;
            }
            ast_range(source, ast::BlockExpr::cast(node.clone())?.stmt_list())
        }
        SyntaxKind::ERROR => {
            // 固定解析器（parser）把可恢复的花括号块放在以直接左花括号开头的
            // ERROR 节点中。沿用这个边界，不把其中的声明移到外层容器。
            let opening = first_declaration_part(node)?;
            if opening.kind() != SyntaxKind::L_CURLY {
                return None;
            }
            let range = TextRange::new(opening.text_range().start(), node.text_range().end());
            byte_range(source, range)
        }
        SyntaxKind::RECORD_FIELD
        | SyntaxKind::TUPLE_FIELD
        | SyntaxKind::TYPE_ALIAS
        | SyntaxKind::USE => None,
        _ => return None,
    };
    let start_attribute = attributes.len();
    if syntax_kind == SyntaxKind::MACRO_CALL {
        let wrapper = node.parent().filter(|parent| {
            matches!(
                parent.kind(),
                SyntaxKind::MACRO_EXPR | SyntaxKind::MACRO_PAT | SyntaxKind::MACRO_TYPE
            )
        });
        if let Some(wrapper) = wrapper {
            // 表达式、模式或类型中的宏调用（macro call）可由外层语法节点承接显式
            // 属性（attribute）。属性归该调用，定位仍使用 MACRO_CALL 节点的范围。
            attributes.extend(
                wrapper
                    .children()
                    .filter_map(ast::Attr::cast)
                    .filter_map(|attribute| ast_range(source, Some(attribute))),
            );
        }
    }
    if let Some(owner) = ast::AnyHasAttrs::cast(node.clone()) {
        attributes.extend(
            ast::attrs_including_inner(&owner)
                .filter_map(|attribute| ast_range(source, Some(attribute))),
        );
    }
    if let Some(statements) = ast::BlockExpr::cast(node.clone()).and_then(|block| block.stmt_list())
    {
        // 独立块的内层显式属性（attribute）在语句列表下。
        attributes.extend(
            statements
                .attrs()
                .filter(|attribute| attribute.kind().is_inner())
                .filter_map(|attribute| ast_range(source, Some(attribute))),
        );
    }
    if syntax_kind == SyntaxKind::ERROR {
        // 恢复的块由 ERROR 自身承接其内层属性（inner attribute）。
        attributes.extend(
            node.children()
                .filter_map(ast::Attr::cast)
                .filter(|attribute| attribute.kind().is_inner())
                .filter_map(|attribute| ast_range(source, Some(attribute))),
        );
    }
    Some(OutlineRecord {
        parent,
        subtree_end: 0,
        syntax_depth,
        syntax_kind,
        span: byte_range(source, node.text_range()),
        name: declaration_name(source, node, kind_fields.path.as_ref()),
        visibility: ast_range(source, node.children().find_map(ast::Visibility::cast)),
        attributes: start_attribute..attributes.len(),
        signature: signature_range(source, node, body.as_ref()),
        body,
        kind_fields,
    })
}

fn declaration_name(
    source: &SourceText,
    node: &SyntaxNode,
    path: Option<&ByteRange>,
) -> OutlineNameRange {
    if node.kind() == SyntaxKind::EXTERN_CRATE {
        let span = path.filter(|range| !range.is_empty()).cloned();
        return OutlineNameRange {
            missing: span.is_none(),
            span,
        };
    }

    let owner = ast::AnyHasName::cast(node.clone());
    let name = owner.as_ref().and_then(HasName::name);
    let span = ast_range(source, name).filter(|range| !range.is_empty());
    let anonymous = matches!(node.kind(), SyntaxKind::CONST | SyntaxKind::VARIANT)
        && node
            .children_with_tokens()
            .any(|part| part.kind() == SyntaxKind::UNDERSCORE);
    OutlineNameRange {
        missing: owner.is_some() && span.is_none() && !anonymous,
        span,
    }
}

fn alias_range(source: &SourceText, rename: ast::Rename) -> OutlineNameRange {
    let span = ast_range(source, rename.name()).filter(|range| !range.is_empty());
    OutlineNameRange {
        missing: span.is_none() && rename.underscore_token().is_none(),
        span,
    }
}

fn signature_range(
    source: &SourceText,
    node: &SyntaxNode,
    body: Option<&ByteRange>,
) -> Option<ByteRange> {
    let first = first_declaration_part(node)?;
    let start = u32::from(first.text_range().start());
    let end = body.map(|range| range.start).unwrap_or_else(|| {
        node.children_with_tokens()
            .find(|part| part.kind() == SyntaxKind::SEMICOLON)
            .map_or(node.text_range().end(), |token| token.text_range().start())
            .into()
    });
    let text = source.slice(source.span(start, end)?)?;
    let end = start + text.trim_end().len() as u32;
    (start < end).then_some(start..end)
}

fn first_declaration_part(node: &SyntaxNode) -> Option<ra_ap_syntax::SyntaxElement> {
    // 文档注释（doc comment）和显式属性（attribute）都可形成独立的前置节点。
    node.children_with_tokens()
        .find(|part| !part.kind().is_trivia() && !ast::AnyAttr::can_cast(part.kind()))
}

fn ast_range(source: &SourceText, node: Option<impl AstNode>) -> Option<ByteRange> {
    byte_range(source, node?.syntax().text_range())
}

fn byte_range(source: &SourceText, range: TextRange) -> Option<ByteRange> {
    let start = range.start().into();
    let end = range.end().into();
    source.span(start, end).map(|_| start..end)
}

fn node_at_location_inner(
    outline: &FileOutline,
    location: SyntaxLocation,
) -> Option<OutlineNode<'_>> {
    let start = location.span.start_byte();
    let end = location.span.end_byte();
    let first = outline
        .records
        .partition_point(|record| record.span.as_ref().is_some_and(|span| span.start < start));
    for (offset, record) in outline.records[first..].iter().enumerate() {
        let range = record.span.as_ref()?;
        if range.start != start {
            break;
        }
        if range.end == end
            && record.syntax_depth == location.depth
            && record.syntax_kind == location.kind
        {
            return Some(OutlineNode {
                outline,
                index: first + offset,
            });
        }
    }
    None
}

fn containing_node_inner(outline: &FileOutline, span: SourceSpan) -> Option<OutlineNode<'_>> {
    let mut candidate = outline
        .records
        .partition_point(|record| {
            record
                .span
                .as_ref()
                .is_some_and(|range| range.start <= span.start_byte())
        })
        .checked_sub(1);
    while let Some(index) = candidate {
        let record = &outline.records[index];
        if record
            .span
            .as_ref()
            .is_some_and(|range| range.end >= span.end_byte())
        {
            return Some(OutlineNode { outline, index });
        }
        candidate = record.parent;
    }
    None
}

fn outline_location_inner(node: &OutlineNode<'_>) -> Option<SyntaxLocation> {
    let record = node.record();
    Some(SyntaxLocation {
        span: node.span()?,
        depth: record.syntax_depth,
        kind: record.syntax_kind,
    })
}

fn direct_children_inner<'a>(
    outline: &'a FileOutline,
    mut indices: Range<usize>,
) -> impl Iterator<Item = OutlineNode<'a>> + 'a {
    std::iter::from_fn(move || {
        let index = indices.start;
        if index >= indices.end {
            return None;
        }
        // 一条记录到排他终点的区间完整包含它的下级，直接跳到同级下一条。
        indices.start = outline.records[index].subtree_end;
        Some(OutlineNode { outline, index })
    })
}

fn nodes_inner<'a>(
    outline: &'a FileOutline,
    indices: Range<usize>,
) -> impl Iterator<Item = OutlineNode<'a>> + 'a {
    indices.map(move |index| OutlineNode { outline, index })
}

fn attributes_inner<'a>(
    source: &'a SourceText,
    attributes: &'a [ByteRange],
) -> impl Iterator<Item = SourceSpan> + 'a {
    attributes
        .iter()
        .filter_map(move |range| span_inner(source, Some(range)))
}

fn span_inner(source: &SourceText, range: Option<&ByteRange>) -> Option<SourceSpan> {
    let range = range?;
    source.span(range.start, range.end)
}

fn parent_inner(outline: &FileOutline, index: Option<usize>) -> Option<OutlineNode<'_>> {
    index.map(|index| OutlineNode { outline, index })
}

fn kind_inner<'a>(
    source: &'a SourceText,
    syntax_kind: SyntaxKind,
    fields: &OutlineKindFields,
) -> OutlineNodeKind<'a> {
    match syntax_kind {
        SyntaxKind::MODULE => OutlineNodeKind::Module(match fields.module_form {
            Some(ModuleForm::Inline) => ModuleForm::Inline,
            Some(ModuleForm::OutOfLine) => ModuleForm::OutOfLine,
            Some(ModuleForm::Incomplete) | None => ModuleForm::Incomplete,
        }),
        SyntaxKind::FN => OutlineNodeKind::Function,
        SyntaxKind::STRUCT => OutlineNodeKind::Struct,
        SyntaxKind::ENUM => OutlineNodeKind::Enum,
        SyntaxKind::UNION => OutlineNodeKind::Union,
        SyntaxKind::VARIANT => OutlineNodeKind::Variant,
        SyntaxKind::RECORD_FIELD | SyntaxKind::TUPLE_FIELD => OutlineNodeKind::Field,
        SyntaxKind::TRAIT if fields.trait_alias => OutlineNodeKind::TraitAlias,
        SyntaxKind::TRAIT => OutlineNodeKind::Trait,
        SyntaxKind::IMPL => OutlineNodeKind::Impl {
            for_span: span_inner(source, fields.for_span.as_ref()),
            trait_span: span_inner(source, fields.trait_span.as_ref()),
            self_type_span: span_inner(source, fields.self_type_span.as_ref()),
        },
        SyntaxKind::TYPE_ALIAS => OutlineNodeKind::TypeAlias,
        SyntaxKind::CONST => OutlineNodeKind::Const,
        SyntaxKind::STATIC => OutlineNodeKind::Static,
        SyntaxKind::USE => OutlineNodeKind::Use,
        SyntaxKind::USE_TREE => OutlineNodeKind::UseTree {
            form: match fields.use_tree_form {
                Some(UseTreeForm::Path) => UseTreeForm::Path,
                Some(UseTreeForm::Group) => UseTreeForm::Group,
                Some(UseTreeForm::Glob) => UseTreeForm::Glob,
                Some(UseTreeForm::Incomplete) | None => UseTreeForm::Incomplete,
            },
            path_span: span_inner(source, fields.path.as_ref()),
            alias: fields.alias.as_ref().map(|alias| name_inner(source, alias)),
        },
        SyntaxKind::EXTERN_CRATE => OutlineNodeKind::ExternCrate {
            crate_name_span: span_inner(source, fields.path.as_ref()),
            alias: fields.alias.as_ref().map(|alias| name_inner(source, alias)),
        },
        SyntaxKind::EXTERN_BLOCK => OutlineNodeKind::ExternBlock,
        SyntaxKind::MACRO_RULES | SyntaxKind::MACRO_DEF => OutlineNodeKind::MacroDefinition,
        SyntaxKind::MACRO_CALL => OutlineNodeKind::MacroCall {
            path_span: span_inner(source, fields.path.as_ref()),
        },
        SyntaxKind::BLOCK_EXPR | SyntaxKind::ERROR => OutlineNodeKind::Block,
        _ => unreachable!("大纲条目（outline node）只保存提取时识别的语法种类（syntax kind）"),
    }
}

fn name_inner<'a>(source: &'a SourceText, name: &OutlineNameRange) -> OutlineName<'a> {
    if let Some(span) = span_inner(source, name.span.as_ref()) {
        if let Some(text) = source.slice(span) {
            return OutlineName::Named { text, span };
        }
    }
    if name.missing {
        OutlineName::Missing
    } else {
        OutlineName::Unnamed
    }
}

fn link_span_inner(
    (expected, source): (ParseKey, &SourceText),
    (actual, target): (ParseKey, &SourceText),
    span: Option<&ByteRange>,
) -> Result<SourceSpan, OutlineLinkError> {
    if expected != actual {
        return Err(OutlineLinkError::ParseKeyMismatch { expected, actual });
    }
    if !std::ptr::eq(source, target) {
        return Err(OutlineLinkError::SourceMismatch);
    }
    span_inner(source, span.filter(|range| !range.is_empty()))
        .ok_or(OutlineLinkError::NodeUnavailable)
}

fn format_link_error_inner(
    error: &OutlineLinkError,
    formatter: &mut fmt::Formatter<'_>,
) -> fmt::Result {
    match error {
        OutlineLinkError::ParseKeyMismatch { expected, actual } => write!(
            formatter,
            "解析键（parse key）不同，期望 {expected:?}，实际 {actual:?}"
        ),
        OutlineLinkError::SourceMismatch => formatter.write_str(
            "单文件大纲（file outline）与解析结果（parse result）引用不同的源码文本（source text）",
        ),
        OutlineLinkError::NodeUnavailable => {
            formatter.write_str("无法定位对应的语法节点（syntax node）")
        }
    }
}
