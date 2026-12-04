//! 经两类公开视图核对源码引用（source reference），并核验编译实例的宿主证据。

#![cfg(feature = "syntax")]

use std::num::NonZeroU32;
use std::sync::Arc;

use pi_rust_outline::dependencies::{
    CargoDependency, CrateDependencies, DependencyError, DependencyEvidence, DependencyFacts,
    DependencyKind, ExpansionEvidence, ExpansionFragment, ExpansionMapping, ExternalCrate,
    FileReferences, ReferenceBinding, ReferenceKind, SourceReference,
};
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
use pi_rust_outline::module_tree::{BuildContext, ModuleBudget, ModuleSources, ModuleTree};
use pi_rust_outline::outline::{FileOutline, OutlineName};
use pi_rust_outline::source::{FileVersion, SourceText};
use pi_rust_outline::submission::SourceSession;
use pi_rust_outline::syntax::{ParsedFile, RustEdition};

const EDITION: RustEdition = RustEdition::Rust2021;

fn make_source(file_id: u64, text: &str) -> Arc<SourceText> {
    Arc::new(
        SourceText::from_bytes(
            FileVersion {
                file_id,
                revision: 8,
            },
            text.as_bytes().to_vec(),
            text.len() as u32,
        )
        .unwrap(),
    )
}

fn path(relative: &str) -> VirtualPath {
    VirtualPath::new(0, relative).unwrap()
}

fn capture_input(files: &[(u64, &str, &str)]) -> (Arc<FileInventory>, SourceSession) {
    let entries = files
        .iter()
        .map(|&(file_id, relative, _)| InventoryEntry::File {
            path: path(relative),
            file_id,
            rust: None,
        });
    let inventory = Arc::new(FileInventory::new(entries, [path("")]).unwrap());
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    for &(file_id, _, text) in files {
        session
            .submit(
                FileVersion {
                    file_id,
                    revision: 8,
                },
                text.as_bytes().to_vec(),
            )
            .unwrap();
    }
    (inventory, session)
}

fn tree<'a>(
    sources: &'a ModuleSources<'a>,
    root: &'a VirtualPath,
    crate_instance_id: u64,
) -> ModuleTree<'a> {
    ModuleTree::build(
        sources,
        BuildContext {
            crate_instance_id,
            root,
            edition: EDITION,
            target_triple: "x86_64-unknown-linux-gnu",
            compilation_mode: "library",
            cfg_source: "fixture",
            cfg_complete: true,
            cfg: &[],
            path_mappings: &[],
        },
        ModuleBudget {
            files: 12,
            nodes: NonZeroU32::new(32).unwrap(),
            candidates: 48,
        },
    )
    .unwrap()
}

fn raw(reference: SourceReference<'_>) -> &str {
    reference.file().source().slice(reference.span()).unwrap()
}

fn parts(reference: SourceReference<'_>) -> Vec<&str> {
    reference
        .path_parts()
        .iter()
        .map(|span| reference.file().source().slice(*span).unwrap())
        .collect()
}

fn file_references(tree: &ModuleTree<'_>) -> FileReferences {
    FileReferences::from_outline(tree.root().definition().unwrap().outline)
}

// 如无其它事实，复用同一公开捕获入口。
fn capture<'a>(
    tree: &'a ModuleTree<'a>,
    declarations: &'a [CargoDependency<'a>],
    files: impl IntoIterator<Item = &'a FileReferences>,
    bindings: &[DependencyEvidence<'a>],
    expansions: &[ExpansionEvidence<'a>],
) -> Result<CrateDependencies<'a>, DependencyError> {
    CrateDependencies::capture(
        tree,
        declarations,
        files,
        DependencyFacts {
            bindings,
            expansions,
            ..DependencyFacts::default()
        },
    )
}

// @trace 1
/// 分组叶、同源语法和大纲可以交叉定位，未展开词元树内的文字保持原样。
#[test]
fn test_lexical_references_follow_ast_roles_and_original_ranges() {
    let text = concat!(
        "extern crate self as here;\n",
        "pub use ::dep::{self as renamed, next::{leaf, *}};\n",
        "#[tool::check]\n",
        "fn run(x: dep::Type) {\n",
        "    let string = \"hidden::path\"; other!(hidden::path);\n",
        "    alias::send(); <Self as dep::Trait>::get();\n",
        "}\n",
    );
    let source = make_source(1, text);
    let parsed = ParsedFile::parse(Arc::clone(&source), EDITION);
    let outline = FileOutline::from_parsed(&parsed);
    let references = FileReferences::from_syntax(&parsed);
    let list = references.references().collect::<Vec<_>>();
    assert!(std::ptr::eq(references.source(), source.as_ref()));
    assert_eq!(references.key(), parsed.key());
    assert_eq!(list[0].kind(), ReferenceKind::ExternCrate);
    assert_eq!(source.slice(list[0].head().unwrap()), Some("self"));
    assert_eq!(source.slice(list[0].alias().unwrap()), Some("here"));
    assert_eq!(parts(list[1]), ["::dep", "self"]);
    assert_eq!(parts(list[2]), ["::dep", "next", "leaf"]);
    assert_eq!(parts(list[3]), ["::dep", "next", "*"]);
    assert_eq!(source.slice(list[1].alias().unwrap()), Some("renamed"));
    assert_eq!(
        list[3].kind(),
        ReferenceKind::Use {
            reexport: true,
            glob: true
        }
    );
    assert_eq!(raw(list[3]), "*");
    assert_eq!(list[3].syntax(&parsed).unwrap().kind_name(), "USE_TREE");
    for (name, kind) in [
        ("tool::check", ReferenceKind::AttributePath),
        ("dep::Type", ReferenceKind::TypePath),
        ("alias::send", ReferenceKind::ValuePath),
        ("<Self as dep::Trait>::get", ReferenceKind::ValuePath),
        ("dep::Trait", ReferenceKind::TypePath),
    ] {
        assert!(
            list.iter()
                .any(|reference| parts(*reference) == [name] && reference.kind() == kind),
            "{name}"
        );
    }
    assert!(list
        .iter()
        .all(|reference| raw(*reference) != "hidden::path"));
    assert!(list
        .windows(2)
        .all(|pair| pair[0].span().start_byte() <= pair[1].span().start_byte()));
    assert_eq!(
        references.in_syntax(&parsed.root()).unwrap().count(),
        list.len()
    );
    let function = outline
        .nodes()
        .find(|node| matches!(node.name(), OutlineName::Named { text: "run", .. }))
        .unwrap();
    let from_outline = FileReferences::from_outline(&outline);
    assert!(from_outline
        .in_outline(&function)
        .unwrap()
        .any(|reference| {
            raw(reference) == "alias::send" && reference.lexical_block().is_some()
        }));
    let foreign = ParsedFile::parse(make_source(1, text), EDITION);
    assert!(references.in_syntax(&foreign.root()).is_none());
    assert!(list[1].syntax(&foreign).is_none());
    let other_edition = ParsedFile::parse(Arc::clone(&source), RustEdition::Rust2015);
    assert!(references.in_syntax(&other_edition.root()).is_none());

    let group = ParsedFile::parse(make_source(2, "use ::{std::io, core::fmt};"), EDITION);
    let group = FileReferences::from_syntax(&group);
    let paths = group.references().map(parts).collect::<Vec<_>>();
    assert_eq!(paths, [vec!["::", "std::io"], vec!["::", "core::fmt"]]);
    assert_eq!(
        group
            .source()
            .slice(group.references().next().unwrap().head().unwrap()),
        Some("std")
    );
}

// @trace 2
/// 同一原文用于两个编译实例时，宿主给出的关系可独立读取。
#[test]
fn test_cargo_declarations_and_confirmed_bindings_remain_independent() {
    let (inventory, session) = capture_input(&[(
        1,
        "lib.rs",
        "#[check::attr] mod inner { use alias::Thing; }\nuse alias::Thing;\nuse std::vec::Vec;\n",
    )]);
    let sources = ModuleSources::capture(&inventory, &session, []).unwrap();
    let root = path("lib.rs");
    let first = tree(&sources, &root, 101);
    let second = tree(&sources, &root, 102);
    let refs = file_references(&first);
    let imports = refs
        .references()
        .filter(|r| raw(*r) == "alias::Thing")
        .collect::<Vec<_>>();
    assert_eq!(imports.len(), 2);
    let std = refs
        .references()
        .find(|r| raw(*r) == "std::vec::Vec")
        .unwrap();
    let inner = first.root().children().next().unwrap();
    let declaration = CargoDependency {
        package: "package-name",
        alias: "alias",
        package_id: Some("pkg-id"),
        target: Some("cfg(unix)"),
        source: Some("registry"),
        kind: DependencyKind::Normal,
    };
    let declarations = [
        declaration,
        CargoDependency {
            package: "unused",
            alias: "unused",
            package_id: Some("unused-id"),
            ..declaration
        },
    ];
    let package = ExternalCrate::Package("pkg-id");
    let binding = DependencyEvidence {
        module: first.root(),
        reference: imports[1],
        expansion: None,
        binding: ReferenceBinding::External(package),
        origin: "compiler",
    };
    let deps = capture(
        &first,
        &declarations,
        [&refs],
        &[
            binding,
            DependencyEvidence {
                origin: "second observation",
                ..binding
            },
            DependencyEvidence {
                module: inner,
                reference: imports[0],
                binding: ReferenceBinding::Local,
                ..binding
            },
            DependencyEvidence {
                reference: std,
                binding: ReferenceBinding::External(ExternalCrate::Toolchain("std")),
                ..binding
            },
        ],
        &[],
    )
    .unwrap();
    assert_eq!(deps.declarations(), declarations);
    assert_eq!(
        deps.external_crates(first.root())
            .unwrap()
            .collect::<Vec<_>>(),
        [package, ExternalCrate::Toolchain("std")]
    );
    assert_eq!(
        deps.references_to(first.root(), package)
            .unwrap()
            .map(|entry| raw(entry.reference))
            .collect::<Vec<_>>(),
        ["alias::Thing"]
    );
    assert_eq!(
        deps.references(first.root())
            .unwrap()
            .map(|r| r.origin)
            .collect::<Vec<_>>(),
        [None, Some("compiler"), Some("compiler")]
    );
    assert_eq!(
        deps.references(inner).unwrap().next().unwrap().binding,
        Some(ReferenceBinding::Local)
    );
    assert_eq!(deps.external_crates(inner).unwrap().count(), 0);
    assert_eq!(
        deps.references(second.root()).err(),
        Some(DependencyError::Module)
    );
    let other = capture(
        &second,
        &[],
        [&refs],
        &[DependencyEvidence {
            module: second.root(),
            binding: ReferenceBinding::Local,
            ..binding
        }],
        &[],
    )
    .unwrap();
    assert_eq!(other.external_crates(second.root()).unwrap().count(), 0);
    assert_eq!(
        other
            .references(second.root())
            .unwrap()
            .nth(1)
            .unwrap()
            .binding,
        Some(ReferenceBinding::Local)
    );
}

// @trace 3
/// 明确拒绝异源、作用域错置、恢复中的引用和冲突的证据。
#[test]
fn test_invalid_and_conflicting_inputs_never_publish_partial_evidence() {
    let malformed = ParsedFile::parse(
        make_source(2, "use pkg::Thing as ; extern crate other as ;"),
        EDITION,
    );
    let malformed = FileReferences::from_syntax(&malformed);
    assert_eq!(malformed.references().count(), 2);
    assert!(malformed
        .references()
        .all(|reference| reference.alias().is_none() && reference.recovered()));

    for (text, reference) in [
        ("use pkg::{One;", "One"),
        ("use pkg::{One Two};", "Two"),
        ("pkg::expand!(", "pkg::expand!("),
        ("pkg::expand!([) ]);", "pkg::expand!([)"),
        ("pkg::expand!()", "pkg::expand!()"),
        ("#[ext::attr = ] struct S;", "#[ext::attr"),
        ("#[unsafe(ext::attr] struct S;", "#[unsafe"),
        ("#[cfg_attr(has_feature, ext::attr) struct S;", "ext::attr"),
        ("#[cfg_attr(has_feature, ext::attr] struct S;", "ext::attr"),
        (
            "#[cfg_attr(has_feature ext::attr, keep)] struct S;",
            "ext::attr",
        ),
        ("fn f() { <Ty as >::get(); }", "<Ty as >::get"),
        (
            "fn f() { <Ty as dep::Trait::>::get(); }",
            "<Ty as dep::Trait::>::get",
        ),
    ] {
        let parsed = ParsedFile::parse(make_source(3, text), EDITION);
        assert!(!parsed.diagnostics().is_empty(), "{text}");
        let references = FileReferences::from_syntax(&parsed);
        let candidate = references
            .references()
            .find(|entry| raw(*entry).starts_with(reference))
            .unwrap();
        assert!(candidate.recovered(), "{text}: {}", raw(candidate));
    }

    let valid = ParsedFile::parse(
        make_source(
            4,
            "#[cfg_attr(has_feature, ext::attr, allow(dead_code))] struct S;",
        ),
        EDITION,
    );
    let valid = FileReferences::from_syntax(&valid);
    let attr = valid
        .references()
        .find(|entry| raw(*entry) == "ext::attr")
        .unwrap();
    assert_eq!(attr.kind(), ReferenceKind::AttributePath);
    assert!(!attr.recovered());
    let nested = ParsedFile::parse(
        make_source(
            5,
            "#[cfg_attr(all(), unsafe(no_mangle))] pub extern \"C\" fn f() {}",
        ),
        RustEdition::Rust2024,
    );
    assert!(nested.diagnostics().is_empty());
    let nested = FileReferences::from_syntax(&nested);
    let attr = nested
        .references()
        .find(|entry| raw(*entry) == "unsafe(no_mangle)")
        .unwrap();
    assert_eq!(parts(attr), ["no_mangle"]);
    assert!(!attr.recovered());

    let text = "mod inner { use pkg::Thing; }\nuse broken::;\n";
    let (inventory, session) = capture_input(&[(1, "lib.rs", text)]);
    let sources = ModuleSources::capture(&inventory, &session, []).unwrap();
    let root = path("lib.rs");
    let tree = tree(&sources, &root, 7);
    let refs = file_references(&tree);
    let inner = tree.root().children().next().unwrap();
    let statement = refs.references().find(|r| raw(*r) == "pkg::Thing").unwrap();
    let binding = DependencyEvidence {
        module: inner,
        reference: statement,
        expansion: None,
        binding: ReferenceBinding::Local,
        origin: "compiler",
    };
    let conflict = DependencyEvidence {
        binding: ReferenceBinding::External(ExternalCrate::Package("pkg")),
        ..binding
    };
    assert_eq!(
        capture(&tree, &[], [&refs, &refs], &[], &[]).err(),
        Some(DependencyError::DuplicateFile(1))
    );
    let foreign = FileReferences::from_syntax(&ParsedFile::parse(make_source(1, text), EDITION));
    assert_eq!(
        capture(&tree, &[], [&foreign], &[], &[]).err(),
        Some(DependencyError::FileSource(1))
    );
    assert_eq!(
        capture(&tree, &[], [&refs], &[binding, conflict], &[]).err(),
        Some(DependencyError::BindingConflict {
            first: 0,
            second: 1
        })
    );
    assert_eq!(
        capture(
            &tree,
            &[],
            [&refs],
            &[DependencyEvidence {
                module: tree.root(),
                ..binding
            }],
            &[]
        )
        .err(),
        Some(DependencyError::Binding(0))
    );
    let broken = refs
        .references()
        .find(|r| raw(*r).starts_with("broken"))
        .unwrap();
    assert!(broken.recovered());
    assert_eq!(
        capture(
            &tree,
            &[],
            [&refs],
            &[DependencyEvidence {
                module: tree.root(),
                reference: broken,
                ..binding
            }],
            &[]
        )
        .err(),
        Some(DependencyError::Binding(0))
    );
    assert_eq!(
        capture(&tree, &[], [], &[], &[])
            .unwrap()
            .references(tree.root())
            .unwrap()
            .count(),
        0
    );
}

// @trace 4
/// 生成片段须匹配调用位置、登记的同一份原文及合法的原始源码映射。
#[test]
fn test_pending_and_provided_expansion_in_original_context() {
    let (inventory, session) = capture_input(&[
        (
            1,
            "lib.rs",
            "const VALUE: usize = include!(\"generated.rs\");\ninclude!(\"more.rs\");\n",
        ),
        (2, "generated.rs", "85 + 4"),
    ]);
    let sources = ModuleSources::capture(&inventory, &session, []).unwrap();
    let root = path("lib.rs");
    let tree = tree(&sources, &root, 3);
    let refs = file_references(&tree);
    let calls = refs
        .references()
        .filter(|reference| matches!(reference.kind(), ReferenceKind::MacroCall(_)))
        .collect::<Vec<_>>();
    assert_eq!(calls.len(), 2);
    assert_eq!(
        calls[0].kind(),
        ReferenceKind::MacroCall(ExpansionFragment::Expression)
    );
    assert_eq!(
        calls[1].kind(),
        ReferenceKind::MacroCall(ExpansionFragment::Items)
    );
    let generated_path = path("generated.rs");
    let generated_source = sources
        .directory()
        .node(&generated_path)
        .unwrap()
        .content()
        .unwrap()
        .published
        .unwrap();
    let whole = generated_source.span(0, 6).unwrap();
    let mappings = [ExpansionMapping {
        generated: generated_source.span(0, 2).unwrap(),
        original: calls[0].head().unwrap(),
    }];
    let evidence = ExpansionEvidence {
        module: tree.root(),
        call: calls[0],
        generated_path: &generated_path,
        generated_source,
        generated_span: whole,
        fragment: ExpansionFragment::Expression,
        references: None,
        mappings: &mappings,
        origin: "build",
    };
    let deps = capture(&tree, &[], [&refs], &[], &[evidence]).unwrap();
    assert!(deps.expansion(tree.root(), calls[1]).unwrap().is_none());
    let expansion = deps.expansion(tree.root(), calls[0]).unwrap().unwrap();
    assert_eq!(
        expansion.generated_source.slice(expansion.generated_span),
        Some("85 + 4")
    );
    assert_eq!(expansion.mappings, mappings);
    let wrong = ExpansionEvidence {
        call: calls[1],
        ..evidence
    };
    assert_eq!(
        capture(&tree, &[], [&refs], &[], &[wrong]).err(),
        Some(DependencyError::Expansion(0))
    );
    let wrong_source = make_source(2, "85 + 4");
    assert_eq!(
        capture(
            &tree,
            &[],
            [&refs],
            &[],
            &[ExpansionEvidence {
                generated_source: &wrong_source,
                ..evidence
            }]
        )
        .err(),
        Some(DependencyError::Expansion(0))
    );
    let conflicting = ExpansionEvidence {
        generated_span: generated_source.span(0, 2).unwrap(),
        ..evidence
    };
    assert_eq!(
        capture(&tree, &[], [&refs], &[], &[evidence, conflicting]).err(),
        Some(DependencyError::ExpansionConflict {
            first: 0,
            second: 1
        })
    );
}

// @trace 5
/// 宿主可对未限定名称、方法、生成表达式及构建脚本产物分别提交证据。
#[test]
fn test_generated_expression_and_host_coverage_are_scoped_to_the_call() {
    use pi_rust_outline::dependencies::{EvidenceCoverage, GeneratedFileEvidence};

    let broken = make_source(22, "let x = ;");
    let range = broken.span(0, 9).unwrap();
    let fragment =
        FileReferences::from_fragment(broken, range, EDITION, ExpansionFragment::Expression)
            .unwrap();
    assert!(fragment.references().all(|reference| reference.recovered()));

    let (inventory, session) = capture_input(&[
        (
            1,
            "lib.rs",
            "#[derive(ext::Trait)] struct Item; fn f(x: X) { x.run(); include!(\"gen.rs\"); include!(\"gen.rs\"); }",
        ),
        (2, "gen.rs", "π\n  provider::get()"),
    ]);
    let sources = ModuleSources::capture(&inventory, &session, []).unwrap();
    let root = path("lib.rs");
    let tree = tree(&sources, &root, 42);
    let refs = file_references(&tree);
    let method = refs
        .references()
        .find(|r| r.kind() == ReferenceKind::MethodCall)
        .unwrap();
    let x = refs.references().find(|r| raw(*r) == "x").unwrap();
    assert_eq!(x.kind(), ReferenceKind::ValuePath);
    assert_eq!(refs.source().slice(method.head().unwrap()), Some("run"));
    let mut calls = refs
        .references()
        .filter(|r| matches!(r.kind(), ReferenceKind::MacroCall(_)));
    let call = calls.next().unwrap();
    let second_call = calls.next().unwrap();
    let attr = refs
        .references()
        .find(|r| r.kind() == ReferenceKind::AttributePath)
        .unwrap();
    assert!(raw(attr).starts_with("#[derive"));
    let path = path("gen.rs");
    let source = sources
        .directory()
        .node(&path)
        .unwrap()
        .content()
        .unwrap()
        .published
        .unwrap();
    let span = source.span(5, 20).unwrap();
    let fragment = FileReferences::from_fragment(
        Arc::clone(source),
        span,
        EDITION,
        ExpansionFragment::Expression,
    )
    .unwrap();
    let generated = fragment
        .references()
        .find(|r| raw(*r) == "provider::get")
        .unwrap();
    assert_eq!(generated.span().start_byte(), 5);
    let include = ExpansionEvidence {
        module: tree.root(),
        call,
        generated_path: &path,
        generated_source: source,
        generated_span: span,
        references: Some(&fragment),
        fragment: ExpansionFragment::Expression,
        mappings: &[],
        origin: "compile",
    };
    let from_attr = ExpansionEvidence {
        call: attr,
        references: None,
        fragment: ExpansionFragment::Items,
        ..include
    };
    let first = ExternalCrate::Package("provider");
    let binding = DependencyEvidence {
        module: tree.root(),
        reference: generated,
        expansion: Some(call),
        binding: ReferenceBinding::External(first),
        origin: "compile",
    };
    let bindings = [
        binding,
        DependencyEvidence {
            expansion: Some(second_call),
            binding: ReferenceBinding::Local,
            ..binding
        },
    ];
    let incomplete = ExpansionEvidence {
        references: None,
        ..include
    };
    assert_eq!(
        capture(&tree, &[], [&refs], &[], &[incomplete, include]).err(),
        Some(DependencyError::ExpansionConflict {
            first: 0,
            second: 1
        })
    );
    let first_coverage = EvidenceCoverage {
        module: tree.root(),
        expansion: Some(call),
        span,
        origin: "compile",
    };
    let coverage = [
        first_coverage,
        EvidenceCoverage {
            origin: "another check",
            ..first_coverage
        },
        first_coverage,
    ];
    let from_build = [GeneratedFileEvidence {
        path: &path,
        source,
        origin: "build.rs",
    }];
    let deps = CrateDependencies::capture(
        &tree,
        &[],
        [&refs],
        DependencyFacts {
            bindings: &bindings,
            coverage: &coverage,
            generated_files: &from_build,
            expansions: &[
                include,
                ExpansionEvidence {
                    call: second_call,
                    ..include
                },
                from_attr,
            ],
        },
    )
    .unwrap();
    assert_eq!(deps.generated_files().next().unwrap().origin, "build.rs");
    assert_eq!(
        deps.expansion(tree.root(), attr).unwrap().unwrap().fragment,
        ExpansionFragment::Items
    );
    assert_eq!(
        deps.coverage(tree.root()).unwrap().next().unwrap().span,
        span
    );
    assert_eq!(
        deps.coverage(tree.root())
            .unwrap()
            .map(|coverage| coverage.origin)
            .collect::<Vec<_>>(),
        ["compile", "another check"]
    );
    let found = deps
        .binding(tree.root(), generated, Some(call))
        .unwrap()
        .unwrap();
    assert_eq!(found.binding, Some(ReferenceBinding::External(first)));
    assert_eq!(found.expansion.unwrap().span(), call.span());
    let second = deps
        .binding(tree.root(), generated, Some(second_call))
        .unwrap()
        .unwrap();
    assert_eq!(second.binding, Some(ReferenceBinding::Local));
    assert_eq!(second.expansion.unwrap().span(), second_call.span());
    assert!(deps
        .references_in_expansion(tree.root(), attr)
        .unwrap()
        .is_none());
    assert_eq!(
        deps.references_in_expansion(tree.root(), call)
            .unwrap()
            .unwrap()
            .count(),
        1
    );
    assert_eq!(deps.references_to(tree.root(), first).unwrap().count(), 1);
    assert_eq!(
        deps.binding(tree.root(), method, None)
            .unwrap()
            .map(|r| r.binding),
        None
    );
    assert_eq!(
        deps.binding(tree.root(), generated, Some(attr)).err(),
        Some(DependencyError::Reference)
    );
}
