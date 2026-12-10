//! 从实际公开入口验证档案（archive）的回读、归属、资源边界及编解码器（codec）实例。

#![cfg(feature = "json")]

use std::io::{self, Write};
use std::num::NonZeroU32;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Arc;

use pi_rust_outline::comments::{self, CommentCapture, CommentIndex, CommentResponse};
use pi_rust_outline::dependencies::{
    CrateDependencies, DependencyEvidence, DependencyFacts, ExternalCrate, FileReferences,
    ReferenceBinding,
};
use pi_rust_outline::diff::{
    DiffInput, DiffOptions, ModuleSelection, OutlineDiff, OutlineSelection, SyntaxDiff,
};
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
use pi_rust_outline::module_tree::{
    BuildContext, CfgSetting, ModuleBudget, ModuleSources, ModuleTree,
};
use pi_rust_outline::outline::{FileOutline, OutlineName};
use pi_rust_outline::serialization::{
    Archive, ArchiveError, ArchiveField, ArchiveInput, ArchiveKind, ArchiveLimit, ArchiveLimits,
    ArchiveRecord, ArchiveSpan, ArchiveValue, Codec, CodecError, JsonCodec, RecordKind, Serializer,
};
use pi_rust_outline::source::{FileVersion, SourceText};
use pi_rust_outline::submission::SourceSession;
use pi_rust_outline::syntax::{ParsedFile, RustEdition};
use pi_rust_outline::views::syntax_walk;

const EDITION: RustEdition = RustEdition::Rust2021;
const BIG: u64 = (1 << 53) + 1;

fn source(file_id: u64, revision: u64, text: &str) -> Arc<SourceText> {
    Arc::new(
        SourceText::from_bytes(
            FileVersion { file_id, revision },
            text.as_bytes().to_vec(),
            text.len() as u32,
        )
        .unwrap(),
    )
}

fn serializer() -> Serializer<JsonCodec> {
    Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default())
}

fn field<'a>(record: &'a ArchiveRecord, name: &str) -> &'a ArchiveValue {
    &record
        .fields
        .iter()
        .find(|field| field.name == name)
        .unwrap()
        .value
}

fn round_trip<C: Codec>(serializer: &Serializer<C>, archive: &Archive) -> Archive {
    let bytes = serializer.encode(archive).unwrap();
    let decoded = serializer.decode(&bytes, Some(archive.kind)).unwrap();
    assert_eq!(archive, &decoded);
    decoded
}

/// 带短前缀的调用方编解码器，记录真实实例上的同步调用次数。
#[derive(Default)]
struct TaggedCodec {
    encodes: AtomicUsize,
    decodes: AtomicUsize,
}

impl Codec for TaggedCodec {
    type Error = io::Error;

    fn encode(&self, archive: &Archive, output: &mut dyn Write) -> Result<(), Self::Error> {
        self.encodes.fetch_add(1, Ordering::Relaxed);
        output.write_all(b"outline:")?;
        JsonCodec.encode(archive, output).map_err(io::Error::other)
    }

    fn decode(&self, input: &[u8]) -> Result<Archive, Self::Error> {
        self.decodes.fetch_add(1, Ordering::Relaxed);
        let json = input
            .strip_prefix(b"outline:")
            .ok_or(io::ErrorKind::InvalidData)?;
        JsonCodec.decode(json).map_err(io::Error::other)
    }
}

// @trace 1
/// 分别捕获五类真实结果，核对两种编解码器、原始词元和 UTF-8 文件身份。
#[test]
fn test_five_archive_kinds_preserve_views_and_original_bytes() {
    let raw = "\u{feff}//! 原文\r\n//@to_design: 设计\r\npub fn 左() {}\r\n?";
    let (parsed, outline, extraction) = comments::parse_views(
        source(BIG, u64::MAX, raw),
        EDITION,
        Default::default(),
        None,
    );
    let updated = ParsedFile::parse(source(BIG, 1 << 53, "pub fn 右() {}"), EDITION);
    let updated_outline = FileOutline::from_parsed(&updated);
    let syntax_diff = SyntaxDiff::compare(
        DiffInput {
            snapshot: BIG,
            view: parsed.root(),
        },
        DiffInput {
            snapshot: u64::MAX,
            view: updated.root(),
        },
        DiffOptions::default(),
    );
    let outline_diff = OutlineDiff::compare(
        DiffInput {
            snapshot: BIG - 2,
            view: OutlineSelection::File(&outline),
        },
        DiffInput {
            snapshot: BIG,
            view: OutlineSelection::File(&updated_outline),
        },
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    let codec = Arc::new(TaggedCodec::default());
    let custom = Serializer::new(Arc::clone(&codec), ArchiveLimits::default());
    let json = serializer();
    for (input, kind) in [
        (ArchiveInput::Syntax(parsed.root()), ArchiveKind::Syntax),
        (ArchiveInput::FileOutline(&outline), ArchiveKind::Outline),
        (
            ArchiveInput::SyntaxDiff(&syntax_diff),
            ArchiveKind::SyntaxDiff,
        ),
        (
            ArchiveInput::OutlineDiff(&outline_diff),
            ArchiveKind::OutlineDiff,
        ),
        (
            ArchiveInput::CommentExtraction(&extraction),
            ArchiveKind::CommentExtraction,
        ),
    ] {
        let archive = custom.capture(input).unwrap();
        assert_eq!(archive.kind, kind);
        assert_eq!(archive.files[0].text.as_deref(), Some(raw));
        assert_eq!(archive.files[0].file_id, "9007199254740993");
        assert_eq!(archive.files[0].revision, "18446744073709551615");
        let encoded = json.encode(&archive).unwrap();
        let text = std::str::from_utf8(&encoded).unwrap();
        assert!(text.contains("\"file_id\":\"9007199254740993\""));
        assert!(text.contains("\"revision\":\"18446744073709551615\""));
        let decoded = round_trip(&custom.clone(), &archive);
        assert_eq!(decoded, json.decode(&encoded, Some(kind)).unwrap());
        if kind == ArchiveKind::Syntax {
            let tokens = decoded
                .records
                .iter()
                .filter(|r| r.kind == RecordKind::SyntaxToken);
            let reconstructed = tokens
                .map(|r| decoded.source_text(r.span.unwrap()).unwrap())
                .collect::<String>();
            assert_eq!(reconstructed, raw);
            let diagnostics = decoded
                .records
                .iter()
                .filter(|r| r.kind == RecordKind::Diagnostic);
            assert_eq!(diagnostics.count(), parsed.diagnostics().len());
        }
        if kind == ArchiveKind::Outline {
            let declaration = decoded
                .records
                .iter()
                .find(|r| r.name.as_deref() == Some("左"))
                .unwrap();
            let ArchiveValue::Span(signature) = field(declaration, "signature") else {
                panic!("缺少签名（signature）")
            };
            assert_eq!(decoded.source_text(*signature), Some("pub fn 左()"));
        }
    }
    assert!(Arc::ptr_eq(custom.clone().codec(), &codec));
    assert_eq!(codec.encodes.load(Ordering::Relaxed), 5);
    assert_eq!(codec.decodes.load(Ordering::Relaxed), 5);
    let ident = syntax_walk(parsed.root())
        .map(|(_, node)| node)
        .find(|node| {
            node.is_token()
                && node.span().and_then(|span| parsed.source().slice(span)) == Some("左")
        })
        .unwrap();
    let token = json.capture(ArchiveInput::Syntax(ident)).unwrap();
    assert_eq!(token.records.len(), 1);
    assert_eq!(token.records[0].kind, RecordKind::SyntaxToken);
    assert_eq!(
        token.source_text(token.records[0].span.unwrap()),
        Some("左")
    );
}

// @trace 2
/// 两个比较端允许相同的数值身份，各侧引用须仍指向实际原文。
#[test]
fn test_diff_side_references_cannot_cross_equal_file_versions() {
    let before = ParsedFile::parse(source(u64::MAX, BIG, "fn shared() { alpha(); }"), EDITION);
    let after = ParsedFile::parse(source(u64::MAX, BIG, "fn shared() { bravo(); }"), EDITION);
    let diff = SyntaxDiff::compare(
        DiffInput {
            snapshot: BIG - 2,
            view: before.root(),
        },
        DiffInput {
            snapshot: BIG,
            view: after.root(),
        },
        DiffOptions::default(),
    );
    let codec = serializer();
    let mut archive = codec.capture(ArchiveInput::SyntaxDiff(&diff)).unwrap();
    assert_eq!(archive.files.len(), 2);
    assert_eq!(
        archive.files[0].text.as_deref(),
        Some(before.source().text())
    );
    assert_eq!(
        archive.files[1].text.as_deref(),
        Some(after.source().text())
    );
    assert_eq!(
        field(&archive.records[1], "snapshot"),
        &ArchiveValue::Id("9007199254740991".into())
    );
    let subject = archive
        .records
        .iter()
        .position(|r| r.kind == RecordKind::Subject && r.span.is_some_and(|span| span.file == 0))
        .unwrap();
    round_trip(&codec, &archive);
    archive.records[subject].span.as_mut().unwrap().file = 1;
    assert!(
        matches!(codec.encode(&archive), Err(CodecError::Archive(ArchiveError::Record(id))) if id == subject as u32)
    );

    let before = FileOutline::from_parsed(&before);
    let after = FileOutline::from_parsed(&after);
    let limited = OutlineDiff::compare(
        DiffInput {
            snapshot: 1,
            view: OutlineSelection::File(&before),
        },
        DiffInput {
            snapshot: 2,
            view: OutlineSelection::File(&after),
        },
        DiffOptions {
            docs: true,
            elements: 0,
            ..DiffOptions::default()
        },
        &[],
    )
    .unwrap();
    assert!(limited.before().files.is_empty());
    assert!(limited.before().span.is_some());
    let archive = codec.capture(ArchiveInput::OutlineDiff(&limited)).unwrap();
    assert_eq!(archive.records[0].type_name, "limited_elements");
    let old = archive.records[1].span.unwrap();
    assert_eq!(
        archive.files[old.file as usize].file_id,
        u64::MAX.to_string()
    );
    assert_eq!(archive.files[old.file as usize].text, None);
    assert_eq!(old.end, before.source().text().len() as u32);
    assert_eq!(archive.source_text(old), None);
    round_trip(&codec, &archive);
}

// @trace 3
/// 用真实注释索引核对重新关联，区分无归属、无投影、同范围异节点及异源。
#[test]
fn test_comment_round_trip_rejects_forged_owners_and_different_sources() {
    let raw = concat!(
        "//! crate documentation\r\n",
        "//@to_design: 留在原文\r\n\r\n",
        "//@to_design: 读取输入\r\n",
        "/// # 流程\r\n/// ``` mermaid\r\n/// A --> B\r\n/// ```\r\n",
        "fn decode() {}\r\nfn other() {}\r\n",
        "/// 属于另外一个真实函数\r\nfn third() {}\r\n",
    );
    let (parsed, outline, extraction) =
        comments::parse_views(source(BIG, 8, raw), EDITION, Default::default(), None);
    let codec = serializer();
    let detached = {
        let live = codec
            .capture(ArchiveInput::CommentExtraction(&extraction))
            .unwrap();
        round_trip(&codec, &live)
    };
    let index = extraction.index();
    let syntax = detached.bind_syntax(0, &parsed, index).unwrap();
    let projected = detached.bind_outline(0, &outline, index).unwrap();
    let item = |kind, type_name: &str| {
        detached
            .records
            .iter()
            .position(|row| row.kind == kind && row.type_name == type_name)
            .unwrap() as u32
    };
    let flow = item(RecordKind::Extracted, "mermaid");
    let inner = item(RecordKind::Comment, "inner_line_doc");
    let unattached = item(RecordKind::Extracted, "design");
    assert_eq!(
        field(&detached.records[flow as usize], "text"),
        &ArchiveValue::Text("A --> B".into())
    );
    assert_eq!(syntax.owner(flow).unwrap().unwrap().kind_name(), "FN");
    assert!(matches!(
        projected.owner(flow).unwrap().unwrap().name(),
        OutlineName::Named { text: "decode", .. }
    ));
    assert!(syntax.owner(unattached).unwrap().is_none());
    assert_eq!(
        syntax.owner(inner).unwrap().unwrap().kind_name(),
        "SOURCE_FILE"
    );
    assert!(matches!(projected.owner(inner), Err(ArchiveError::Projection(id)) if id == inner));
    assert!(matches!(syntax.owner(0), Err(ArchiveError::Record(0))));

    let wrong = ParsedFile::parse(source(BIG, 9, raw), EDITION);
    let wrong_index = CommentIndex::from_syntax(&wrong);
    assert!(matches!(
        detached.bind_syntax(0, &wrong, &wrong_index),
        Err(ArchiveError::Source(0))
    ));
    let wrong = ParsedFile::parse(source(BIG, 8, &raw.replace("decode", "change")), EDITION);
    let wrong_index = CommentIndex::from_syntax(&wrong);
    assert!(matches!(
        detached.bind_syntax(0, &wrong, &wrong_index),
        Err(ArchiveError::Source(0))
    ));
    let wrong = ParsedFile::parse(source(BIG, 8, raw), RustEdition::Rust2024);
    let wrong_index = CommentIndex::from_syntax(&wrong);
    assert!(matches!(
        detached.bind_syntax(0, &wrong, &wrong_index),
        Err(ArchiveError::Source(0))
    ));
    let reopened = ParsedFile::parse(source(BIG, 8, raw), EDITION);
    assert!(matches!(
        detached.bind_syntax(0, &reopened, index),
        Err(ArchiveError::Source(0))
    ));
    assert!(detached
        .bind_syntax(0, &reopened, &CommentIndex::from_syntax(&reopened))
        .is_ok());

    let mut forged = detached.clone();
    let third = forged
        .records
        .iter()
        .find(|r| {
            r.kind == RecordKind::Comment
                && r.span.is_some_and(|s| {
                    detached
                        .source_text(s)
                        .is_some_and(|text| text.contains("另外"))
                })
        })
        .unwrap()
        .owner
        .clone()
        .unwrap();
    forged.records[flow as usize].owner = Some(third);
    let forged = round_trip(&codec, &forged);
    assert!(
        matches!(forged.bind_syntax(0, &parsed, index).unwrap().owner(flow), Err(ArchiveError::Association(id)) if id == flow)
    );
    let mut forged = detached.clone();
    forged.records[flow as usize].owner.as_mut().unwrap().depth += 1;
    assert!(
        matches!(forged.bind_syntax(0, &parsed, index).unwrap().owner(flow), Err(ArchiveError::Association(id)) if id == flow)
    );
}

// @trace 4
/// 将目录的多个根、同一原文件的逻辑模块及实际外部库保存在可遍历结构中。
#[test]
fn test_directory_and_logical_archives_keep_path_resolution_and_dependencies() {
    let root = VirtualPath::new(u64::MAX, "src/lib.rs").unwrap();
    let child = VirtualPath::new(u64::MAX, "src/codec.rs").unwrap();
    let other = VirtualPath::new(BIG, "notes.txt").unwrap();
    let inventory = Arc::new(
        FileInventory::new(
            [(1, &root), (2, &child), (3, &other)].map(|(file_id, path)| InventoryEntry::File {
                path: path.clone(),
                file_id,
                rust: None,
            }),
            [
                VirtualPath::new(u64::MAX, "").unwrap(),
                VirtualPath::new(BIG, "").unwrap(),
            ],
        )
        .unwrap(),
    );
    let mut session = SourceSession::new(Arc::clone(&inventory), 8192);
    session
        .submit(
            FileVersion {
                file_id: 1,
                revision: BIG,
            },
            b"pub mod codec; mod absent; mod inline { fn nested() {} }".to_vec(),
        )
        .unwrap();
    let raw = session
        .submit(
            FileVersion {
                file_id: 2,
                revision: BIG,
            },
            b"use pkg::Type; pub fn run() {}".to_vec(),
        )
        .unwrap();
    session
        .begin(
            FileVersion {
                file_id: 2,
                revision: BIG + 1,
            },
            Some(40),
        )
        .unwrap();
    let outline = Arc::new(FileOutline::parse(raw, EDITION));
    let sources = ModuleSources::capture(&inventory, &session, [Arc::clone(&outline)]).unwrap();
    let config = [CfgSetting {
        name: "feature",
        value: Some("x"),
        enabled: true,
    }];
    let context = BuildContext {
        crate_instance_id: BIG,
        root: &root,
        edition: EDITION,
        target_triple: "app",
        compilation_mode: "library",
        cfg_source: "fixture",
        cfg_complete: true,
        cfg: &config,
        path_mappings: &[],
    };
    let budget = ModuleBudget {
        files: 4,
        nodes: NonZeroU32::new(8).unwrap(),
        candidates: 16,
    };
    let tree = ModuleTree::build(&sources, context, budget).unwrap();
    let twin = ModuleTree::build(&sources, context, budget).unwrap();
    let index = FileReferences::from_outline(&outline);
    let module = tree
        .root()
        .children()
        .find(|m| m.name() == Some("codec"))
        .unwrap();
    let bindings = [DependencyEvidence {
        module,
        reference: index.references().next().unwrap(),
        expansion: None,
        binding: ReferenceBinding::External(ExternalCrate::Package("pkg-id")),
        origin: "fixture",
    }];
    let dependencies = CrateDependencies::capture(
        &tree,
        &[],
        [&index],
        DependencyFacts {
            bindings: &bindings,
            ..DependencyFacts::default()
        },
    )
    .unwrap();
    let codec = serializer();
    let directory = codec
        .capture(ArchiveInput::Directory {
            directory: sources.directory(),
            edition: EDITION,
        })
        .unwrap();
    assert_eq!(directory.records[0].type_name, "directory_outline");
    assert_eq!(
        directory
            .records
            .iter()
            .filter(|r| r.parent == Some(0))
            .count(),
        2
    );
    assert!(directory
        .records
        .iter()
        .any(|r| r.type_name == "other_file" && r.name.as_deref() == Some("notes.txt")));
    let file = directory
        .records
        .iter()
        .find(|r| r.name.as_deref() == Some("codec.rs"))
        .unwrap();
    assert_eq!(
        field(file, "content"),
        &ArchiveValue::Text("Receiving".into())
    );
    assert_eq!(field(file, "expected_bytes"), &ArchiveValue::Count(40));
    round_trip(&codec, &directory);
    let notes = directory
        .records
        .iter()
        .position(|row| row.type_name == "other_file")
        .unwrap();
    let run = directory
        .records
        .iter()
        .position(|row| row.name.as_deref() == Some("run"))
        .unwrap();
    assert!(notes < run);
    let mut misplaced = directory.clone();
    misplaced.records[run].parent = Some(notes as u32);
    assert!(
        matches!(codec.encode(&misplaced), Err(CodecError::Archive(ArchiveError::Record(id))) if id == run as u32)
    );
    let mut misplaced = directory.clone();
    let range = directory.records[run].span.unwrap();
    misplaced.records[notes].fields.push(ArchiveField {
        name: "attributes".into(),
        value: ArchiveValue::Spans(vec![range]),
    });
    assert!(
        matches!(codec.encode(&misplaced), Err(CodecError::Archive(ArchiveError::Record(id))) if id == notes as u32)
    );
    let mut invalid_hint = directory.clone();
    invalid_hint.records[notes].fields.push(ArchiveField {
        name: "rust_hint".into(),
        value: ArchiveValue::Flag(true),
    });
    assert!(
        matches!(codec.encode(&invalid_hint), Err(CodecError::Archive(ArchiveError::Record(id))) if id == notes as u32)
    );
    let logical = codec
        .capture(ArchiveInput::Modules {
            tree: &tree,
            dependencies: Some(&dependencies),
        })
        .unwrap();
    assert_eq!(logical.files.len(), 2);
    assert!(logical
        .records
        .iter()
        .any(|r| r.kind == RecordKind::Dependency && r.name.as_deref() == Some("pkg-id")));
    let missing = logical
        .records
        .iter()
        .find(|r| r.kind == RecordKind::Module && r.name.as_deref() == Some("absent"))
        .unwrap();
    assert_eq!(
        field(missing, "resolution"),
        &ArchiveValue::Text("Missing".into())
    );
    let inline = logical
        .records
        .iter()
        .find(|r| r.kind == RecordKind::Module && r.name.as_deref() == Some("inline"))
        .unwrap();
    assert_eq!(
        field(inline, "file_record"),
        field(&logical.records[0], "file_record")
    );
    round_trip(&codec, &logical);
    let packet = codec.encode_transport(&logical).unwrap();
    assert_eq!(
        codec
            .decode_transport(&packet, Some(ArchiveKind::Outline))
            .unwrap(),
        logical
    );
    let mut wrong_file = logical.clone();
    let index = wrong_file
        .records
        .iter()
        .position(|row| row.kind == RecordKind::Module && row.name.as_deref() == Some("codec"))
        .unwrap();
    let latest = wrong_file.records[index]
        .fields
        .iter_mut()
        .find(|field| field.name == "latest_file")
        .unwrap();
    latest.value = ArchiveValue::Id("999".into());
    assert!(
        matches!(codec.encode(&wrong_file), Err(CodecError::Archive(ArchiveError::Record(id))) if id == index as u32)
    );
    assert_eq!(
        codec
            .capture(ArchiveInput::Modules {
                tree: &twin,
                dependencies: Some(&dependencies)
            })
            .err(),
        Some(ArchiveError::Dependencies)
    );
}

/// 同一份文件可以声明多次，且选中的路径可以只有清单（inventory）证据。
fn module_paths_fixture(files: u32) -> Archive {
    let path = |relative| VirtualPath::new(BIG, relative).unwrap();
    let root = path("src/lib.rs");
    let inventory = Arc::new(
        FileInventory::new(
            [
                (0, "src/lib.rs"),
                (u64::MAX, "src/shared.rs"),
                (BIG, "src/waiting.rs"),
                (3, "src/receiving.rs"),
                (4, "src/ambiguous.rs"),
                (5, "src/ambiguous/mod.rs"),
            ]
            .map(|(file_id, relative)| InventoryEntry::File {
                path: path(relative),
                file_id,
                rust: None,
            }),
            [path("")],
        )
        .unwrap(),
    );
    let mut session = SourceSession::new(Arc::clone(&inventory), 8192);
    let declarations = r#"
        #[path = "shared.rs"] mod left;
        #[path = "shared.rs"] mod right;
        mod waiting;
        mod receiving;
        mod ambiguous;
        #[cfg(inactive)] mod inline {}
        mod r#type {}
    "#;
    session
        .submit(
            FileVersion {
                file_id: 0,
                revision: 1,
            },
            declarations.as_bytes().to_vec(),
        )
        .unwrap();
    session
        .submit(
            FileVersion {
                file_id: u64::MAX,
                revision: BIG,
            },
            b"mod inner { pub fn run() {} }".to_vec(),
        )
        .unwrap();
    session
        .begin(
            FileVersion {
                file_id: 3,
                revision: BIG,
            },
            Some(16),
        )
        .unwrap();
    let sources = ModuleSources::capture(&inventory, &session, []).unwrap();
    let context = BuildContext {
        crate_instance_id: BIG,
        edition: EDITION,
        root: &root,
        target_triple: "x86_64-unknown-linux-gnu",
        compilation_mode: "library",
        cfg_source: "fixture",
        cfg_complete: true,
        cfg: &[],
        path_mappings: &[],
    };
    let budget = ModuleBudget {
        files,
        nodes: NonZeroU32::new(32).unwrap(),
        candidates: 64,
    };
    let tree = ModuleTree::build(&sources, context, budget).unwrap();
    serializer()
        .capture(ArchiveInput::Modules {
            tree: &tree,
            dependencies: None,
        })
        .unwrap()
}

// @trace 9
/// 查询同源视图的文件编号（file ID），验证独立解码后仍得到相同路径和模块记录（module record）。
#[test]
fn test_file_module_paths_preserve_aliases_after_round_trip() {
    let archive = module_paths_fixture(8);
    let source = source(u64::MAX, BIG, "mod inner { pub fn run() {} }");
    let parsed = ParsedFile::parse(source, EDITION);
    let outline = FileOutline::from_parsed(&parsed);
    let paths = archive
        .module_paths_for_file(parsed.key().version.file_id)
        .unwrap();
    let remote = round_trip(&serializer(), &archive);
    assert_eq!(
        paths,
        remote
            .module_paths_for_file(outline.key().version.file_id)
            .unwrap()
    );
    let expected: &[&[&str]] = &[
        &["left"],
        &["left", "inner"],
        &["right"],
        &["right", "inner"],
    ];
    assert_eq!(paths.len(), expected.len());
    let original = archive
        .files
        .iter()
        .find(|file| file.file_id == u64::MAX.to_string())
        .unwrap();
    for (path, &segments) in paths.iter().zip(expected) {
        assert_eq!(path.segments, segments);
        assert_eq!(path.file_path.root_id, BIG.to_string());
        assert_eq!(path.file_path.relative, "src/shared.rs");
        assert!(std::ptr::eq(
            path.file_path,
            original.path.as_ref().unwrap()
        ));
        let row = &archive.records[path.module_record as usize];
        assert_eq!(row.kind, RecordKind::Module);
        assert_eq!(row.name.as_deref(), segments.last().copied());
        assert!(std::ptr::eq(
            *path.segments.last().unwrap(),
            row.name.as_deref().unwrap()
        ));
    }
    assert!(paths
        .windows(2)
        .all(|pair| pair[0].module_record < pair[1].module_record));

    let root = archive.module_paths_for_file(0).unwrap();
    assert_eq!(root.len(), 3);
    assert_eq!(root[0].module_record, 0);
    assert!(root[0].segments.is_empty());
    assert_eq!(root[0].file_path.relative, "src/lib.rs");
    assert_eq!(root[1].segments, ["inline"]);
    assert_eq!(root[1].file_path, root[0].file_path);
    assert_eq!(root[2].segments, ["type"]);
}

// @trace 10
/// 内容待提交和解析预算耗尽时，按已选文件查询路径。仅有候选（candidate）时返回空。
#[test]
fn test_file_module_paths_include_selected_sources_without_definitions() {
    let archive = module_paths_fixture(8);
    let decoded = round_trip(&serializer(), &archive);
    for (file_id, name, relative) in [
        (BIG, "waiting", "src/waiting.rs"),
        (3, "receiving", "src/receiving.rs"),
    ] {
        let paths = archive.module_paths_for_file(file_id).unwrap();
        assert_eq!(paths, decoded.module_paths_for_file(file_id).unwrap());
        assert_eq!(paths.len(), 1);
        assert_eq!(paths[0].segments, [name]);
        assert_eq!(paths[0].file_path.relative, relative);
    }
    for file_id in [4, 5, 999] {
        assert!(decoded.module_paths_for_file(file_id).unwrap().is_empty());
    }

    let limited = module_paths_fixture(1);
    let decoded = round_trip(&serializer(), &limited);
    let paths = decoded.module_paths_for_file(u64::MAX).unwrap();
    assert_eq!(paths, limited.module_paths_for_file(u64::MAX).unwrap());
    assert_eq!(paths.len(), 1);
    assert_eq!(paths[0].segments, ["left"]);
    assert_eq!(paths[0].file_path.relative, "src/shared.rs");
    assert!(decoded
        .files
        .iter()
        .any(|file| file.file_id == u64::MAX.to_string() && file.path.is_none()));
}

// @trace 11
/// 不同视图、无效父项和矛盾的选中证据通过档案错误（archive error）明确报告。
#[test]
fn test_file_module_paths_reject_wrong_archives_and_inconsistent_evidence() {
    let parsed = ParsedFile::parse(source(0, 0, "fn run() {}"), EDITION);
    let syntax = serializer()
        .capture(ArchiveInput::Syntax(parsed.root()))
        .unwrap();
    let error = syntax.module_paths_for_file(0).unwrap_err();
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Kind(ArchiveKind::Syntax))
    );

    let outline = FileOutline::from_parsed(&parsed);
    let outline = serializer()
        .capture(ArchiveInput::FileOutline(&outline))
        .unwrap();
    let error = outline.module_paths_for_file(0).unwrap_err();
    assert_eq!(error.current_context(), &pi_result::ErrorKind::InvalidInput);
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Record(0))
    );

    let archive = module_paths_fixture(8);
    let mut wrong_root = archive.clone();
    let root_field = wrong_root
        .records
        .iter_mut()
        .find(|row| row.kind == RecordKind::Build)
        .unwrap()
        .fields
        .iter_mut()
        .find(|field| field.name == "root")
        .unwrap();
    let ArchiveValue::Path(root_path) = &mut root_field.value else {
        panic!("构建上下文（build context）根路径应为虚拟路径（virtual path）");
    };
    root_path.relative = "src/another.rs".into();
    let wrong_root = round_trip(&serializer(), &wrong_root);
    let error = wrong_root.module_paths_for_file(0).unwrap_err();
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Record(0))
    );

    // 档案（archive）的公开记录可直接组装。逻辑模块树的构建记录须直接归根。
    let mut wrong_build_parent = archive.clone();
    let candidate = wrong_build_parent
        .records
        .iter()
        .position(|row| row.kind == RecordKind::ModuleCandidate && row.parent == Some(0))
        .unwrap();
    let build = wrong_build_parent
        .records
        .iter()
        .position(|row| row.kind == RecordKind::Build)
        .unwrap();
    wrong_build_parent.records[candidate].kind = RecordKind::Side;
    wrong_build_parent.records[build].parent = Some(candidate as u32);
    let error = wrong_build_parent.module_paths_for_file(0).unwrap_err();
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Record(build as u32))
    );

    let mut wrong_version = archive.clone();
    wrong_version.version += 1;
    let error = wrong_version.module_paths_for_file(0).unwrap_err();
    assert_eq!(error.current_context(), &pi_result::ErrorKind::Unsupported);
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Version(wrong_version.version))
    );

    let mut wrong_parent = archive.clone();
    let left = archive.module_paths_for_file(u64::MAX).unwrap()[0].module_record;
    wrong_parent.records[left as usize].parent = Some(left);
    let error = wrong_parent.module_paths_for_file(u64::MAX).unwrap_err();
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Record(left))
    );

    let mut wrong_file = archive.clone();
    let file = wrong_file.records[left as usize]
        .fields
        .iter_mut()
        .find(|field| field.name == "file")
        .unwrap();
    file.value = ArchiveValue::File(u32::MAX);
    let error = wrong_file.module_paths_for_file(u64::MAX).unwrap_err();
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Record(left))
    );

    let mut wrong_candidate = archive.clone();
    let receiving = archive.module_paths_for_file(3).unwrap()[0].module_record;
    let candidate = wrong_candidate
        .records
        .iter_mut()
        .find(|row| {
            row.kind == RecordKind::ModuleCandidate
                && row.parent == Some(receiving)
                && row.fields.iter().any(|field| field.name == "file_id")
        })
        .unwrap();
    candidate
        .fields
        .iter_mut()
        .find(|field| field.name == "file_id")
        .unwrap()
        .value = ArchiveValue::Id("4".into());
    let error = wrong_candidate.module_paths_for_file(3).unwrap_err();
    assert_eq!(
        error.downcast_ref::<ArchiveError>(),
        Some(&ArchiveError::Record(receiving))
    );
}

// @trace 5
/// 在调用前和返回后核对坏输入、结构和字节限额。编解码器忽略错误也不能交付部分编码。
#[test]
fn test_an_invalid_archive_or_limited_codec_never_publishes_partial_output() {
    struct Overflow;
    impl Codec for Overflow {
        type Error = io::Error;
        fn encode(&self, _archive: &Archive, output: &mut dyn Write) -> Result<(), Self::Error> {
            output.write_all(b"ok")?;
            assert!(output.write_all(b"too long").is_err());
            Ok(())
        }
        fn decode(&self, _input: &[u8]) -> Result<Archive, Self::Error> {
            panic!("超限输入进入编解码器（codec）");
        }
    }

    let parsed = ParsedFile::parse(source(0, 0, "fn 左() {}"), EDITION);
    let codec = serializer();
    let archive = codec.capture(ArchiveInput::Syntax(parsed.root())).unwrap();
    let bytes = codec.encode(&archive).unwrap();
    let tagged = Arc::new(TaggedCodec::default());
    let narrow = Serializer::new(
        Arc::clone(&tagged),
        ArchiveLimits {
            entries: 1,
            ..ArchiveLimits::default()
        },
    );
    assert_eq!(
        narrow.capture(ArchiveInput::Syntax(parsed.root())).err(),
        Some(ArchiveError::Limit(ArchiveLimit::Entries))
    );
    assert!(matches!(
        narrow.encode(&archive),
        Err(CodecError::Archive(ArchiveError::Limit(
            ArchiveLimit::Entries
        )))
    ));
    assert_eq!(tagged.encodes.load(Ordering::Relaxed), 0);
    let narrow = Serializer::new(
        Arc::new(JsonCodec),
        ArchiveLimits {
            text_bytes: 1,
            ..ArchiveLimits::default()
        },
    );
    assert!(matches!(
        narrow.decode(&bytes, None),
        Err(CodecError::Archive(ArchiveError::Limit(
            ArchiveLimit::TextBytes
        )))
    ));
    let overflow = Serializer::new(
        Arc::new(Overflow),
        ArchiveLimits {
            encoded_bytes: 2,
            ..ArchiveLimits::default()
        },
    );
    assert!(matches!(
        overflow.encode(&archive),
        Err(CodecError::Archive(ArchiveError::Limit(
            ArchiveLimit::EncodedBytes
        )))
    ));
    assert!(matches!(
        overflow.decode(&bytes, None),
        Err(CodecError::Archive(ArchiveError::Limit(
            ArchiveLimit::EncodedBytes
        )))
    ));
    assert!(matches!(
        codec.decode(&bytes, Some(ArchiveKind::Outline)),
        Err(CodecError::Archive(ArchiveError::Kind(ArchiveKind::Syntax)))
    ));
    assert!(matches!(
        codec.decode(&bytes[..bytes.len() - 1], None),
        Err(CodecError::Codec(_))
    ));

    let mut tampered = archive.clone();
    tampered.version = 2;
    let mut raw = Vec::new();
    JsonCodec.encode(&tampered, &mut raw).unwrap();
    assert!(matches!(
        codec.decode(&raw, None),
        Err(CodecError::Archive(ArchiveError::Version(2)))
    ));
    tampered = archive.clone();
    tampered.records[1].parent = Some(1);
    assert!(matches!(
        codec.encode(&tampered),
        Err(CodecError::Archive(ArchiveError::Record(1)))
    ));
    tampered = archive.clone();
    tampered.files[0].revision = "00".into();
    assert!(matches!(
        codec.encode(&tampered),
        Err(CodecError::Archive(ArchiveError::File(0)))
    ));
    tampered = archive.clone();
    let span = ArchiveSpan {
        file: 0,
        start: 4,
        end: 5,
    };
    assert_eq!(tampered.source_text(span), None);
    tampered.records[1].span = Some(span);
    assert!(matches!(
        codec.encode(&tampered),
        Err(CodecError::Archive(ArchiveError::Record(1)))
    ));
}

// @trace 6
/// 原生线程（thread）中的两个持有器均使用同一不可克隆的实例。
#[cfg(not(target_arch = "wasm32"))]
#[test]
fn test_native_concurrent_codec_calls_share_the_injected_instance() {
    let parsed = ParsedFile::parse(source(0, 0, "fn run() {}"), EDITION);
    let codec = Arc::new(TaggedCodec::default());
    let handle = Serializer::new(Arc::clone(&codec), ArchiveLimits::default());
    let archive = handle.capture(ArchiveInput::Syntax(parsed.root())).unwrap();
    std::thread::scope(|scope| {
        for _ in 0..2 {
            let handle = handle.clone();
            let archive = &archive;
            let codec = &codec;
            scope.spawn(move || {
                assert!(Arc::ptr_eq(handle.codec(), codec));
                round_trip(&handle, archive);
            });
        }
    });
    assert_eq!(codec.encodes.load(Ordering::Relaxed), 2);
    assert_eq!(codec.decodes.load(Ordering::Relaxed), 2);
}

// @trace 7
/// 两端数值版本相同，也能读取真正报告无效属性（attribute）的那一侧原文。
#[test]
fn test_uncertain_module_attribute_retains_its_actual_side() {
    let root = VirtualPath::new(8, "src/lib.rs").unwrap();
    let inventory = Arc::new(
        FileInventory::new(
            [InventoryEntry::File {
                path: root.clone(),
                file_id: 1,
                rust: None,
            }],
            [VirtualPath::new(8, "").unwrap()],
        )
        .unwrap(),
    );
    let version = FileVersion {
        file_id: 1,
        revision: BIG,
    };
    let mut old = SourceSession::new(Arc::clone(&inventory), 1024);
    old.submit(version, b"mod blocked;\nfn kept() {}".to_vec())
        .unwrap();
    let mut new = SourceSession::new(Arc::clone(&inventory), 1024);
    new.submit(version, b"#[path] mod blocked;\nfn kept() {}".to_vec())
        .unwrap();
    let old_sources = ModuleSources::capture(&inventory, &old, []).unwrap();
    let new_sources = ModuleSources::capture(&inventory, &new, []).unwrap();
    let ctx = BuildContext {
        crate_instance_id: BIG,
        root: &root,
        edition: EDITION,
        target_triple: "test",
        compilation_mode: "library",
        cfg_source: "test",
        cfg_complete: true,
        cfg: &[],
        path_mappings: &[],
    };
    let budget = ModuleBudget {
        files: 8,
        nodes: NonZeroU32::new(8).unwrap(),
        candidates: 16,
    };
    let before = ModuleTree::build(&old_sources, ctx, budget).unwrap();
    let after = ModuleTree::build(&new_sources, ctx, budget).unwrap();
    let view = |tree| {
        OutlineSelection::Module(ModuleSelection {
            tree,
            target: "crate",
            configuration: "default",
            path: &[],
            descendants: true,
            dependencies: None,
        })
    };
    let diff = OutlineDiff::compare(
        DiffInput {
            snapshot: 1,
            view: view(&before),
        },
        DiffInput {
            snapshot: 2,
            view: view(&after),
        },
        DiffOptions::default(),
        &[],
    )
    .unwrap();
    let serializer = serializer();
    let archive = round_trip(
        &serializer,
        &serializer
            .capture(ArchiveInput::OutlineDiff(&diff))
            .unwrap(),
    );
    assert!(archive
        .records
        .iter()
        .any(|row| row.kind == RecordKind::Uncertain && row.type_name == "configuration"));
    let actual = archive
        .records
        .iter()
        .find(|row| {
            row.kind == RecordKind::Subject
                && row.name.as_deref() == Some("blocked")
                && row
                    .fields
                    .iter()
                    .any(|field| field.name == "resolution_span")
        })
        .unwrap();
    assert_eq!(field(actual, "side"), &ArchiveValue::Text("after".into()));
    let ArchiveValue::Span(at) = field(actual, "resolution_span") else {
        panic!("保留属性的原始位置")
    };
    assert_eq!(archive.source_text(*at), Some("#[path]"));
}

// @trace 8
/// 同一语法节点的两个实际注释组不可被当作一个提取组重新关联。
#[test]
fn test_rebound_extraction_checks_the_original_comment_group() {
    for raw in [
        "// alpha\n// beta\nfn target() {}",
        "/// alpha\n\n/// beta\nfn target() {}",
    ] {
        let (parsed, outline, extraction) = comments::parse_views(
            source(0, 0, raw),
            EDITION,
            Default::default(),
            Some(&mut |group| {
                let parts = group
                    .comments()
                    .map(|comment| comment.body_span())
                    .collect();
                Ok(CommentResponse::Applied {
                    captures: vec![CommentCapture {
                        category: "note".into(),
                        parts,
                        fields: Default::default(),
                    }],
                    diagnostics: Vec::new(),
                })
            }),
        );
        let codec = serializer();
        let mut archive = codec
            .capture(ArchiveInput::CommentExtraction(&extraction))
            .unwrap();
        let groups = archive
            .records
            .iter()
            .enumerate()
            .filter_map(|(index, row)| (row.kind == RecordKind::Extracted).then_some(index))
            .collect::<Vec<_>>();
        assert_eq!(groups.len(), 2);
        let first = groups[0];
        let second = archive.records[groups[1]].clone();
        assert_eq!(archive.records[first].owner, second.owner);
        assert!(archive.records[first].owner.is_some());
        for field in &mut archive.records[first].fields {
            match (&mut field.value, &field.name[..]) {
                (ArchiveValue::Spans(spans), "members" | "parts") => {
                    let ArchiveValue::Spans(extra) = self::field(&second, &field.name) else {
                        panic!("需要位置列表")
                    };
                    spans.extend_from_slice(extra);
                }
                (ArchiveValue::Text(text), "text") => {
                    let ArchiveValue::Text(second) = self::field(&second, "text") else {
                        panic!("需要正文")
                    };
                    text.push('\n');
                    text.push_str(second);
                }
                _ => {}
            }
        }
        let archive = round_trip(&codec, &archive);
        let syntax = archive.bind_syntax(0, &parsed, extraction.index()).unwrap();
        let outline = archive
            .bind_outline(0, &outline, extraction.index())
            .unwrap();
        assert!(
            matches!(syntax.owner(first as u32), Err(ArchiveError::Association(id)) if id == first as u32)
        );
        assert!(
            matches!(outline.owner(first as u32), Err(ArchiveError::Association(id)) if id == first as u32)
        );
    }
}
