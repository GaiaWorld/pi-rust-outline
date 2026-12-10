#![cfg(feature = "json")]

use std::num::NonZeroU32;
use std::sync::Arc;

use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
use pi_rust_outline::module_tree::{BuildContext, ModuleBudget, ModuleSources, ModuleTree};
use pi_rust_outline::outline::{FileOutline, OutlineName, OutlineNodeKind};
use pi_rust_outline::serialization::{
    ArchiveInput, ArchiveKind, ArchiveLimits, ArchiveValue, JsonCodec, Serializer,
};
use pi_rust_outline::source::{FileVersion, SourceText};
use pi_rust_outline::submission::SourceSession;
use pi_rust_outline::symbols::{
    SymbolFact, SymbolFacts, SymbolIndex, SymbolKind, SymbolLimits, SymbolLocation,
    SymbolModuleFact, SymbolOccurrenceKind, SymbolQuery, SymbolReference, SymbolReferenceKind,
    TraitImplementation,
};
use pi_rust_outline::syntax::RustEdition;

const A: &str = "use b::{Draw as Paint, User as Account};\npub static ACTIVE: Account = Account;\n\
pub fn run(user: Account) -> Account { b::make(); user }\npub struct Local;\nimpl Paint for Local {}\n";
const B: &str = "pub struct User;\npub trait Draw {}\npub fn make() {}\npub fn next() {}\n";

fn site(module: u64, text: &str, pattern: &str, name: &str) -> SymbolLocation {
    let start = (text.find(pattern).unwrap() + pattern.find(name).unwrap()) as u32;
    SymbolLocation {
        module,
        start,
        end: start + name.len() as u32,
    }
}

fn build(
    revision: u64,
    a: &str,
    b: &str,
    scope: u64,
    limits: SymbolLimits,
) -> pi_result::Result<SymbolIndex> {
    let roots = [
        VirtualPath::new(0, "a/lib.rs").unwrap(),
        VirtualPath::new(0, "b/lib.rs").unwrap(),
    ];
    let files = roots
        .iter()
        .enumerate()
        .map(|(id, path)| InventoryEntry::File {
            path: path.clone(),
            file_id: id as u64 + 1,
            rust: None,
        });
    let inventory =
        Arc::new(FileInventory::new(files, [VirtualPath::new(0, "").unwrap()]).unwrap());
    let mut session = SourceSession::new(Arc::clone(&inventory), u32::MAX);
    let a_source = session
        .submit(
            FileVersion {
                file_id: 1,
                revision,
            },
            a.as_bytes().to_vec(),
        )
        .unwrap();
    let b_source = session
        .submit(
            FileVersion {
                file_id: 2,
                revision: 1,
            },
            b.as_bytes().to_vec(),
        )
        .unwrap();
    let sources = ModuleSources::capture(&inventory, &session, []).unwrap();
    let tree = |n: usize| {
        let context = BuildContext {
            crate_instance_id: n as u64 + 1,
            root: &roots[n],
            edition: RustEdition::Rust2021,
            target_triple: "test",
            compilation_mode: "library",
            cfg_source: "fixture",
            cfg_complete: true,
            cfg: &[],
            path_mappings: &[],
        };
        ModuleTree::build(
            &sources,
            context,
            ModuleBudget {
                files: 4,
                nodes: NonZeroU32::new(8).unwrap(),
                candidates: 8,
            },
        )
        .unwrap()
    };
    let (a_tree, b_tree) = (tree(0), tree(1));
    let modules = [
        SymbolModuleFact {
            id: 11,
            module: a_tree.root(),
            source: &a_source,
            complete: true,
        },
        SymbolModuleFact {
            id: 22,
            module: b_tree.root(),
            source: &b_source,
            complete: true,
        },
    ];
    let type_span = site(11, a, "ACTIVE: Account", "Account");
    let names = [
        ("User", SymbolKind::Type, site(22, b, "struct User", "User")),
        ("Draw", SymbolKind::Trait, site(22, b, "trait Draw", "Draw")),
        ("make", SymbolKind::Function, site(22, b, "fn make", "make")),
        ("next", SymbolKind::Function, site(22, b, "fn next", "next")),
        ("run", SymbolKind::Function, site(11, a, "fn run", "run")),
        (
            "ACTIVE",
            SymbolKind::Static,
            site(11, a, "static ACTIVE", "ACTIVE"),
        ),
        (
            "Local",
            SymbolKind::Type,
            site(11, a, "struct Local", "Local"),
        ),
    ];
    let mut symbols: Vec<_> = names
        .iter()
        .enumerate()
        .map(|(id, (name, kind, location))| SymbolFact {
            id: id as u64 + 1,
            name,
            kind: *kind,
            declarations: std::slice::from_ref(location),
            definitions: std::slice::from_ref(location),
            static_type: (*kind == SymbolKind::Static).then_some(type_span),
        })
        .collect();
    let extra: Vec<_> = b
        .match_indices("unchanged_")
        .map(|(offset, _)| {
            let name = &b[offset..offset + b[offset..].find('(').unwrap()];
            (
                name,
                SymbolLocation {
                    module: 22,
                    start: offset as u32,
                    end: (offset + name.len()) as u32,
                },
            )
        })
        .collect();
    symbols.extend(
        extra
            .iter()
            .enumerate()
            .map(|(id, (name, location))| SymbolFact {
                id: 100 + id as u64,
                name,
                kind: SymbolKind::Function,
                declarations: std::slice::from_ref(location),
                definitions: std::slice::from_ref(location),
                static_type: None,
            }),
    );
    let call = if a.contains("b::next") {
        "next"
    } else {
        "make"
    };
    let references = [
        SymbolReference {
            target: 2,
            location: site(11, a, "Draw as Paint", "Draw"),
            kind: SymbolReferenceKind::Import,
            owner: None,
        },
        SymbolReference {
            target: 1,
            location: site(11, a, "User as Account", "User"),
            kind: SymbolReferenceKind::Import,
            owner: None,
        },
        SymbolReference {
            target: 1,
            location: site(11, a, "= Account;", "Account"),
            kind: SymbolReferenceKind::Value,
            owner: Some(6),
        },
        SymbolReference {
            target: 2,
            location: site(11, a, "impl Paint for", "Paint"),
            kind: SymbolReferenceKind::Type,
            owner: None,
        },
        SymbolReference {
            target: 7,
            location: site(11, a, "impl Paint for Local", "Local"),
            kind: SymbolReferenceKind::Type,
            owner: None,
        },
        SymbolReference {
            target: 1,
            location: type_span,
            kind: SymbolReferenceKind::StaticType,
            owner: Some(6),
        },
        SymbolReference {
            target: 1,
            location: site(11, a, "user: Account", "Account"),
            kind: SymbolReferenceKind::Type,
            owner: Some(5),
        },
        SymbolReference {
            target: 1,
            location: site(11, a, "-> Account", "Account"),
            kind: SymbolReferenceKind::Type,
            owner: Some(5),
        },
        SymbolReference {
            target: if call == "next" { 4 } else { 3 },
            location: site(11, a, &format!("b::{call}"), call),
            kind: SymbolReferenceKind::Call,
            owner: Some(5),
        },
    ];
    let implementations = [TraitImplementation {
        trait_symbol: 2,
        location: site(11, a, "impl Paint for Local", "impl Paint for Local"),
        self_type: Some(7),
    }];
    SymbolIndex::build(
        &[&b_tree, &a_tree],
        SymbolFacts {
            scope,
            snapshot: revision,
            complete: true,
            modules: &modules,
            symbols: &symbols,
            references: &references,
            implementations: &implementations,
        },
        limits,
    )
}

fn archive_codec() -> Serializer<JsonCodec> {
    Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default())
}

fn outline(revision: u64, text: &str) -> FileOutline {
    FileOutline::parse(
        Arc::new(
            SourceText::from_bytes(
                FileVersion {
                    file_id: 1,
                    revision,
                },
                text.as_bytes().to_vec(),
                u32::MAX,
            )
            .unwrap(),
        ),
        RustEdition::Rust2021,
    )
}

/// 从大纲签名、语法树及索引关系读取两库的同一符号。
#[test]
fn test_workspace_queries_keep_only_signatures_in_outline() {
    let index = build(1, A, B, 42, SymbolLimits::default()).unwrap();
    let outline = outline(1, A);
    let file = outline.source().version();
    let run = outline
        .nodes()
        .find(|node| matches!(node.name(), OutlineName::Named { text: "run", .. }))
        .unwrap();
    let syntax = outline.parse_syntax();
    let function = run.syntax(&syntax).unwrap();
    assert!(index.is_complete());
    let user = index
        .find(SymbolQuery {
            kind: Some(SymbolKind::Type),
            ..SymbolQuery::named("User")
        })
        .next()
        .unwrap();
    assert_eq!(user.id(), 1);
    assert_eq!(
        index
            .module(user.definitions()[0].module)
            .unwrap()
            .path
            .relative(),
        "b/lib.rs"
    );
    let signature = index.in_outline(&run).unwrap();
    assert_eq!(
        signature
            .iter()
            .filter(|hit| hit.symbol.id() == user.id())
            .count(),
        2
    );
    assert!(!signature
        .iter()
        .any(|hit| hit.kind == SymbolOccurrenceKind::Reference(SymbolReferenceKind::Call)));
    assert!(index
        .in_syntax(&function)
        .unwrap()
        .iter()
        .any(|hit| hit.symbol.name() == "make"));
    let at = index
        .at(file, site(11, A, "-> Account", "Account").start + 1)
        .unwrap();
    assert_eq!(at[0].symbol.name(), "User");
    let declared_static = user
        .references()
        .iter()
        .find(|reference| reference.kind == SymbolReferenceKind::StaticType)
        .unwrap();
    let active = index.symbol(declared_static.owner.unwrap()).unwrap();
    assert_eq!(active.name(), "ACTIVE");
    assert_eq!(active.static_type(), Some(declared_static.location));
    let draw = index.find(SymbolQuery::named("Draw")).next().unwrap();
    let implementation = draw.implementations()[0];
    assert_eq!(
        index
            .symbol(implementation.self_type.unwrap())
            .unwrap()
            .name(),
        "Local"
    );
    let calls: Vec<_> = index
        .symbol(5)
        .unwrap()
        .outgoing()
        .filter_map(|edge| {
            (edge.kind == SymbolReferenceKind::Call)
                .then(|| index.symbol(edge.target).unwrap().name())
        })
        .collect();
    assert_eq!(calls, ["make"]);
    assert!(index
        .at(
            FileVersion {
                file_id: 1,
                revision: 9
            },
            0
        )
        .is_err());
    let changed = outline.parse_syntax();
    assert!(index.in_syntax(&changed.root()).is_ok());
}

/// 远端只持有大纲与档案时重放正反方向，并自动拒绝不匹配的视图。
#[test]
fn test_symbol_wire_replay_and_remote_outline_binding() {
    let codec = archive_codec();
    let new_text = A.replace("b::make", "b::next");
    let old = build(1, A, B, 42, SymbolLimits::default()).unwrap();
    let new = build(3, &new_text, B, 42, SymbolLimits::default()).unwrap();
    let base = codec.capture_symbol_index(&old).unwrap();
    let update = codec
        .capture_symbol_update(&old.compare(&new).unwrap())
        .unwrap();
    let remote = codec
        .decode(
            &codec.encode(&base).unwrap(),
            Some(ArchiveKind::SymbolIndex),
        )
        .unwrap();
    let patch = codec
        .decode(
            &codec.encode(&update.patch).unwrap(),
            Some(ArchiveKind::SymbolPatch),
        )
        .unwrap();
    let diff = codec
        .decode(
            &codec.encode(&update.diff).unwrap(),
            Some(ArchiveKind::SymbolDiff),
        )
        .unwrap();
    assert!(diff.records.len() > 1);
    let target = codec.apply_patch(&remote, &patch).unwrap();
    assert_eq!(target, codec.capture_symbol_index(&new).unwrap());
    assert!(codec.apply_patch(&target, &patch).is_err());
    let index = codec.restore_symbol_index(&target).unwrap();
    let view = outline(3, &new_text);
    let outline_archive = codec.capture(ArchiveInput::FileOutline(&view)).unwrap();
    let run = outline_archive
        .records
        .iter()
        .position(|r| r.name.as_deref() == Some("run"))
        .unwrap();
    let hits = outline_archive
        .bind_symbols(&index)
        .unwrap()
        .in_record(run as u32)
        .unwrap();
    assert_eq!(
        hits.iter()
            .filter(|hit| hit.symbol.name() == "User")
            .count(),
        2
    );
    assert!(!hits.iter().any(|hit| hit.symbol.name() == "next"));
    assert_eq!(index.symbol(4).unwrap().references().len(), 1);
    assert_eq!(old.symbol(3).unwrap().references().len(), 1);
    assert!(outline_archive.bind_symbols(&old).is_err());
    let reverse = codec
        .capture_symbol_update(&new.compare(&old).unwrap())
        .unwrap();
    assert_eq!(codec.apply_patch(&target, &reverse.patch).unwrap(), base);
}

/// 验证相同版本、纯版本推进、摘要篡改及小改动时的实际编码尺寸。
#[test]
fn test_symbol_patch_size_and_integrity() {
    let codec = archive_codec();
    let mut b = B.to_owned();
    for i in 0..160 {
        b.push_str(&format!("pub fn unchanged_{i}() {{}}\n"));
    }
    let a = build(1, A, &b, 42, SymbolLimits::default()).unwrap();
    let unchanged = build(2, A, &b, 42, SymbolLimits::default()).unwrap();
    let changed = build(
        4,
        &A.replace("b::make", "b::next"),
        &b,
        42,
        SymbolLimits::default(),
    )
    .unwrap();
    assert!(a.compare(&a).unwrap().is_empty());
    assert!(a.compare(&unchanged).unwrap().is_empty());
    let base = codec.capture_symbol_index(&a).unwrap();
    let next = codec.capture_symbol_index(&changed).unwrap();
    let diff = a.compare(&changed).unwrap();
    assert_eq!(diff.changes().count(), 2);
    let updates = codec.capture_symbol_update(&diff).unwrap();
    let base_bytes = codec.encode(&next).unwrap().len();
    assert!(codec.encode(&updates.patch).unwrap().len() * 5 < base_bytes);
    assert!(codec.encode(&updates.diff).unwrap().len() * 5 < base_bytes);
    let meta_patch = codec
        .capture_symbol_update(&a.compare(&unchanged).unwrap())
        .unwrap()
        .patch;
    assert_eq!(
        codec.apply_patch(&base, &meta_patch).unwrap(),
        codec.capture_symbol_index(&unchanged).unwrap()
    );
    let mut patch = updates.patch.clone();
    let digest = patch.records[0]
        .fields
        .iter_mut()
        .find(|field| field.name == "target_digest")
        .unwrap();
    digest.value = ArchiveValue::Text("0".repeat(64));
    assert!(codec.apply_patch(&base, &patch).is_err());
    assert_eq!(codec.apply_patch(&base, &updates.patch).unwrap(), next);
    assert!(build(
        1,
        A,
        B,
        42,
        SymbolLimits {
            entries: 1,
            text_bytes: 1024
        }
    )
    .is_err());
    assert!(a
        .compare(&build(1, A, B, 99, SymbolLimits::default()).unwrap())
        .is_err());
}

/// 同一文件被两个内联路径引用时，按文件定位保留两个实例，按逻辑路径可分别取得定义。
#[test]
fn test_same_file_has_distinct_module_instances_and_partial_coverage() {
    let root_path = VirtualPath::new(7, "lib.rs").unwrap();
    let shared_path = VirtualPath::new(7, "shared.rs").unwrap();
    let inventory = Arc::new(
        FileInventory::new(
            [
                InventoryEntry::File {
                    path: root_path.clone(),
                    file_id: 1,
                    rust: None,
                },
                InventoryEntry::File {
                    path: shared_path,
                    file_id: 2,
                    rust: None,
                },
            ],
            [VirtualPath::new(7, "").unwrap()],
        )
        .unwrap(),
    );
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    let version = FileVersion {
        file_id: 2,
        revision: 6,
    };
    let shared = "pub struct É;";
    session
        .submit(
            FileVersion {
                file_id: 1,
                revision: 6,
            },
            br#"#[path = "shared.rs"] mod left; #[path = "shared.rs"] mod right;"#.to_vec(),
        )
        .unwrap();
    let source = session.submit(version, shared.as_bytes().to_vec()).unwrap();
    let capture = ModuleSources::capture(&inventory, &session, []).unwrap();
    let context = BuildContext {
        crate_instance_id: 7,
        root: &root_path,
        edition: RustEdition::Rust2021,
        target_triple: "test",
        compilation_mode: "library",
        cfg_source: "fixture",
        cfg_complete: true,
        cfg: &[],
        path_mappings: &[],
    };
    let budget = ModuleBudget {
        files: 4,
        nodes: NonZeroU32::new(8).unwrap(),
        candidates: 8,
    };
    let tree = ModuleTree::build(&capture, context, budget).unwrap();
    let other = ModuleTree::build(&capture, context, budget).unwrap();
    let modules: Vec<_> = tree
        .instances_for_file(2)
        .enumerate()
        .map(|(i, module)| SymbolModuleFact {
            id: i as u64 + 10,
            module,
            source: &source,
            complete: true,
        })
        .collect();
    assert_eq!(modules.len(), 2);
    let locations = [
        site(10, shared, "struct É", "É"),
        site(11, shared, "struct É", "É"),
    ];
    let symbols: Vec<_> = locations
        .iter()
        .enumerate()
        .map(|(i, location)| SymbolFact {
            id: i as u64,
            name: "É",
            kind: SymbolKind::Type,
            declarations: std::slice::from_ref(location),
            definitions: &[],
            static_type: None,
        })
        .collect();
    let facts = SymbolFacts {
        scope: 7,
        snapshot: 6,
        complete: true,
        modules: &modules,
        symbols: &symbols,
        references: &[],
        implementations: &[],
    };
    let index = SymbolIndex::build(&[&tree], facts, SymbolLimits::default()).unwrap();
    assert!(!index.is_complete());
    let visible = index.at(version, locations[0].start).unwrap();
    assert_eq!(
        visible.iter().map(|m| m.symbol.id()).collect::<Vec<_>>(),
        [0, 1]
    );
    assert_eq!(
        index
            .find(SymbolQuery {
                crate_instance_id: Some(7),
                module_path: Some(&["right"]),
                ..SymbolQuery::named("É")
            })
            .next()
            .unwrap()
            .id(),
        1
    );
    assert!(SymbolIndex::build(&[&other], facts, SymbolLimits::default()).is_err());
    let invalid = [SymbolLocation {
        end: locations[0].start + 1,
        ..locations[0]
    }];
    let bad = [SymbolFact {
        declarations: &invalid,
        ..symbols[0]
    }];
    assert!(SymbolIndex::build(
        &[&tree],
        SymbolFacts {
            symbols: &bad,
            ..facts
        },
        SymbolLimits::default()
    )
    .is_err());
}

/// 既有索引及视图在无效档案、错源和同版冲突后仍可安全使用。
#[test]
fn test_symbol_archives_reject_bad_relations_and_wrong_sources() {
    let codec = archive_codec();
    let original = build(1, A, B, 42, SymbolLimits::default()).unwrap();
    let other_text = A.replace("b::make", "b::next");
    let conflict = build(1, &other_text, B, 42, SymbolLimits::default()).unwrap();
    assert!(original.compare(&conflict).is_err());

    let wrong_outline = outline(1, &other_text);
    let wrong_archive = codec
        .capture(ArchiveInput::FileOutline(&wrong_outline))
        .unwrap();
    assert!(wrong_archive.bind_symbols(&original).is_err());

    let good = codec.capture_symbol_index(&original).unwrap();
    let mut broken = good.clone();
    let reference = broken
        .records
        .iter_mut()
        .find(|row| row.type_name == "symbol_reference")
        .unwrap();
    let ArchiveValue::Texts(cells) = &mut reference.fields[0].value else {
        panic!("引用记录缺字段")
    };
    cells[0] = u64::MAX.to_string();
    assert!(codec.encode(&broken).is_err());
    assert!(codec.restore_symbol_index(&broken).is_err());
    let mut repeated = good.clone();
    repeated
        .records
        .push(repeated.records.last().unwrap().clone());
    assert!(codec.restore_symbol_index(&repeated).is_err());

    let outline = outline(1, A);
    let mut view = codec.capture(ArchiveInput::FileOutline(&outline)).unwrap();
    let run = view
        .records
        .iter()
        .position(|row| row.name.as_deref() == Some("run"))
        .unwrap();
    let call = site(11, A, "b::make", "make");
    let forged = view.records[run]
        .fields
        .iter_mut()
        .find(|field| field.name == "signature")
        .unwrap();
    let ArchiveValue::Span(span) = &mut forged.value else {
        panic!("签名记录缺位置")
    };
    span.end = call.end;
    assert!(view
        .bind_symbols(&original)
        .unwrap()
        .in_record(run as u32)
        .is_err());
    view.records[run]
        .fields
        .retain(|field| field.name != "body");
    assert!(view
        .bind_symbols(&original)
        .unwrap()
        .in_record(run as u32)
        .is_ok_and(|hits| hits.iter().all(|hit| {
            hit.kind != SymbolOccurrenceKind::Reference(SymbolReferenceKind::Call)
        })));
    let name = view.records[run]
        .fields
        .iter_mut()
        .find(|field| field.name == "name_span")
        .unwrap();
    let ArchiveValue::Span(span) = &mut name.value else {
        panic!("名称记录缺位置")
    };
    span.start = call.start;
    span.end = call.end;
    assert!(view
        .bind_symbols(&original)
        .unwrap()
        .in_record(run as u32)
        .is_err());
    view.records[run].name = Some("make".to_owned());
    assert!(view
        .bind_symbols(&original)
        .unwrap()
        .in_record(run as u32)
        .unwrap()
        .is_empty());
    assert_eq!(
        codec
            .restore_symbol_index(&good)
            .unwrap()
            .symbol(3)
            .unwrap()
            .references()
            .len(),
        1
    );
}

/// 在回调内用真实会话提供根文件与已解析逻辑树。
fn with_single_tree<T>(text: &str, run: impl FnOnce(&ModuleTree<'_>, &SourceText) -> T) -> T {
    let path = VirtualPath::new(0, "lib.rs").unwrap();
    let inventory = Arc::new(
        FileInventory::new(
            [InventoryEntry::File {
                path: path.clone(),
                file_id: 100,
                rust: None,
            }],
            [VirtualPath::new(0, "").unwrap()],
        )
        .unwrap(),
    );
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    let version = FileVersion {
        file_id: 100,
        revision: 1,
    };
    let source = session.submit(version, text.as_bytes().to_vec()).unwrap();
    let captured = ModuleSources::capture(&inventory, &session, []).unwrap();
    let tree = ModuleTree::build(
        &captured,
        BuildContext {
            crate_instance_id: 10,
            root: &path,
            edition: RustEdition::Rust2021,
            target_triple: "test",
            compilation_mode: "library",
            cfg_source: "fixture",
            cfg_complete: true,
            cfg: &[],
            path_mappings: &[],
        },
        ModuleBudget {
            files: 2,
            nodes: NonZeroU32::new(4).unwrap(),
            candidates: 4,
        },
    )
    .unwrap();
    run(&tree, &source)
}

/// 已知编译配置排除整个根时，完整结果允许没有活动模块。
#[test]
fn test_complete_empty_index_has_a_snapshot() {
    let codec = archive_codec();
    let index = with_single_tree("#![cfg(any())]\nfn disabled() {}\n", |tree, _| {
        let facts = SymbolFacts {
            scope: 7,
            snapshot: 1,
            complete: true,
            modules: &[],
            symbols: &[],
            references: &[],
            implementations: &[],
        };
        assert!(!SymbolIndex::build(&[], facts, SymbolLimits::default())
            .unwrap()
            .is_complete());
        SymbolIndex::build(
            &[tree],
            facts,
            SymbolLimits {
                entries: 1,
                text_bytes: 0,
            },
        )
        .unwrap()
    });
    assert!(index.is_complete());
    assert!(index.find(SymbolQuery::named("disabled")).next().is_none());
    let archive = codec.capture_symbol_index(&index).unwrap();
    assert!(codec.restore_symbol_index(&archive).unwrap().is_complete());
}

/// 整项定义可以映射到大纲名称，语法档案仍能定位函数体里的调用。
#[test]
fn test_outline_projects_whole_item_to_its_name() {
    let text = "pub struct S;\nimpl S { pub fn maç() -> S { S } }\n\
pub trait Factory { fn create() -> S; }\npub fn caller() -> S { S::maç() }\n";
    with_single_tree(text, |tree, source| {
        let outline = tree.root().definition().unwrap().outline;
        let make = outline
            .nodes()
            .find(|node| matches!(node.name(), OutlineName::Named { text: "maç", .. }))
            .unwrap();
        let span = make.span().unwrap();
        let whole = SymbolLocation {
            module: 1,
            start: span.start_byte(),
            end: span.end_byte(),
        };
        let declared = site(1, text, "fn create", "create");
        let make_name = site(1, text, "fn maç", "maç");
        let symbols = [
            SymbolFact {
                id: 2,
                name: "maç",
                kind: SymbolKind::Function,
                declarations: &[whole],
                definitions: &[whole],
                static_type: None,
            },
            SymbolFact {
                id: 3,
                name: "create",
                kind: SymbolKind::Function,
                declarations: &[declared],
                definitions: &[],
                static_type: None,
            },
        ];
        let references = [SymbolReference {
            target: 2,
            location: site(1, text, "S::maç()", "maç"),
            kind: SymbolReferenceKind::Call,
            owner: None,
        }];
        let index = SymbolIndex::build(
            &[tree],
            SymbolFacts {
                scope: 10,
                snapshot: 1,
                complete: false,
                modules: &[SymbolModuleFact {
                    id: 1,
                    module: tree.root(),
                    source,
                    complete: false,
                }],
                symbols: &symbols,
                references: &references,
                implementations: &[],
            },
            SymbolLimits::default(),
        )
        .unwrap();
        let hits = index.in_outline(&make).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits
            .iter()
            .all(|hit| hit.symbol.id() == 2 && hit.location == make_name));
        assert!(index.symbol(3).unwrap().definitions().is_empty());
        let codec = archive_codec();
        let mut view = codec.capture(ArchiveInput::FileOutline(outline)).unwrap();
        let record = view
            .records
            .iter()
            .position(|row| row.name.as_deref() == Some("maç"))
            .unwrap();
        let declaration = view
            .records
            .iter()
            .position(|row| row.name.as_deref() == Some("create"))
            .unwrap();
        let binding = view.bind_symbols(&index).unwrap();
        let hits = binding.in_record(record as u32).unwrap();
        assert_eq!(hits.len(), 2);
        assert!(hits.iter().all(|hit| hit.location == make_name));
        assert_eq!(binding.in_record(declaration as u32).unwrap().len(), 1);

        for bad_start in [make_name.end - 1, make_name.end] {
            let name = view.records[record]
                .fields
                .iter_mut()
                .find(|field| field.name == "name_span")
                .unwrap();
            let ArchiveValue::Span(span) = &mut name.value else {
                panic!("名称记录缺位置");
            };
            span.start = bad_start;
            assert!(view
                .bind_symbols(&index)
                .unwrap()
                .in_record(record as u32)
                .is_err());
        }

        let stale = FileOutline::parse(
            Arc::new(
                SourceText::from_bytes(
                    FileVersion {
                        file_id: 100,
                        revision: 0,
                    },
                    format!("{text}{{ mod nested; }}").into_bytes(),
                    4096,
                )
                .unwrap(),
            ),
            RustEdition::Rust2021,
        );
        let anonymous = stale
            .nodes()
            .find(|node| matches!(node.kind(), OutlineNodeKind::Block))
            .unwrap();
        assert!(anonymous.signature_span().is_none());
        assert!(index.in_outline(&anonymous).is_err());
        let parsed = outline.parse_syntax();
        let captured = codec.capture(ArchiveInput::Syntax(parsed.root())).unwrap();
        let remote = codec
            .decode(&codec.encode(&captured).unwrap(), Some(ArchiveKind::Syntax))
            .unwrap();
        assert!(remote
            .bind_symbols(&index)
            .unwrap()
            .in_record(0)
            .unwrap()
            .iter()
            .any(|hit| {
                hit.symbol.id() == 2
                    && hit.kind == SymbolOccurrenceKind::Reference(SymbolReferenceKind::Call)
            }));
    });
}
