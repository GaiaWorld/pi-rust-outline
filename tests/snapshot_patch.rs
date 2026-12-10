//! 从公开接口验证同文件快照（snapshot）的跨进程重放（replay）和编码大小。

#![cfg(feature = "json")]

use pi_result::{ErrorKind, Stage};
use pi_rust_outline::diff::{DiffInput, DiffOptions, DiffStatus, SyntaxDiff};
use pi_rust_outline::outline::FileOutline;
use pi_rust_outline::serialization::{
    Archive, ArchiveError, ArchiveInput, ArchiveKind, ArchiveLimit, ArchiveLimits, ArchiveValue,
    CompressLevel, JsonCodec, RecordKind, Serializer, SnapshotUpdate,
};
use pi_rust_outline::source::{FileVersion, SourceText};
use pi_rust_outline::syntax::{ParsedFile, RustEdition};
use std::sync::Arc;

fn parse(file_id: u64, revision: u64, text: &str) -> ParsedFile {
    let version = FileVersion { file_id, revision };
    let source = SourceText::from_bytes(version, text.as_bytes().to_vec(), 1_000_000).unwrap();
    ParsedFile::parse(Arc::new(source), RustEdition::Rust2021)
}

fn input<T>(snapshot: u64, view: T) -> DiffInput<T> {
    DiffInput { snapshot, view }
}

fn json() -> Serializer<JsonCodec> {
    Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default())
}

fn transport(
    sender: &Serializer<JsonCodec>,
    receiver: &Serializer<JsonCodec>,
    archive: &Archive,
) -> Archive {
    receiver
        .decode(&sender.encode(archive).unwrap(), Some(archive.kind))
        .unwrap()
}

fn updates(
    sender: &Serializer<JsonCodec>,
    before: &ParsedFile,
    after: &ParsedFile,
) -> [SnapshotUpdate; 2] {
    let before_outline = FileOutline::from_parsed(before);
    let after_outline = FileOutline::from_parsed(after);
    [
        sender
            .capture_syntax_update(input(10, before), input(20, after), DiffOptions::default())
            .unwrap(),
        sender
            .capture_outline_update(
                input(10, &before_outline),
                input(20, &after_outline),
                DiffOptions::default(),
                &[],
            )
            .unwrap(),
    ]
}

fn views(sender: &Serializer<JsonCodec>, parsed: &ParsedFile) -> [Archive; 2] {
    [
        sender.capture(ArchiveInput::Syntax(parsed.root())).unwrap(),
        sender
            .capture(ArchiveInput::FileOutline(&FileOutline::from_parsed(parsed)))
            .unwrap(),
    ]
}

/// `Serializer::encode_transport`、`encode_transport_with_compression` 和 `decode_transport`
/// 可还原两种快照（snapshot）并重放补丁（patch）。
#[test]
fn test_transport_preserves_syntax_and_outline_snapshot_replay() {
    let sender = json();
    let receiver = json();
    let text = format!(
        "{}pub fn read() -> u8 {{ 1 }}\r\n",
        "// 共享源码\r\n".repeat(256)
    );
    let before = parse(42, 1, &text);
    let after = parse(42, 2, &text.replace("{ 1 }", "{ 2 }"));
    let old_views = views(&sender, &before);
    let new_views = views(&sender, &after);

    for ((before, after), update) in old_views
        .iter()
        .zip(&new_views)
        .zip(updates(&sender, &before, &after))
    {
        let legacy = sender.encode(before).unwrap();
        let default_packet = sender.encode_transport(before).unwrap();
        let plain_packet = sender
            .encode_transport_with_compression(before, None)
            .unwrap();
        assert_eq!(
            default_packet,
            sender
                .encode_transport_with_compression(before, Some(CompressLevel::new(6).unwrap()),)
                .unwrap()
        );
        assert!(default_packet.len() < legacy.len());
        assert!(plain_packet.ends_with(&legacy));
        let restored = receiver
            .decode_transport(&default_packet, Some(before.kind))
            .unwrap();
        assert_eq!(restored, *before);
        assert_eq!(
            receiver.decode_transport(&plain_packet, None).unwrap(),
            restored
        );
        assert_eq!(receiver.decode(&legacy, None).unwrap(), restored);

        let packet = sender
            .encode_transport_with_compression(&update.patch, None)
            .unwrap();
        let patch = receiver
            .decode_transport(&packet, Some(update.patch.kind))
            .unwrap();
        assert_eq!(receiver.apply_patch(&restored, &patch).unwrap(), *after);
        let packet = sender.encode_transport(&update.patch).unwrap();
        assert_eq!(receiver.decode_transport(&packet, None).unwrap(), patch);
    }
}

/// `Serializer::encode_transport_with_compression` 和 `decode_transport` 返回格式（format）、
/// 解压及预算错误。
#[test]
fn test_transport_checks_headers_compressed_streams_and_limits() {
    let sender = json();
    let parsed = parse(
        42,
        1,
        &format!("{}fn read() {{}}\n", "/// 共享源码\n".repeat(256)),
    );
    let archive = views(&sender, &parsed).into_iter().nth(1).unwrap();
    let packet = sender.encode_transport(&archive).unwrap();
    for level in [0, 1, 9] {
        let packet = sender
            .encode_transport_with_compression(&archive, Some(CompressLevel::new(level).unwrap()))
            .unwrap();
        assert_eq!(packet[5], 1);
        assert_eq!(sender.decode_transport(&packet, None).unwrap(), archive);
    }
    assert_eq!(
        CompressLevel::new(10).unwrap_err().current_context(),
        &ErrorKind::InvalidInput
    );

    let error = |input: &[u8]| {
        *sender
            .decode_transport(input, None)
            .unwrap_err()
            .current_context()
    };
    assert_eq!(error(&packet[..3]), ErrorKind::Corrupted);
    let mut bad = packet.clone();
    bad[0] ^= 1;
    assert_eq!(error(&bad), ErrorKind::Corrupted);
    bad.clone_from(&packet);
    bad[4] = u8::MAX;
    assert_eq!(error(&bad), ErrorKind::Unsupported);
    bad.clone_from(&packet);
    bad[5] = u8::MAX;
    assert_eq!(error(&bad), ErrorKind::Unsupported);
    assert_eq!(error(&packet[..packet.len() - 1]), ErrorKind::Corrupted);
    bad.clone_from(&packet);
    bad.push(0);
    assert_eq!(error(&bad), ErrorKind::Corrupted);
    bad.clone_from(&packet);
    let crc = bad.len() - 8;
    bad[crc] ^= 1;
    assert_eq!(error(&bad), ErrorKind::Corrupted);

    let limited = Serializer::new(
        Arc::new(JsonCodec),
        ArchiveLimits {
            encoded_bytes: packet.len() as u32,
            ..ArchiveLimits::default()
        },
    );
    let mut oversized = packet.clone();
    oversized.push(0);
    for (bytes, stage) in [
        (&packet, "transport_decoded_json"),
        (&oversized, "transport_packet"),
    ] {
        let error = limited.decode_transport(bytes, None).unwrap_err();
        assert_eq!(error.current_context(), &ErrorKind::ResourceExhausted);
        assert_eq!(
            error.downcast_ref::<Stage>().map(|value| value.0),
            Some(stage)
        );
    }
    let error = limited.encode_transport(&archive).unwrap_err();
    assert_eq!(error.current_context(), &ErrorKind::ResourceExhausted);
    let exact = Serializer::new(
        Arc::new(JsonCodec),
        ArchiveLimits {
            encoded_bytes: sender.encode(&archive).unwrap().len() as u32,
            ..ArchiveLimits::default()
        },
    );
    assert_eq!(exact.decode_transport(&packet, None).unwrap(), archive);
    let error = exact
        .encode_transport_with_compression(&archive, None)
        .unwrap_err();
    assert_eq!(error.current_context(), &ErrorKind::ResourceExhausted);
    assert_eq!(
        error.downcast_ref::<Stage>().map(|stage| stage.0),
        Some("transport_packet")
    );
    assert!(sender
        .decode_transport(&packet, Some(ArchiveKind::Syntax))
        .is_err());
}

/// 分别回读两种补丁（patch），核对整份原文、层级、位置和语法诊断（syntax diagnostic）。
#[test]
fn test_remote_update_reproduces_both_views_with_diagnostics() {
    let sender = json();
    let receiver = json();
    let before = parse(
        u64::MAX,
        1,
        "\u{feff}//! 左\r\npub fn 左() { let a = 1; }\r\npub struct S;\r\n",
    );
    let after = parse(
        u64::MAX,
        (1 << 53) + 1,
        "\u{feff}//! 左\r\npub fn 右() { let a = ; }\r\npub struct S;\r\n",
    );
    assert!(!after.diagnostics().is_empty());
    let old_views = views(&sender, &before);
    let new_views = views(&sender, &after);
    for (((update, old), new), kind) in updates(&sender, &before, &after)
        .iter()
        .zip(old_views.iter())
        .zip(new_views.iter())
        .zip([ArchiveKind::SyntaxPatch, ArchiveKind::OutlinePatch])
    {
        assert_eq!(update.patch.kind, kind);
        assert!(update.diff.files.iter().all(|file| file.text.is_none()));
        let diff = transport(&sender, &receiver, &update.diff);
        assert_eq!(diff, update.diff);
        let patch = transport(&sender, &receiver, &update.patch);
        let old = transport(&sender, &receiver, old);
        assert_eq!(receiver.apply_patch(&old, &patch).unwrap(), *new);
        assert!(new
            .records
            .iter()
            .any(|row| row.kind == RecordKind::Diagnostic));
    }
}

/// 校验同修订无编辑、空文件、跨版本向后应用，以及不同文件不可共用补丁（patch）。
#[test]
fn test_equal_and_reverse_revisions_follow_file_identity() {
    let sender = json();
    let before = parse(7, 3, "");
    let after = parse(7, 18, "const 左: u8 = 4;\r\n");
    let old = views(&sender, &before);
    let new = views(&sender, &after);
    let equal = updates(&sender, &after, &after);
    let reverse = updates(&sender, &after, &before);
    for index in 0..2 {
        assert!(!equal[index]
            .diff
            .records
            .iter()
            .any(|row| row.kind == RecordKind::Change));
        assert_eq!(
            sender
                .apply_patch(&new[index], &equal[index].patch)
                .unwrap(),
            new[index]
        );
        assert_eq!(
            sender
                .apply_patch(&new[index], &reverse[index].patch)
                .unwrap(),
            old[index]
        );
    }

    let different_file = parse(8, 18, after.source().text());
    let forged_revision = parse(7, 18, "const 左: u8 = 8;\r\n");
    for invalid in [&different_file, &forged_revision] {
        let report = sender
            .capture_syntax_update(input(1, &after), input(2, invalid), DiffOptions::default())
            .unwrap_err();
        assert!(report.contains::<ArchiveError>());
    }

    let limited = sender
        .capture_syntax_update(
            input(1, &before),
            input(2, &after),
            DiffOptions {
                elements: 0,
                ..DiffOptions::default()
            },
        )
        .unwrap();
    let live = SyntaxDiff::compare(
        input(1, before.root()),
        input(2, after.root()),
        DiffOptions {
            elements: 0,
            ..DiffOptions::default()
        },
    );
    assert!(matches!(live.status(), DiffStatus::Limited(_)));
    assert_eq!(limited.diff.records[0].type_name, "limited_elements");
    assert_eq!(sender.apply_patch(&old[0], &limited.patch).unwrap(), new[0]);
}

/// 远端遇到文件、修订、视图或内容不一致时保留原快照（snapshot）。
#[test]
fn test_wrong_or_damaged_snapshot_is_rejected() {
    let serializer = json();
    let before = parse(1, 4, "fn value() -> u8 { 1 }");
    let after = parse(1, 5, "fn value() -> u8 { 2 }");
    let old = views(&serializer, &before);
    let [update, _] = updates(&serializer, &before, &after);
    for wrong in [
        views(&serializer, &parse(2, 4, before.source().text()))[0].clone(),
        views(&serializer, &parse(1, 3, before.source().text()))[0].clone(),
        views(&serializer, &parse(1, 4, "fn value() -> u8 { 8 }"))[0].clone(),
        old[1].clone(),
    ] {
        assert!(serializer
            .apply_patch(&wrong, &update.patch)
            .unwrap_err()
            .contains::<ArchiveError>());
    }
    let wrong_length = views(&serializer, &parse(1, 4, "fn value() -> u8 { 10 }"));
    let error = serializer
        .apply_patch(&wrong_length[0], &update.patch)
        .unwrap_err();
    assert!(matches!(
        error.downcast_ref::<ArchiveError>(),
        Some(ArchiveError::Source(0))
    ));
    assert_eq!(error.current_context().to_string(), "conflict");
    assert!(format!("{error:?}").contains("字节和"));

    let mut damaged = update.patch.clone();
    damaged.files.clear();
    assert!(serializer.encode(&damaged).is_err());
    assert!(serializer.apply_patch(&old[0], &damaged).is_err());
    assert_eq!(
        old[0].files[0].text.as_deref(),
        Some(before.source().text())
    );

    // 摘要文本合法，但补丁结果与接收时声明的目标内容不符。
    let mut damaged = update.patch.clone();
    let hash = damaged.records[0]
        .fields
        .iter_mut()
        .find(|field| field.name == "target_digest")
        .unwrap();
    hash.value = ArchiveValue::Text("0".repeat(64));
    let encoded = serializer.encode(&damaged).unwrap();
    let decoded = serializer
        .decode(&encoded, Some(ArchiveKind::SyntaxPatch))
        .unwrap();
    let error = serializer.apply_patch(&old[0], &decoded).unwrap_err();
    assert!(matches!(
        error.downcast_ref::<ArchiveError>(),
        Some(ArchiveError::Source(1))
    ));
}

/// 嵌套声明增删后完整重放，检查接收端的资源限制（resource limits）。
#[test]
fn test_nested_changes_restore_parent_records_and_respect_receiver_limits() {
    let sender = json();
    let before = parse(
        1,
        3,
        "mod m { struct Left { a: u8 } impl Left { fn old() {} } } fn tail() {}",
    );
    let after = parse(
        1, 5, "mod m { struct Left { b: u16, c: u8 } impl Left { fn new() {} fn more() {} } } fn tail() {}",
    );
    let old = views(&sender, &before);
    let new = views(&sender, &after);
    let receiver = Serializer::new(
        Arc::new(JsonCodec),
        ArchiveLimits {
            entries: 2,
            ..ArchiveLimits::default()
        },
    );

    for (index, update) in updates(&sender, &before, &after).iter().enumerate() {
        let patch = transport(&sender, &sender, &update.patch);
        assert_eq!(sender.apply_patch(&old[index], &patch).unwrap(), new[index]);
        let error = receiver.apply_patch(&old[index], &patch).unwrap_err();
        assert_eq!(
            error.downcast_ref::<ArchiveError>(),
            Some(&ArchiveError::Limit(ArchiveLimit::Entries))
        );
        assert_eq!(
            old[index].files[0].text.as_deref(),
            Some(before.source().text())
        );
    }
}

/// 超长行中的局部 UTF-8 编辑仍可重放，编码大小随局部改动变化。
#[test]
fn test_local_edit_in_long_line_keeps_the_patch_small() {
    let serializer = json();
    let old = format!("/*{}*/\nfn f() {{}}", "甲".repeat(80_000));
    let mut new = old.clone();
    new.replace_range(2 + 120_000..2 + 120_003, "乙");
    let before = parse(1, 1, &old);
    let after = parse(1, 2, &new);
    let bases = views(&serializer, &before);
    let targets = views(&serializer, &after);
    for (index, update) in updates(&serializer, &before, &after).iter().enumerate() {
        assert!(serializer.encode(&update.patch).unwrap().len() < 3000);
        assert_eq!(
            serializer
                .apply_patch(&bases[index], &update.patch)
                .unwrap(),
            targets[index]
        );
    }
}

/// 固定真实改动，增加未动声明，分别实测两类差异（diff）和补丁（patch）。
#[test]
fn test_small_edits_remain_small_with_more_unchanged_functions() {
    let serializer = json();
    let mut sizes = [[0; 4]; 3];
    for count in [64, 1024] {
        let text: String = (0..count)
            .map(|id| format!("pub fn item_{id:04}() -> u32 {{ 41 }}\n"))
            .collect();
        let single = text.replacen("{ 41 }", "{ 42 }", 1);
        let mut distant = single.clone();
        let last = distant.rfind("{ 41 }").unwrap() + 3;
        distant.replace_range(last..last + 1, "2");
        let head = format!("pub fn inserted() -> u32 {{ 20 }}\n{text}");
        let before = parse(1, 0, &text);
        let old = views(&serializer, &before);
        for (case, text) in [single, head, distant].iter().enumerate() {
            let after = parse(1, 1, text);
            let new = views(&serializer, &after);
            for (index, update) in updates(&serializer, &before, &after).iter().enumerate() {
                let diff_bytes = serializer.encode(&update.diff).unwrap().len();
                let patch_bytes = serializer.encode(&update.patch).unwrap().len();
                let snapshot_bytes = serializer.encode(&new[index]).unwrap().len();
                assert_eq!(
                    serializer.apply_patch(&old[index], &update.patch).unwrap(),
                    new[index]
                );
                if count == 64 {
                    sizes[case][index * 2] = diff_bytes;
                    sizes[case][index * 2 + 1] = patch_bytes;
                } else {
                    assert!(
                        diff_bytes <= sizes[case][index * 2] + 1024,
                        "{case} {index} {diff_bytes}"
                    );
                    assert!(
                        patch_bytes <= sizes[case][index * 2 + 1] + 1024,
                        "{case} {index} {patch_bytes}"
                    );
                    assert!(diff_bytes * 20 < snapshot_bytes && patch_bytes * 20 < snapshot_bytes);
                }
            }
        }
    }
}
