use crate::module_tree::{BuildContext, ModuleActivity, ModuleResolution};
use crate::outline::OutlineName;
use pi_result::{ErrorKind, Report, Stage};
use sha2::{Digest, Sha256};
use std::cmp::Ordering;
use std::collections::BTreeSet;

// 构建先核对模块实例和已发布文件，再组装并校验可传输的关系。
// 位置按文件分组。重叠区间的最大结束位置用于从一个字节反查。
// 差异仅借用两端。源码证据仍进入重放记录，语义变化从同一次比较中选取。
// 构建及查询见 test_same_file_has_distinct_module_instances_and_partial_coverage。
// 比较及重放见 test_symbol_patch_size_and_integrity。
impl SymbolIndex {
    fn validate_data_inner(data: &SymbolData, limits: SymbolLimits) -> Result<(), SymbolError> {
        check_symbol_data(data, &mut SymbolBudget::new(limits)).map(|_| ())
    }

    fn build_inner(
        trees: &[&ModuleTree<'_>],
        facts: SymbolFacts<'_>,
        limits: SymbolLimits,
    ) -> pi_result::Result<Self> {
        build_index(trees, facts, limits).map_err(symbol_error)
    }

    fn from_data_inner(data: SymbolData, limits: SymbolLimits) -> Result<Self, SymbolError> {
        let mut budget = SymbolBudget::new(limits);
        let files = check_symbol_data(&data, &mut budget)?;
        let mut names: Vec<_> = (0..data.symbols.len()).collect();
        names.sort_unstable_by_key(|&i| (&data.symbols[i].name, data.symbols[i].id));
        let mut outgoing: Vec<_> = data
            .references
            .iter()
            .enumerate()
            .filter_map(|(i, record)| record.owner.map(|_| i))
            .collect();
        outgoing.sort_unstable_by_key(|&i| (data.references[i].owner, i));
        let positions = build_positions(&data);
        Ok(Self {
            data,
            files,
            names,
            positions,
            outgoing,
        })
    }

    fn records_inner(&self) -> impl Iterator<Item = SymbolRecord<'_>> + '_ {
        self.data
            .modules
            .iter()
            .map(SymbolRecord::Module)
            .chain(
                (0..self.data.symbols.len())
                    .map(|entry| SymbolRecord::Symbol(Symbol { index: self, entry })),
            )
            .chain(self.data.references.iter().map(SymbolRecord::Reference))
            .chain(
                self.data
                    .implementations
                    .iter()
                    .map(SymbolRecord::Implementation),
            )
    }

    fn module_inner(&self, id: u64) -> Option<&SymbolModule> {
        module_of(&self.data, id)
    }

    fn symbol_inner(&self, id: u64) -> Option<Symbol<'_>> {
        let entry = symbol_index_of(&self.data, id)?;
        Some(Symbol { index: self, entry })
    }

    fn find_inner<'a>(&'a self, query: SymbolQuery<'a>) -> impl Iterator<Item = Symbol<'a>> + 'a {
        let start = self
            .names
            .partition_point(|&i| self.data.symbols[i].name.as_str() < query.name);
        self.names[start..]
            .iter()
            .copied()
            .take_while(move |&i| self.data.symbols[i].name == query.name)
            .filter(move |&i| {
                let entry = &self.data.symbols[i];
                query.kind.is_none_or(|kind| kind == entry.kind)
                    && ((query.crate_instance_id.is_none() && query.module_path.is_none())
                        || entry
                            .declarations
                            .iter()
                            .chain(&entry.definitions)
                            .any(|site| {
                                self.module_inner(site.module).is_some_and(|module| {
                                    query
                                        .crate_instance_id
                                        .is_none_or(|id| id == module.crate_instance_id)
                                        && query.module_path.is_none_or(|path| {
                                            module
                                                .module_path
                                                .iter()
                                                .map(String::as_str)
                                                .eq(path.iter().copied())
                                        })
                                })
                            }))
            })
            .map(move |entry| Symbol { index: self, entry })
    }

    fn at_inner(
        &self,
        file: FileVersion,
        byte: u32,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        if !self
            .check_range(file, &(byte..byte), None)
            .map_err(symbol_error)?
        {
            return Ok(Vec::new());
        }
        let positions = self.file_positions(file.file_id);
        let start = positions.partition_point(|entry| entry.max_end <= byte);
        let end = positions.partition_point(|entry| entry.location.start <= byte);
        Ok(positions[start..end]
            .iter()
            .filter(|entry| byte < entry.location.end)
            .filter_map(|entry| self.occurrence(entry))
            .collect())
    }

    fn in_range_inner(
        &self,
        file: FileVersion,
        range: Range<u32>,
        edition: Option<RustEdition>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        if !self
            .check_range(file, &range, edition)
            .map_err(symbol_error)?
        {
            return Ok(Vec::new());
        }
        let positions = self.file_positions(file.file_id);
        let start = positions.partition_point(|entry| entry.location.start < range.start);
        let end = positions.partition_point(|entry| entry.location.start < range.end);
        Ok(positions[start..end]
            .iter()
            .filter(|entry| {
                entry.location.end <= range.end
                    && edition.is_none_or(|edition| {
                        self.module_inner(entry.location.module)
                            .is_some_and(|module| module.edition == edition)
                    })
            })
            .filter_map(|entry| self.occurrence(entry))
            .collect())
    }

    fn in_outline_inner(
        &self,
        node: &OutlineNode<'_>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        let name = match node.name() {
            OutlineName::Named { span, .. } => Some(span),
            _ => None,
        };
        let outline = node.file();
        let key = outline.key();
        if !self.verify_source_inner(key.version, key.edition, outline.source().text())? {
            return Ok(Vec::new());
        }
        let Some((selected, item)) = node.signature_span().or(name).zip(node.span()) else {
            return Ok(Vec::new());
        };
        self.in_outline_range_inner(
            key.version,
            key.edition,
            selected.start_byte()..selected.end_byte(),
            item.start_byte()..item.end_byte(),
            name.map(|name| name.start_byte()..name.end_byte()),
        )
    }

    fn in_outline_range_inner(
        &self,
        file: FileVersion,
        edition: RustEdition,
        signature: Range<u32>,
        item: Range<u32>,
        name: Option<Range<u32>>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        let mut result = self.in_range_inner(file, signature.clone(), Some(edition))?;
        if let Some(name) = name {
            // 提供者可给出整项定义。大纲从名称联到该定义，仍只展示名称的位置。
            // 参见 test_outline_projects_whole_item_to_its_name。
            for mut hit in self.at_inner(file, name.start)? {
                let site = hit.location;
                if matches!(
                    hit.kind,
                    SymbolOccurrenceKind::Declaration | SymbolOccurrenceKind::Definition
                ) && site.start <= name.start
                    && site.end >= name.end
                    && item.start <= site.start
                    && site.end <= item.end
                    && (site.start < signature.start || site.end > signature.end)
                    && self
                        .module_inner(site.module)
                        .is_some_and(|module| module.edition == edition)
                {
                    hit.location.start = name.start;
                    hit.location.end = name.end;
                    result.push(hit);
                }
            }
        }
        Ok(result)
    }

    fn in_syntax_inner(
        &self,
        node: &SyntaxElement<'_>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        let parsed = node.parsed();
        self.in_view(parsed.source(), parsed.key().edition, node.span())
    }

    fn in_view(
        &self,
        source: &SourceText,
        edition: RustEdition,
        span: Option<crate::source::SourceSpan>,
    ) -> pi_result::Result<Vec<SymbolOccurrence<'_>>> {
        let file = source.version();
        if !self.verify_source_inner(file, edition, source.text())? {
            return Ok(Vec::new());
        }
        match span {
            Some(span) => {
                self.in_range_inner(file, span.start_byte()..span.end_byte(), Some(edition))
            }
            None => Ok(Vec::new()),
        }
    }

    fn compare_inner<'a>(&'a self, after: &'a Self) -> pi_result::Result<SymbolDiff<'a>> {
        if self.scope() != after.scope()
            || (self.snapshot() == after.snapshot() && self.data != after.data)
        {
            return Err(symbol_error(SymbolError::Snapshot));
        }
        let mut old = self.records_inner().peekable();
        let mut new = after.records_inner().peekable();
        let mut changes = Vec::new();
        loop {
            let change = match (old.peek().copied(), new.peek().copied()) {
                (None, None) => break,
                (Some(a), Some(b)) => match a.key().cmp(&b.key()) {
                    Ordering::Less => SymbolChange {
                        before: old.next(),
                        after: None,
                    },
                    Ordering::Greater => SymbolChange {
                        before: None,
                        after: new.next(),
                    },
                    Ordering::Equal => {
                        let before = old.next();
                        let after = new.next();
                        if a.same_record(b) {
                            continue;
                        }
                        SymbolChange { before, after }
                    }
                },
                (Some(_), None) => SymbolChange {
                    before: old.next(),
                    after: None,
                },
                (None, Some(_)) => SymbolChange {
                    before: None,
                    after: new.next(),
                },
            };
            changes.push(change);
        }
        Ok(SymbolDiff {
            before: self,
            after,
            changes,
        })
    }

    fn verify_source_inner(
        &self,
        file: FileVersion,
        edition: RustEdition,
        text: &str,
    ) -> pi_result::Result<bool> {
        let Some(members) = self.files.get(&file.file_id) else {
            return Ok(false);
        };
        let first = &self.data.modules[members[0]];
        if !self
            .check_range(file, &(0..first.source_len), Some(edition))
            .map_err(symbol_error)?
        {
            return Ok(false);
        }
        if text.len() != first.source_len as usize || source_digest(text) != first.source_digest {
            return Err(symbol_error(SymbolError::Source(file)));
        }
        self.check_character_boundaries(file, text)
            .map_err(symbol_error)?;
        Ok(true)
    }

    fn check_character_boundaries(&self, file: FileVersion, text: &str) -> Result<(), SymbolError> {
        for entry in self.file_positions(file.file_id) {
            let site = entry.location;
            if text.get(site.start as usize..site.end as usize).is_none() {
                return Err(SymbolError::Location(site));
            }
        }
        for &module in &self.files[&file.file_id] {
            let module = &self.data.modules[module];
            if text
                .get(module.range.start as usize..module.range.end as usize)
                .is_none()
            {
                return Err(SymbolError::Module(module.id));
            }
        }
        Ok(())
    }

    fn check_range(
        &self,
        file: FileVersion,
        range: &Range<u32>,
        edition: Option<RustEdition>,
    ) -> Result<bool, SymbolError> {
        let Some(members) = self.files.get(&file.file_id) else {
            return Ok(false);
        };
        let source = &self.data.modules[members[0]];
        if source.file != file {
            return Err(SymbolError::Source(file));
        }
        if range.start > range.end || range.end > source.source_len {
            return Err(SymbolError::Range(file));
        }
        if let Some(edition) = edition {
            if !members
                .iter()
                .any(|&i| self.data.modules[i].edition == edition)
            {
                return Err(SymbolError::Source(file));
            }
        }
        Ok(true)
    }

    fn file_positions(&self, file: u64) -> &[SymbolPosition] {
        let start = self.positions.partition_point(|entry| entry.file_id < file);
        let end = self
            .positions
            .partition_point(|entry| entry.file_id <= file);
        &self.positions[start..end]
    }

    fn occurrence(&self, entry: &SymbolPosition) -> Option<SymbolOccurrence<'_>> {
        Some(SymbolOccurrence {
            symbol: Symbol {
                index: self,
                entry: entry.symbol,
            },
            location: entry.location,
            kind: entry.kind?,
        })
    }
}

impl<'a> Symbol<'a> {
    fn references_inner(self) -> &'a [SymbolReference] {
        let entries = &self.index.data.references;
        let id = self.id();
        let start = entries.partition_point(|edge| edge.target < id);
        let end = entries.partition_point(|edge| edge.target <= id);
        &entries[start..end]
    }

    fn outgoing_inner(self) -> impl Iterator<Item = &'a SymbolReference> + 'a {
        let entries = &self.index.data.references;
        let id = Some(self.id());
        let outgoing = &self.index.outgoing;
        let start = outgoing.partition_point(|&i| entries[i].owner < id);
        let end = outgoing.partition_point(|&i| entries[i].owner <= id);
        outgoing[start..end].iter().map(move |&i| &entries[i])
    }

    fn implementations_inner(self) -> &'a [TraitImplementation] {
        let entries = &self.index.data.implementations;
        let id = self.id();
        let start = entries.partition_point(|edge| edge.trait_symbol < id);
        let end = entries.partition_point(|edge| edge.trait_symbol <= id);
        &entries[start..end]
    }
}

impl<'a> SymbolDiff<'a> {
    fn is_empty_inner(&self) -> bool {
        self.before.is_complete() == self.after.is_complete()
            && self.changes_inner().next().is_none()
    }

    fn changes_inner(&self) -> impl Iterator<Item = SymbolChange<'a>> + '_ {
        self.changes
            .iter()
            .copied()
            .filter(|change| change.is_semantic_inner())
    }
}

impl SymbolRecord<'_> {
    fn key_inner(self) -> SymbolRecordKey {
        match self {
            Self::Module(record) => SymbolRecordKey::Module(record.id),
            Self::Symbol(record) => SymbolRecordKey::Symbol(record.id()),
            Self::Reference(record) => SymbolRecordKey::Reference(*record),
            Self::Implementation(record) => SymbolRecordKey::Implementation(*record),
        }
    }

    fn same_record(self, other: Self) -> bool {
        match (self, other) {
            (Self::Module(a), Self::Module(b)) => a == b,
            (Self::Symbol(a), Self::Symbol(b)) => a.record() == b.record(),
            // 两种关系的键使用全部字段。
            _ => self.key_inner() == other.key_inner(),
        }
    }
}

impl SymbolChange<'_> {
    fn is_semantic_inner(self) -> bool {
        match (self.before, self.after) {
            (Some(SymbolRecord::Module(a)), Some(SymbolRecord::Module(b))) => {
                a.crate_instance_id != b.crate_instance_id
                    || a.module_path != b.module_path
                    || a.path != b.path
                    || a.file.file_id != b.file.file_id
                    || a.edition != b.edition
                    || a.build_digest != b.build_digest
                    || a.complete != b.complete
            }
            _ => true,
        }
    }
}

fn build_index(
    trees: &[&ModuleTree<'_>],
    facts: SymbolFacts<'_>,
    limits: SymbolLimits,
) -> Result<SymbolIndex, SymbolError> {
    let mut budget = SymbolBudget::new(limits);
    if trees.len() > limits.entries as usize {
        return Err(SymbolError::Limit);
    }
    for count in [
        facts.modules.len(),
        facts.symbols.len(),
        facts.references.len(),
        facts.implementations.len(),
    ] {
        budget.entries(count)?;
    }
    let mut contexts = BTreeMap::new();
    let mut trees_for_file: BTreeMap<u64, Vec<u64>> = facts
        .modules
        .iter()
        .filter_map(|fact| fact.module.definition())
        .map(|definition| (definition.outline.source().version().file_id, Vec::new()))
        .collect();
    for tree in trees {
        let context = tree.context();
        if contexts
            .insert(context.crate_instance_id, (*tree, context_digest(context)))
            .is_some()
        {
            return Err(SymbolError::Module(context.crate_instance_id));
        }
        for node in tree.nodes() {
            if let Some(source) = node.content().and_then(|file| file.published) {
                if let Some(candidates) = trees_for_file.get_mut(&source.version().file_id) {
                    if candidates.last() != Some(&context.crate_instance_id) {
                        candidates.push(context.crate_instance_id);
                    }
                }
            }
        }
    }
    let mut covered = BTreeMap::<u64, BTreeSet<usize>>::new();
    let mut sources = BTreeMap::<u64, (&SourceText, [u8; 32])>::new();
    let mut modules = Vec::with_capacity(facts.modules.len());
    for fact in facts.modules {
        let definition = fact
            .module
            .definition()
            .ok_or(SymbolError::Module(fact.id))?;
        let actual = definition.outline.source();
        let file = actual.version();
        if file != fact.source.version()
            || (!std::ptr::eq(actual, fact.source) && actual.text() != fact.source.text())
        {
            return Err(SymbolError::Source(fact.source.version()));
        }
        let (crate_instance_id, instance, build_digest) = trees_for_file[&file.file_id]
            .iter()
            .find_map(|&id| {
                let (tree, digest) = &contexts[&id];
                fact.module
                    .index_in(tree)
                    .map(|instance| (id, instance, *digest))
            })
            .ok_or(SymbolError::Module(fact.id))?;
        if fact.module.activity() != ModuleActivity::Active
            || !covered
                .entry(crate_instance_id)
                .or_default()
                .insert(instance)
        {
            return Err(SymbolError::Module(fact.id));
        }
        let source_len = u32::try_from(actual.text().len()).map_err(|_| SymbolError::Limit)?;
        let previously_checked = sources
            .entry(file.file_id)
            .or_insert_with(|| (actual, source_digest(actual.text())));
        if previously_checked.0.version() != file
            || (!std::ptr::eq(previously_checked.0, actual)
                && previously_checked.0.text() != actual.text())
        {
            return Err(SymbolError::Source(file));
        }
        let source_digest = previously_checked.1;
        let module_path = logical_path(fact.id, fact.module, &mut budget)?;
        budget.text(definition.path.relative())?;
        modules.push(SymbolModule {
            id: fact.id,
            crate_instance_id,
            module_path,
            path: definition.path.clone(),
            file,
            edition: definition.outline.key().edition,
            source_len,
            source_digest,
            build_digest,
            range: definition.span.start_byte()..definition.span.end_byte(),
            complete: fact.complete && fact.module.resolution() == ModuleResolution::Resolved,
        });
    }
    modules.sort_unstable_by_key(|module| module.id);
    let complete = facts.complete
        && !contexts.is_empty()
        && modules.iter().all(|module| module.complete)
        && contexts.iter().all(|(id, (tree, _))| {
            tree.context().cfg_complete
                && tree.limit_reached().is_none()
                && tree.nodes().enumerate().all(|(i, node)| {
                    node.activity() == ModuleActivity::Inactive
                        || covered.get(id).is_some_and(|members| members.contains(&i))
                })
        });
    let mut symbols = Vec::with_capacity(facts.symbols.len());
    for symbol in facts.symbols {
        budget.text(symbol.name)?;
        budget.entries(symbol.declarations.len())?;
        budget.entries(symbol.definitions.len())?;
        budget.entries(usize::from(symbol.static_type.is_some()))?;
        symbols.push(IndexedSymbol {
            id: symbol.id,
            name: symbol.name.to_owned(),
            kind: symbol.kind,
            declarations: sorted_locations(symbol.declarations),
            definitions: sorted_locations(symbol.definitions),
            static_type: symbol.static_type,
        });
    }
    symbols.sort_unstable_by_key(|symbol| symbol.id);
    let mut references = facts.references.to_vec();
    references.sort_unstable();
    references.dedup();
    let mut implementations = facts.implementations.to_vec();
    implementations.sort_unstable();
    implementations.dedup();
    let index = SymbolIndex::from_data_inner(
        SymbolData {
            scope: facts.scope,
            snapshot: facts.snapshot,
            complete,
            modules,
            symbols,
            references,
            implementations,
        },
        limits,
    )?;
    for (_, (source, _)) in sources {
        index.check_character_boundaries(source.version(), source.text())?;
    }
    Ok(index)
}

fn logical_path(
    id: u64,
    mut node: ModuleNode<'_>,
    budget: &mut SymbolBudget,
) -> Result<Vec<String>, SymbolError> {
    let mut path = Vec::new();
    while let Some(parent) = node.parent() {
        let name = node.name().ok_or(SymbolError::Module(id))?;
        budget.entries(1)?;
        budget.text(name)?;
        path.push(name.to_owned());
        node = parent;
    }
    path.reverse();
    Ok(path)
}

fn sorted_locations(input: &[SymbolLocation]) -> Vec<SymbolLocation> {
    let mut result = input.to_vec();
    result.sort_unstable();
    result.dedup();
    result
}

fn check_symbol_data(
    data: &SymbolData,
    budget: &mut SymbolBudget,
) -> Result<BTreeMap<u64, Vec<usize>>, SymbolError> {
    for count in [
        data.modules.len(),
        data.symbols.len(),
        data.references.len(),
        data.implementations.len(),
    ] {
        budget.entries(count)?;
    }
    let mut files = BTreeMap::<u64, Vec<usize>>::new();
    let mut paths = BTreeMap::new();
    let mut builds = BTreeMap::new();
    for (i, module) in data.modules.iter().enumerate() {
        if (i > 0 && data.modules[i - 1].id >= module.id)
            || module.path.relative().is_empty()
            || module.range.start > module.range.end
            || module.range.end > module.source_len
            || (data.complete && !module.complete)
        {
            return Err(SymbolError::Module(module.id));
        }
        budget.text(module.path.relative())?;
        for segment in &module.module_path {
            if segment.is_empty() || segment.contains('\0') {
                return Err(SymbolError::Module(module.id));
            }
            budget.entries(1)?;
            budget.text(segment)?;
        }
        let build = (module.edition, module.build_digest);
        if *builds.entry(module.crate_instance_id).or_insert(build) != build {
            return Err(SymbolError::Module(module.id));
        }
        let path = (module.path.root_id(), module.path.relative());
        let entries = files.entry(module.file.file_id).or_default();
        if *paths.entry(path).or_insert(module.file.file_id) != module.file.file_id
            || entries
                .first()
                .is_some_and(|&i| !same_file(&data.modules[i], module))
        {
            return Err(SymbolError::Source(module.file));
        }
        entries.push(i);
    }
    for (i, symbol) in data.symbols.iter().enumerate() {
        if (i > 0 && data.symbols[i - 1].id >= symbol.id)
            || symbol.name.is_empty()
            || symbol.name.contains('\0')
            || (symbol.static_type.is_some() && symbol.kind != SymbolKind::Static)
        {
            return Err(SymbolError::Symbol(symbol.id));
        }
        budget.text(&symbol.name)?;
        for ranges in [&symbol.declarations, &symbol.definitions] {
            budget.entries(ranges.len())?;
            if ranges.windows(2).any(|pair| pair[0] >= pair[1]) {
                return Err(SymbolError::Symbol(symbol.id));
            }
            for &site in ranges {
                check_location(data, site)?;
            }
        }
        if let Some(site) = symbol.static_type {
            budget.entries(1)?;
            check_location(data, site)?;
            if !symbol
                .declarations
                .iter()
                .chain(&symbol.definitions)
                .any(|origin| origin.module == site.module)
            {
                return Err(SymbolError::Symbol(symbol.id));
            }
        }
    }
    for (i, edge) in data.references.iter().enumerate() {
        check_location(data, edge.location)?;
        let target =
            symbol_index_of(data, edge.target).ok_or(SymbolError::Relation(edge.target))?;
        let owner = edge
            .owner
            .map(|id| symbol_index_of(data, id).ok_or(SymbolError::Relation(id)))
            .transpose()?;
        if (i > 0 && data.references[i - 1] >= *edge)
            || (matches!(
                edge.kind,
                SymbolReferenceKind::Type | SymbolReferenceKind::StaticType
            ) && !matches!(
                data.symbols[target].kind,
                SymbolKind::Type | SymbolKind::Trait
            ))
            || (edge.kind == SymbolReferenceKind::StaticType
                && !owner
                    .and_then(|i| data.symbols[i].static_type)
                    .is_some_and(|site| {
                        site.module == edge.location.module
                            && site.start <= edge.location.start
                            && edge.location.end <= site.end
                    }))
        {
            return Err(SymbolError::Relation(edge.target));
        }
    }
    for (i, edge) in data.implementations.iter().enumerate() {
        check_location(data, edge.location)?;
        if (i > 0 && data.implementations[i - 1] >= *edge)
            || symbol_index_of(data, edge.trait_symbol)
                .is_none_or(|i| data.symbols[i].kind != SymbolKind::Trait)
            || edge.self_type.is_some_and(|id| {
                symbol_index_of(data, id).is_none_or(|i| data.symbols[i].kind != SymbolKind::Type)
            })
        {
            return Err(SymbolError::Relation(edge.trait_symbol));
        }
    }
    Ok(files)
}

fn same_file(a: &SymbolModule, b: &SymbolModule) -> bool {
    a.file == b.file
        && a.path == b.path
        && a.source_len == b.source_len
        && a.source_digest == b.source_digest
}

fn check_location(data: &SymbolData, site: SymbolLocation) -> Result<(), SymbolError> {
    let module = module_of(data, site.module).ok_or(SymbolError::Location(site))?;
    if module.range.start > site.start || site.start >= site.end || site.end > module.range.end {
        return Err(SymbolError::Location(site));
    }
    Ok(())
}

fn module_of(data: &SymbolData, id: u64) -> Option<&SymbolModule> {
    data.modules
        .binary_search_by_key(&id, |module| module.id)
        .ok()
        .map(|i| &data.modules[i])
}

fn symbol_index_of(data: &SymbolData, id: u64) -> Option<usize> {
    data.symbols
        .binary_search_by_key(&id, |symbol| symbol.id)
        .ok()
}

fn build_positions(data: &SymbolData) -> Vec<SymbolPosition> {
    let mut positions = Vec::new();
    let mut insert = |location: SymbolLocation, symbol, kind| {
        let file_id = module_of(data, location.module)
            .expect("已校验位置的模块")
            .file
            .file_id;
        positions.push(SymbolPosition {
            file_id,
            location,
            symbol,
            kind,
            max_end: 0,
        });
    };
    for (i, symbol) in data.symbols.iter().enumerate() {
        for &site in &symbol.declarations {
            insert(site, i, Some(SymbolOccurrenceKind::Declaration));
        }
        for &site in &symbol.definitions {
            insert(site, i, Some(SymbolOccurrenceKind::Definition));
        }
        if let Some(site) = symbol.static_type {
            insert(site, i, None);
        }
    }
    for edge in &data.references {
        let i = symbol_index_of(data, edge.target).expect("已校验引用的目标");
        insert(
            edge.location,
            i,
            Some(SymbolOccurrenceKind::Reference(edge.kind)),
        );
    }
    for edge in &data.implementations {
        let i = symbol_index_of(data, edge.trait_symbol).expect("已校验被实现的特征");
        insert(edge.location, i, Some(SymbolOccurrenceKind::Implementation));
    }
    positions.sort_unstable_by_key(|entry| {
        (
            entry.file_id,
            entry.location.start,
            entry.location.end,
            entry.location.module,
            entry.symbol,
            entry.kind,
        )
    });
    let mut current_file = None;
    let mut max_end = 0;
    for entry in &mut positions {
        if current_file != Some(entry.file_id) {
            current_file = Some(entry.file_id);
            max_end = 0;
        }
        max_end = max_end.max(entry.location.end);
        entry.max_end = max_end;
    }
    positions
}

struct SymbolBudget {
    entries: usize,
    text_bytes: u64,
}

impl SymbolBudget {
    fn new(limits: SymbolLimits) -> Self {
        Self {
            entries: limits.entries as usize,
            text_bytes: limits.text_bytes,
        }
    }

    fn entries(&mut self, count: usize) -> Result<(), SymbolError> {
        self.entries = self.entries.checked_sub(count).ok_or(SymbolError::Limit)?;
        Ok(())
    }

    fn text(&mut self, text: &str) -> Result<(), SymbolError> {
        self.text_bytes = self
            .text_bytes
            .checked_sub(text.len() as u64)
            .ok_or(SymbolError::Limit)?;
        Ok(())
    }
}

fn source_digest(text: &str) -> [u8; 32] {
    Sha256::digest(text.as_bytes()).into()
}

fn context_digest(context: &BuildContext<'_>) -> [u8; 32] {
    fn feed(hash: &mut Sha256, text: &str) {
        hash.update((text.len() as u64).to_le_bytes());
        hash.update(text.as_bytes());
    }
    let mut hash = Sha256::new();
    hash.update(b"pi-rust-outline/build-context");
    hash.update(context.crate_instance_id.to_le_bytes());
    hash.update(context.root.root_id().to_le_bytes());
    feed(&mut hash, context.root.relative());
    hash.update([context.edition as u8, u8::from(context.cfg_complete)]);
    for text in [
        context.target_triple,
        context.compilation_mode,
        context.cfg_source,
    ] {
        feed(&mut hash, text);
    }
    let mut cfg: Vec<_> = context
        .cfg
        .iter()
        .map(|item| (item.name, item.value, item.enabled))
        .collect();
    cfg.sort_unstable();
    hash.update((cfg.len() as u64).to_le_bytes());
    for (name, value, enabled) in cfg {
        feed(&mut hash, name);
        hash.update([u8::from(value.is_some()), u8::from(enabled)]);
        if let Some(value) = value {
            feed(&mut hash, value);
        }
    }
    let mut mappings: Vec<_> = context
        .path_mappings
        .iter()
        .map(|item| {
            (
                item.base.root_id(),
                item.base.relative(),
                item.requested,
                item.path.root_id(),
                item.path.relative(),
            )
        })
        .collect();
    mappings.sort_unstable();
    hash.update((mappings.len() as u64).to_le_bytes());
    for (base_id, base, requested, path_id, path) in mappings {
        hash.update(base_id.to_le_bytes());
        hash.update(path_id.to_le_bytes());
        for text in [base, requested, path] {
            feed(&mut hash, text);
        }
    }
    hash.finalize().into()
}

fn symbol_error(error: SymbolError) -> pi_result::Error {
    let kind = match error {
        SymbolError::Source(_) | SymbolError::Snapshot => ErrorKind::Conflict,
        SymbolError::Limit => ErrorKind::ResourceExhausted,
        _ => ErrorKind::InvalidInput,
    };
    Report::new(error)
        .attach(Stage("symbol_index"))
        .change_context(kind)
}

impl SymbolError {
    fn fmt_inner(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Module(id) => write!(formatter, "模块实例 {id} 重复、未解析或超出所选范围"),
            Self::Source(file) => write!(
                formatter,
                "文件 {} 版本 {} 的来源证据不匹配",
                file.file_id, file.revision
            ),
            Self::Symbol(id) => write!(formatter, "符号 {id} 的身份或声明资料无效"),
            Self::Relation(id) => write!(formatter, "符号 {id} 的引用、所属或实现关系无效"),
            Self::Location(site) => write!(
                formatter,
                "模块 {} 的区间 {}..{} 无效",
                site.module, site.start, site.end
            ),
            Self::Range(file) => write!(
                formatter,
                "查询位置超出文件 {} 版本 {} 的范围",
                file.file_id, file.revision
            ),
            Self::Snapshot => formatter.write_str("索引范围不同，或同一快照版本的内容冲突"),
            Self::Limit => formatter.write_str("符号索引超出构建限额"),
        }
    }
}
