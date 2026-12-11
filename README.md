# pi-rust-outline

本库读取 Rust 源码，生成和比较具体语法树（CST）与模块大纲（module outline）。适合编辑器（editor）、源码浏览器（source browser）及文档工具（documentation tool）按原始位置展示语法、声明和注释（comment）。输入文件的内容、目录清单和构建配置由调用方提供。crate 和工作区（workspace）的目录及 Rust 文件结构可生成快照（snapshot）、差异（diff）和远端补丁（patch）。符号索引（symbol index）可跨模块和 crate 查询已解析的声明、引用及实现，并独立同步到远端。调用方负责读取文件、取得 Cargo 构建信息、收集宏展开（macro expansion）或名称解析（name resolution）结果。

本库使用 Rust 2021。已验证的工具链（toolchain）为 `rustc 1.99.0-nightly (eff8269f7)`。验证配置包括默认、`cargo`、`syntax`、`json,cargo`，以及 `json,cargo` 的发布构建（release build）。

| 目标三元组（target triple） | 已验证范围 |
| --- | --- |
| `x86_64-unknown-linux-gnu` | Linux 原生编译和运行 |
| `wasm32-unknown-unknown` | 交叉编译（cross-compilation），在浏览器专用工作线程（Dedicated Web Worker）运行 |
| `x86_64-linux-android` | 交叉编译（cross-compilation），在 Android 9 API 28 虚拟设备运行 |
| `x86_64-pc-windows-msvc` | 在 Windows `10.0.26300.0` 原生编译和运行，覆盖上述五组配置 |

本库目前未声明统一的最低支持 Rust 版本（MSRV）。开启 `syntax` 或 `json` 时，固定的解析器（parser）`ra_ap_syntax 0.0.369` 要求 Rust 1.98 或更新版本。传入 `RustEdition` 可分别选择 Rust 2015、2018、2021 或 2024 的解析规则。

## 使用前须了解的术语

- 文件版本（file version）用 `source::FileVersion` 表示，含文件标识（file ID）和修订号（revision）。调用方在自己的会话（session）内分配，两个值都可为零。同一身份对应同一份已完成源码。
- 源码文本（source text）用 `source::SourceText` 表示，保留全部原始字节，包括字节顺序标记（BOM）、CRLF 和解释器声明（shebang）。用 `version()` 取得文件版本（file version），用 `text()` 借用原文。
- 源码位置（source span）用 `source::SourceSpan` 表示，记录文件版本（file version）与原始 UTF-8 的起始字节（start byte）、结束字节（end byte）。两端位于字符边界，范围含起点、不含终点。
- 具体语法树（CST）保留语法节点和词元（token），适合精确读取位置和原文。单文件大纲（file outline）归纳声明，适合导航。目录大纲（directory outline）按文件路径浏览，逻辑模块树（logical module tree）按某个编译实例（crate instance）的实际模块关系浏览。同一文件可在不同编译实例中对应不同模块。

## Cargo 功能开关（feature）

| 配置 | 可用功能 |
| --- | --- |
| 默认，`pi-rust-outline = "0.1"` | 文件清单（inventory）、源码输入和文件内容提交（file content submission），无运行依赖（runtime dependency） |
| `cargo` | 从 Cargo 清单（Cargo manifest）字节识别目录角色，可独立启用 |
| `syntax` | 单文件解析（single-file parsing）、两种视图及其关联、目录大纲（directory outline）、逻辑模块树（logical module tree）、注释提取（comment extraction）、外部库依赖（external crate dependency）查询、快照（snapshot）、分页（pagination）、跨版本比较（diff）、单文件和模块树快照补丁（snapshot patch）、跨模块符号索引（symbol index）及其快照同步、字符图（text diagram）及自定义编解码器（codec） |
| `json` | 自动开启 `syntax`，增加基于 `serde_json` 的默认 JSON 编解码器（default JSON codec）和带 gzip 的档案传输 |

启用 `syntax` 时，在最终应用的 `Cargo.toml` 中使用以下配置。需要默认 JSON 编解码器（default JSON codec）时，将 `features = ["syntax"]` 改为 `features = ["json"]`。两者需要相同的追踪（tracing）及同步释放（synchronous drop）配置。

```toml
[dependencies]
pi-rust-outline = { version = "0.1", features = ["syntax"] }
tracing = { version = "0.1", default-features = false, features = ["max_level_off", "release_max_level_off"] }
```

这些追踪（tracing）设置使解析器（parser）在调试构建（debug build）和发布构建（release build）中都跳过追踪登记。同一依赖图（dependency graph）中使用同版 `tracing` 的其他代码也受过滤设置影响。请确保该版 `tracing` 未启用 `log` 或 `log-always` 日志桥接（log bridge）。用 `cargo tree -e features -i tracing` 查询实际启用的功能开关（feature）。

在最终应用的 `.cargo/config.toml` 中为实际构建的目标加入同步释放（synchronous drop）参数。按需保留下列目标，并把参数合入该目标已有的编译参数（rustflags）。

```toml
[target.x86_64-unknown-linux-gnu]
rustflags = ["--cfg", "no_salsa_async_drops"]

[target.x86_64-pc-windows-msvc]
rustflags = ["--cfg", "no_salsa_async_drops"]

[target.x86_64-linux-android]
rustflags = ["--cfg", "no_salsa_async_drops"]

[target.wasm32-unknown-unknown]
rustflags = ["--cfg", "no_salsa_async_drops"]
```

参数须同时到达本库和解析器（parser）依赖。在缺少该参数时，本库的解析模块（module）会报告编译错误。

生成启用 `syntax` 的文档时，也将 `--cfg no_salsa_async_drops` 合入 `RUSTDOCFLAGS`。

复制示例时，将所需配置加到调用方项目，再把生成文档里的代码放进 `src/main.rs`。从 Markdown 复制时跳过代码块中以 `# ` 开头的 Rustdoc 隐藏行（hidden line）。

要把本地符号索引（symbol index）发送给远端，或查看具体查询用法，可以直接打开这两个章节。[索引快照和补丁同步](#symbol-index-sync) · [常用查询](#symbol-index-query-reference)

## 登记和查询文件清单（inventory）

用根标识（root ID）和以 `/` 分段的 UTF-8 相对路径构造 `VirtualPath`。空路径表示该根。路径保留原始拼写，原生路径由调用方映射。遇到空路径段、`.`、`..` 或 NUL 时，`VirtualPathError::offset` 给出从零开始的原始字节偏移。

用 `InventoryEntry` 登记文件和空目录，构造时会自动补足祖先目录。文件的显式 Rust 标记优先，使用 `None` 时按文件名末段的小写 `.rs` 后缀判定。

`FileInventory::new` 可接收列齐范围（complete directory scope），每个范围覆盖一个已登记或自动补足的目录及其子树。完全一致的清单条目（inventory entry）合并。`InventoryError` 报告路径冲突、文件标识（file ID）冲突和无效的列齐范围（complete directory scope），并包含涉及的路径或标识。

`lookup` 返回已列出（listed）、确认缺失（missing）、未知（unknown）或未登记的根（outside roots）。`entries` 按根标识（root ID）和路径遍历（traversal）。可用同一文件标识（file ID）提交源码，并通过 `path_of` 反查路径。Rust 文件类别由显式标记或后缀决定。对内容的语法判断由解析结果（parse result）的诊断（diagnostic）提供。

```rust
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, InventoryLookup, VirtualPath};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let source_dir = VirtualPath::new(0, "src")?;
    let lib = VirtualPath::new(0, "src/lib.rs")?;
    // 调用方把自动补足的 src 目录作为列齐范围（complete directory scope）。
    let inventory = FileInventory::new(
        [InventoryEntry::File {
            path: lib.clone(),
            file_id: 1,
            rust: None,
        }],
        [source_dir],
    )?;

    assert_eq!(inventory.path_of(1), Some(&lib));
    assert!(matches!(
        inventory.lookup(&lib),
        InventoryLookup::Listed(entry) if entry.is_rust_source()
    ));
    // 列齐范围（complete directory scope）内的未登记路径可确认缺失。
    let missing = VirtualPath::new(0, "src/cache.rs")?;
    assert_eq!(inventory.lookup(&missing), InventoryLookup::Missing);
    Ok(())
}
```

## 接收源码

已经持有完整字节时，调用 `SourceText::from_bytes(version, bytes, byte_limit)`。该方法取得 `Vec<u8>` 的所有权（ownership），先校验字节上限（byte limit），再校验 UTF-8 编码（encoding）。字节上限（byte limit）为零时可以接收空文件。

分块接收时，先调用 `source::FileInput::begin` 并选择可选的声明长度（declared length）和字节上限（byte limit）。从偏移零开始，`push_chunk` 每次返回下一块的追加偏移。完全落在已接收范围内且字节相同的块可以重放（replay）。不同文件版本（file version）各自建立接收对象，可交错提交。用 `version()` 查询文件版本（file version），用 `received_bytes()` 查询当前长度。

若 `finish` 返回尚未收齐（incomplete），可补块后重试。长度符合后，无论编码（encoding）校验成功或失败，接收对象都进入已结束（closed）状态。调用方可以释放（drop）接收对象，中止本次接收。

源码输入错误（source input error）用 `source::SourceInputError` 分类。非预期偏移（unexpected offset）给出下一块新增内容的起点，重放冲突（replay conflict）给出首个不同的字节。超过字节上限（byte limit exceeded）、超过声明长度（declared length exceeded）或内存预留失败（allocation failed）时保留此前收到的字节。无效 UTF-8（invalid UTF-8）用 `valid_up_to` 标出起始偏移，`error_len` 为 `None` 表示文件尾处字符不完整。

### 源码文件编码及加载错误

按 Rust 的源码输入规则提交 UTF-8 字节。文件可带一个开头的 UTF-8 字节顺序标记（BOM），换行可用 LF、CRLF 或两者混合。字节上限包含 BOM 和实际换行字节。`SourceText::text()` 借用全部原始内容，适合用原始字节位置跳转和核对快照（snapshot）。[Rust 源码输入格式](https://doc.rust-lang.org/reference/input-format.html)

UTF-16、GBK、GB2312 等文件应先在调用方转换为 UTF-8。加载入口按 UTF-8 校验字节。整文件提交或分块收齐后，非法编码在进入语法解析前返回 `SourceInputError::InvalidUtf8`。例如 UTF-16LE 的开头字节 `FF FE` 会在偏移 `0` 失败。缺少编码信息时，能通过 UTF-8 检查的字节按 UTF-8 解释。

```rust
use pi_rust_outline::source::{FileVersion, SourceInputError, SourceText};

fn main() -> Result<(), SourceInputError> {
    let version = FileVersion { file_id: 1, revision: 0 };
    let raw = "\u{feff}pub fn read() {}\r\n";
    let source = SourceText::from_bytes(version, raw.as_bytes().to_vec(), 128)?;
    assert_eq!(source.text(), raw);

    let utf16 = FileVersion { file_id: 2, revision: 0 };
    let bytes = vec![0xff, 0xfe, b'f', 0];
    let error = SourceText::from_bytes(utf16, bytes, 128)
        .err()
        .expect("UTF-16LE 的 BOM 无法通过 UTF-8 检查");
    assert_eq!(error, SourceInputError::InvalidUtf8 {
        valid_up_to: 0,
        error_len: Some(1),
    });
    eprintln!("{error}");
    Ok(())
}
```

## 按位置读取源码

`SourceText::span` 校验范围和两个 UTF-8 字符边界，支持文件尾的空范围。在 `SourceSpan` 上用 `version()`、`start_byte()` 和 `end_byte()` 读取身份和端点。用 `SourceText::slice` 从同一文件版本（file version）借用这个范围的原文。范围无效或版本不符时会得到 `None`。

下面把 8 字节的 `"// 中\r\n"` 从第 4 字节偏移处切成两块。在第二块到达前，`finish` 会报告尚未收齐（incomplete）。收齐后用 `[3, 6)` 读取“中”。

```rust
use pi_rust_outline::source::{FileInput, FileVersion, SourceInputError};

fn main() -> Result<(), SourceInputError> {
    let version = FileVersion {
        file_id: 1,
        revision: 0,
    };
    let bytes = "// 中\r\n".as_bytes();
    let mut input = FileInput::begin(version, Some(8), 8)?;

    // 这一块在 UTF-8 字符“中”的内部结束。
    let next_offset = input.push_chunk(0, &bytes[..4])?;
    assert_eq!(
        input.finish().err(),
        Some(SourceInputError::Incomplete {
            expected_bytes: 8,
            received_bytes: 4,
        }),
    );

    // 用上一块返回的偏移继续接收，再借用源码位置（source span）对应的文本。
    input.push_chunk(next_offset, &bytes[next_offset as usize..])?;
    let source = input.finish()?;
    let span = source.span(3, 6).expect("“中”在原文中的字节范围");
    assert_eq!(source.slice(span), Some("中"));
    Ok(())
}
```

## 成组输入（batch input）的文件内容提交（file content submission）

`submission::SourceSession::new` 使用文件清单（inventory）与每个文件版本（file version）的字节上限（byte limit）建立输入会话（input session）。用 `inventory` 借用同一份文件清单（inventory）。`submit` 提交完整字节。分块时用 `begin` 开始，`push_chunk` 提交包括末块在内的字节，`finish` 确认文件尾（EOF）。同一版本的新增块按偏移连续提交，库根（crate root）、子模块（submodule）和不同工作区（workspace）成员的文件可交错接收。`submit` 和 `finish` 在校验通过时发布并返回共享的源码文本（source text）`Arc<SourceText>`。

新修订号（revision）按各文件独立递增。`content` 按文件标识（file ID）取得文件内容（file content），可查看最新的文件内容状态（file content status）和最近成功的源码文本（source text）。未登记或非 Rust 的文件返回 `None`。尚未收齐时可在同版补块，无效 UTF-8（invalid UTF-8）提供原始字节偏移。宿主（host）可对首版、新版或同版活动接收调用 `mark_unavailable` 保存不可用原因。编码失败或标记不可用后，重新提交须使用更高修订号（revision）。用 `Arc::clone` 可以在释放输入会话（input session）后继续持有已发布的原文。

```rust
use std::sync::Arc;

use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
use pi_rust_outline::source::FileVersion;
use pi_rust_outline::submission::{FileContentStatus, SourceSession};

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let lib = FileVersion { file_id: 1, revision: 0 };
    let codec = FileVersion { file_id: 2, revision: 0 };
    let inventory = FileInventory::new(
        [
            InventoryEntry::File {
                path: VirtualPath::new(0, "src/lib.rs")?,
                file_id: lib.file_id,
                rust: None,
            },
            InventoryEntry::File {
                path: VirtualPath::new(0, "src/codec.rs")?,
                file_id: codec.file_id,
                rust: None,
            },
        ],
        [],
    )?;
    let mut session = SourceSession::new(Arc::new(inventory), 1024);

    // 库根已开始接收时，另一个文件可提交完整内容并先发布。
    session.begin(lib, Some(10))?;
    let offset = session.push_chunk(lib, 0, b"mod ")?;
    let codec_source = session.submit(codec, b"pub fn encode() {}".to_vec())?;
    assert_eq!(codec_source.text(), "pub fn encode() {}");
    // 提交库根的末块后，以 finish 确认文件尾（EOF）。
    assert_eq!(session.push_chunk(lib, offset, b"codec;")?, 10);
    let lib_source = session.finish(lib)?;

    let lib_content = session.content(lib.file_id).expect("库根在清单内");
    assert_eq!(lib_content.latest, FileContentStatus::Published { version: lib });
    assert!(Arc::ptr_eq(lib_content.published.expect("库根已发布"), &lib_source));
    Ok(())
}
```

## 读取单文件语法树和诊断

使用 `syntax::ParsedFile::parse` 解析已完成且通过 UTF-8 检查的源码文本（source text）。直接构造的 `SourceText` 用 `Arc::new` 共享。`SourceSession::submit` 和 `finish` 已返回 `Arc<SourceText>`，可直接传入解析入口，需要继续持有时用 `Arc::clone` 共享。传入具体 Rust 版本（edition），然后用 `key()` 读取组合后的解析键（parse key）。

用 `root()` 读具体语法树（CST）的文件根，`children()` 按源码顺序遍历直接子元素，`is_token()` 区分词元（token）与节点（node）。通过 `span()` 和 `source().slice(span)` 读原文。语法诊断（syntax diagnostic）由 `diagnostics()` 随树一起提供，位置是原始 UTF-8 的字节范围。无可用位置的诊断仍有消息。

### 解析带 BOM 和 CRLF 的文件

`ParsedFile::parse` 在词法分析（lexing）前从解析输入移除开头的一个 BOM，并把每对原始 CRLF 转为 LF 一次。多行字符串和反斜杠续行（line continuation）按同一规则解析。语法树的词元、注释及诊断仍指向原始字节。`CR CR LF` 会保留首个 CR，字面量中的非法裸回车（bare CR）仍会报告。有效 UTF-8 含有语法错误时，调用方可同时读取语法树和诊断。[Rust 换行规则](https://doc.rust-lang.org/reference/input-format.html#crlf-normalization)

```rust
# #[cfg(feature = "syntax")]
fn main() {
    use pi_rust_outline::source::{FileVersion, SourceText};
    use pi_rust_outline::syntax::{ParsedFile, RustEdition};
    use std::sync::Arc;

    let version = FileVersion { file_id: 3, revision: 0 };
    let raw = "\u{feff}pub const SHADER: &str = \"void main() {\r\n    中;\r\n}\";\r\n";
    let source = SourceText::from_bytes(version, raw.as_bytes().to_vec(), 256).unwrap();
    let parsed = ParsedFile::parse(Arc::new(source), RustEdition::Rust2021);
    assert!(parsed.diagnostics().is_empty());
    let original_range = parsed.root().span().unwrap();
    assert_eq!(parsed.source().slice(original_range), Some(raw));

    let bad = "\u{feff}pub const SHADER: &str = r#\"中\r字\"#;\r\n";
    let version = FileVersion { revision: 1, ..version };
    let source = SourceText::from_bytes(version, bad.as_bytes().to_vec(), 256).unwrap();
    let parsed = ParsedFile::parse(Arc::new(source), RustEdition::Rust2021);
    let offset = bad.find('\r').unwrap() as u32;
    let span = parsed.source().span(offset, offset + 1);
    assert!(parsed.diagnostics().iter().any(|diagnostic| diagnostic.span() == span));
    assert_eq!(parsed.source().slice(span.unwrap()), Some("\r"));
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

以下示例从同一份解析结果（parse result）读取具体语法树（CST）和可恢复语法错误的诊断（syntax diagnostic）。

```rust
# #[cfg(feature = "syntax")]
use std::sync::Arc;
# #[cfg(feature = "syntax")]
use pi_rust_outline::source::{FileVersion, SourceInputError, SourceText};
# #[cfg(feature = "syntax")]
use pi_rust_outline::syntax::{ParsedFile, RustEdition};

# #[cfg(feature = "syntax")]
fn main() -> Result<(), SourceInputError> {
    let text = "fn broken() { let _ =; }\nfn after() {}\n";
    let version = FileVersion {
        file_id: 1,
        revision: 0,
    };
    let source = SourceText::from_bytes(version, text.as_bytes().to_vec(), 1024)?;
    let parsed = ParsedFile::parse(Arc::new(source), RustEdition::Rust2021);

    // 语法错误可以与可读的具体语法树（CST）共存。
    let root = parsed.root();
    for element in root.children() {
        if let Some(original) = element.span().and_then(|span| parsed.source().slice(span)) {
            println!("{} {}", element.kind_name(), original);
        }
    }
    for diagnostic in parsed.diagnostics() {
        println!("{:?} {}", diagnostic.span(), diagnostic.message());
    }
    Ok(())
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

## 单文件大纲（file outline）与按需定位（on-demand lookup）

只有源码时，使用 `outline::FileOutline::parse(source, edition)`。已有 `ParsedFile` 时，使用 `FileOutline::from_parsed(&parsed)` 复用同次解析。单文件大纲（file outline）共享原文，独立保存声明摘要和同次语法诊断（syntax diagnostic）的副本。释放原解析结果（parse result）后，仍可遍历（traversal）并读取语法诊断（syntax diagnostic）。

用 `roots()` 读取顶层的大纲条目（outline node），或用 `nodes()` 按源码顺序读取全部。`children()`、`descendants()` 和 `parent()` 访问词法归属。名称、显式属性（attribute）、可见性（visibility）、签名（signature）和主体（body）的源码位置（source span）可供 `outline.source().slice(span)` 读取原文。含语法错误时，可读取已经确认的大纲条目（outline node）和 `diagnostics()`。

用 `node.index()` 读取条目在所属 `FileOutline` 中从零开始的索引（index）。这个值与 `outline.nodes().enumerate()` 的序号一致，适用范围为这份大纲。

需要查看具体语法树（CST）中的对应节点时，调用 `node.syntax(&parsed)`。两边须有相同的解析键（parse key），并共享同一个 `SourceText` 对象。成功返回的语法元素（syntax element）借用传入的解析结果（parse result），请在取得它的线程读取。手边只有单文件大纲（file outline）时，可用 `outline.parse_syntax()` 按同一份原文和 Rust 版本（edition）显式重建，再复用返回的 `ParsedFile`。

按需定位（on-demand lookup）失败会返回大纲关联错误（outline link error）。`ParseKeyMismatch` 表示文件版本（file version）或 Rust 版本（edition）不同，`SourceMismatch` 表示解析键（parse key）相同而源码文本（source text）是不同对象，`NodeUnavailable` 表示有效非空位置或确切语法节点无法确认。

```rust
# #[cfg(feature = "syntax")]
use std::sync::Arc;
# #[cfg(feature = "syntax")]
use pi_rust_outline::outline::{FileOutline, ModuleForm, OutlineLinkError, OutlineNodeKind};
# #[cfg(feature = "syntax")]
use pi_rust_outline::source::{FileVersion, SourceText};
# #[cfg(feature = "syntax")]
use pi_rust_outline::syntax::{ParsedFile, RustEdition};

# #[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let version = FileVersion {
        file_id: 2,
        revision: 0,
    };
    let bytes = "mod 数据;\nfn broken() { let _ =; }".as_bytes().to_vec();
    let source = Arc::new(SourceText::from_bytes(version, bytes, 1024)?);
    let parsed = ParsedFile::parse(Arc::clone(&source), RustEdition::Rust2021);
    let outline = FileOutline::from_parsed(&parsed);
    let module = outline.roots().next().expect("顶层模块");

    assert_eq!(module.index(), 0);
    assert!(matches!(
        module.kind(),
        OutlineNodeKind::Module(ModuleForm::OutOfLine)
    ));
    let element = module.syntax(&parsed)?;
    assert_eq!(element.span(), module.span());
    assert_eq!(
        element.span().and_then(|span| outline.source().slice(span)),
        Some("mod 数据;"),
    );
    assert!(!outline.diagnostics().is_empty());
    let other = ParsedFile::parse(source, RustEdition::Rust2018);
    assert!(matches!(
        module.syntax(&other),
        Err(OutlineLinkError::ParseKeyMismatch { .. })
    ));
    Ok(())
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

文件顶层的 `{ mod nested; }` 则是语法恢复（error recovery）的例子。解析器（parser）保留花括号及内部模块时，单文件大纲（file outline）将 `nested` 留在该块下，并保留语法诊断（syntax diagnostic）。对这个块按需定位（on-demand lookup）会取得原 `ERROR` 节点。

## 目录大纲（directory outline）

在启用 `syntax` 的构建中，`directory::DirectoryOutline::capture` 从同一份文件清单（inventory）及输入会话（input session）捕获目录和文件状态。用 `roots` 和 `node` 找到目录或文件，再用目录大纲条目（directory outline node）的 `parent`、`children`、`descendants` 遍历（traversal）。Rust 文件的 `content` 读取捕获时的状态和最近成功发布的源码，目录和其他文件返回 `None`。

可传入空集合先浏览清单。附入单文件大纲（file outline）时，使用会话最近成功发布的同一份源码对象创建大纲。每个文件可提供不同 Rust 版本（edition）的各一份，`file_outline` 借用所选的原大纲。

清单对象不同会在开始迭代（iteration）前返回 `DirectoryOutlineError::InventoryMismatch`。大纲缺少已发布源码、源码对象不同或解析键（parse key）重复时，分别返回 `NoPublishedSource`、`SourceMismatch` 或 `DuplicateOutline`。调用方可按错误修正输入后重新捕获。

```rust
# #[cfg(feature = "syntax")]
use std::sync::Arc;

# #[cfg(feature = "syntax")]
use pi_rust_outline::directory::DirectoryOutline;
# #[cfg(feature = "syntax")]
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
# #[cfg(feature = "syntax")]
use pi_rust_outline::outline::FileOutline;
# #[cfg(feature = "syntax")]
use pi_rust_outline::source::FileVersion;
# #[cfg(feature = "syntax")]
use pi_rust_outline::submission::{FileContentStatus, SourceSession};
# #[cfg(feature = "syntax")]
use pi_rust_outline::syntax::RustEdition;

# #[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let path = VirtualPath::new(0, "src/lib.rs")?;
    let version = FileVersion { file_id: 1, revision: 0 };
    let inventory = Arc::new(FileInventory::new(
        [InventoryEntry::File {
            path: path.clone(),
            file_id: version.file_id,
            rust: None,
        }],
        [],
    )?);
    let mut session = SourceSession::new(Arc::clone(&inventory), 1024);
    let source = session.submit(version, b"pub fn run() {}".to_vec())?;
    let file_outline = Arc::new(FileOutline::parse(source, RustEdition::Rust2021));
    let directory = DirectoryOutline::capture(&inventory, &session, [Arc::clone(&file_outline)])?;

    // 会话可继续接收新版，目录大纲仍可读取捕获时的已发布版本。
    let next = FileVersion { file_id: version.file_id, revision: 1 };
    session.begin(next, None)?;
    let node = directory.node(&path).expect("文件已在清单登记");
    assert_eq!(
        node.content().expect("这是登记的 Rust 文件").latest,
        FileContentStatus::Published { version },
    );
    assert!(Arc::ptr_eq(
        node.file_outline(RustEdition::Rust2021).expect("已提供单文件大纲"),
        &file_outline,
    ));
    Ok(())
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

## 逻辑模块树（logical module tree）

启用 `syntax` 功能开关（feature）后，提交清单、根文件及其余已知 Rust 源码。直接用已有配置填写 `BuildContext` 即可。与 Cargo 集成的调用方可从 `cargo metadata` 的目标信息读取 `src_path` 和 `edition`，再传入当前编译的 `cfg`。若 `cfg_complete` 为 `false`，尚缺条件事实的模块可保持待定。每个编译实例（crate instance）指定自己的根、目标三元组（target triple）、Rust 版本（edition）和条件配置。同一会话（session）可登记来自多个工作区（workspace）成员的文件，文件内容可先后或交错到达。

用 `ModuleSources::capture` 在同一份清单和会话上捕获模块源码（module sources）。同一份捕获可供多个编译实例（crate instance）使用。模块实例（module instance）的 `declaration` 指向原声明，`definition` 指向可用定义的单文件大纲和原文位置。用 `resolution` 区分已经解析、等待清单、等待源码、确认缺失或路径冲突。用 `activity` 查询条件激活状态，用 `limit_reached` 查询本次构建预算（budget）是否提前结束。

```rust
# #[cfg(feature = "syntax")]
use std::{num::NonZeroU32, sync::Arc};

# #[cfg(feature = "syntax")]
use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
# #[cfg(feature = "syntax")]
use pi_rust_outline::module_tree::{BuildContext, ModuleBudget, ModuleSources, ModuleTree};
# #[cfg(feature = "syntax")]
use pi_rust_outline::source::FileVersion;
# #[cfg(feature = "syntax")]
use pi_rust_outline::submission::SourceSession;
# #[cfg(feature = "syntax")]
use pi_rust_outline::syntax::RustEdition;

# #[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let root = VirtualPath::new(0, "src/lib.rs")?;
    let inventory = Arc::new(FileInventory::new(
        [
            InventoryEntry::File { path: root.clone(), file_id: 1, rust: None },
            InventoryEntry::File {
                path: VirtualPath::new(0, "src/decoder.rs")?,
                file_id: 2,
                rust: None,
            },
        ],
        [VirtualPath::new(0, "src")?],
    )?);
    let mut session = SourceSession::new(Arc::clone(&inventory), 1024);
    // 先发布子文件也可解析跨文件声明。
    session.submit(FileVersion { file_id: 2, revision: 0 }, b"pub fn decode() {}".to_vec())?;
    session.submit(FileVersion { file_id: 1, revision: 0 }, b"mod decoder;".to_vec())?;
    let sources = ModuleSources::capture(&inventory, &session, [])?;
    let tree = ModuleTree::build(&sources, BuildContext {
        crate_instance_id: 1,
        root: &root,
        edition: RustEdition::Rust2021,
        target_triple: "x86_64-unknown-linux-gnu",
        compilation_mode: "library",
        cfg_source: "调用方输入",
        cfg_complete: false,
        cfg: &[],
        path_mappings: &[],
    }, ModuleBudget {
        files: 8,
        nodes: NonZeroU32::new(32).expect("节点预算至少为一"),
        candidates: 16,
    })?;
    let module = tree.root().children().next().expect("外置模块");
    let definition = module.definition().expect("在子文件中找到的定义");
    assert_eq!(module.name(), Some("decoder"));
    assert_eq!(module.declaration().unwrap().span().unwrap().version().file_id, 1);
    assert_eq!(definition.span.version().file_id, 2);
    assert_eq!(definition.outline.key().version, definition.span.version());
    Ok(())
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

## 注释（comment）的读取、同步验证及提取

### 从大纲条目（outline node）读取注释

启用 `syntax` 后，从 `outline.nodes()` 或 `node.children()` 取得的条目都可以用 `node.comments()` 读取确切归属该条目的注释。注释在构建 `FileOutline` 时从同次具体语法树（CST）绑定，按原文顺序返回。没有归属该条目的注释时，返回空迭代器（iterator）。`raw()` 和 `span()` 给出完整词元（token）的原文和位置，`body()` 和 `body_span()` 给出正文和位置。两段文本都从共享的 `SourceText` 借用。

```rust
# #[cfg(feature = "syntax")]
fn main() {
    use pi_rust_outline::{
        outline::FileOutline,
        source::{FileVersion, SourceText},
        syntax::RustEdition,
    };
    use std::sync::Arc;

    let bytes = "/// 读取输入\nfn read() {}\nfn plain() {}\n".as_bytes().to_vec();
    let source = SourceText::from_bytes(FileVersion { file_id: 1, revision: 0 }, bytes, 1024).unwrap();
    let outline = FileOutline::parse(Arc::new(source), RustEdition::Rust2021);
    let mut nodes = outline.nodes();
    let read = nodes.next().unwrap();
    let comment = read.comments().next().unwrap();
    assert_eq!(comment.raw(), "/// 读取输入");
    assert_eq!(outline.source().slice(comment.span()), Some(comment.raw()));
    assert_eq!(outline.source().slice(comment.body_span()), Some(" 读取输入"));
    assert_eq!(nodes.next().unwrap().comments().len(), 0);
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

用注释索引（comment index）遍历整个文件的注释，包括文件根的注释和未确认归属的词元。`CommentIndex::from_syntax` 从已有解析结果取得索引，`CommentIndex::from_outline` 按大纲的原文重新解析并建立索引。`for_outline` 和 `for_syntax` 可用索引查询确切归属，`owner()` 可从一条注释定位其归属。

### 同步提取及验证

`comments::parse_syntax`、`parse_outline` 或 `parse_views` 可在生成选定视图时同步提取注释。

默认提取 `//@to_design` 的同行正文，以及归属可确认的 Rust 文档注释中显式闭合的顶层 Mermaid 围栏（fenced code block）。符合紧邻规则的设计标记可关联类型或函数，独立设计标记也可保留提取结果。用 `runs` 读取未闭合围栏的位置。

用 `CommentOptions` 设置内置规则和资源预算（budget）。可在生成视图时传入同步回调（callback），也可在已有索引上调用 `extract`，用 `CommentSelection` 验证选定的注释。每次回调接收一组符合 Rust 规则的注释，可返回所选正文范围、自定义字段、诊断（diagnostic）或停止请求。每个范围须落在选中组内的一条注释正文中。用 `runs` 查看无效返回、回调错误及跳过原因。返回错误或无效范围时不提交该组结果。

```rust
# #[cfg(feature = "syntax")]
use pi_rust_outline::{
    comments::{parse_views, CommentCapture, CommentGroup, CommentOptions, CommentResponse, ExtractedKind},
    source::{FileVersion, SourceText},
    syntax::RustEdition,
};
# #[cfg(feature = "syntax")]
use std::sync::Arc;
# #[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    let text = concat!(
        "//@to_design: 先检查输入\n",
        "/// # 流程\n",
        "/// ``` mermaid\n",
        "/// flowchart LR\n",
        "/// A --> B\n",
        "/// ```\n",
        "fn decode() {}\n",
    );
    let bytes = text.as_bytes().to_vec();
    let source = Arc::new(SourceText::from_bytes(FileVersion { file_id: 1, revision: 0 }, bytes, 1024)?);

    // 此回调提取自定义标题，正文由原始字节范围指定。
    let mut capture_section = |group: CommentGroup<'_>| {
        let heading = group.comments().find(|comment| comment.body().trim() == "# 流程");
        Ok(match heading {
            Some(comment) => CommentResponse::Applied {
                captures: vec![CommentCapture {
                    category: "section".into(),
                    parts: vec![comment.body_span()],
                    fields: Default::default(),
                }],
                diagnostics: vec![],
            },
            None => CommentResponse::NotApplicable,
        })
    };
    let (parsed, outline, extracted) = parse_views(
        source, RustEdition::Rust2021, CommentOptions::default(), Some(&mut capture_section),
    );
    let function = outline.roots().next().expect("函数条目");
    assert!(function.comments().any(|comment| comment.raw() == "/// ``` mermaid"));
    let records = extracted.for_outline(&function)?.collect::<Vec<_>>();
    let design = records.iter().find(|item| item.kind() == &ExtractedKind::Design).expect("设计说明");
    assert_eq!(design.text(), "先检查输入");
    assert!(records.iter().any(|item| {
        item.kind() == &ExtractedKind::Mermaid && item.text() == "flowchart LR\nA --> B"
    }));
    assert!(records.iter().any(|item| {
        matches!(item.kind(), ExtractedKind::Custom(category) if category == "section")
            && item.text().trim() == "# 流程"
    }));
    let syntax = design.owner().expect("相邻声明").syntax(&parsed)?;
    assert_eq!(syntax.kind_name(), "FN");
    assert_eq!(extracted.for_syntax(&syntax)?.count(), records.len());
    Ok(())
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

原文位置以 UTF-8 字节计。对不同原文对象或 Rust 版本（edition）的视图使用归属位置会得到定位错误。提取结果独立持有一份只读注释索引（comment index），查询过程中无需再次执行回调。

## 查源码引用（source reference）和外部库依赖（external crate dependency）

从 `FileReferences` 按源码顺序取得本文件引用，也可用同源语法元素或大纲条目收窄查询。导入别名（alias）、组导入、类型、表达式、属性及宏调用都使用原始字节位置。路径是否指向外部库由调用方提供的名称绑定（name binding）决定。

```rust
# #[cfg(feature = "syntax")]
fn main() -> Result<(), pi_rust_outline::source::SourceInputError> {
    use pi_rust_outline::dependencies::{FileReferences, ReferenceKind};
    use pi_rust_outline::source::{FileVersion, SourceText};
    use pi_rust_outline::syntax::{ParsedFile, RustEdition};
    use std::sync::Arc;

    let text = b"pub use external_pkg::Item as LocalName;";
    let source = Arc::new(SourceText::from_bytes(
        FileVersion { file_id: 7, revision: 1 }, text.to_vec(), 1024,
    )?);
    let parsed = ParsedFile::parse(source, RustEdition::Rust2021);
    let references = FileReferences::from_syntax(&parsed);
    let entry = references.references().next().unwrap();
    assert_eq!(entry.kind(), ReferenceKind::Use { reexport: true, glob: false });
    assert_eq!(references.source().slice(entry.head().unwrap()), Some("external_pkg"));
    assert_eq!(references.source().slice(entry.alias().unwrap()), Some("LocalName"));
    assert_eq!(entry.syntax(&parsed).unwrap().kind_name(), "USE_TREE");
    Ok(())
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

针对 `ModuleTree` 调用 `CrateDependencies::capture` 可补充 Cargo 声明、宿主确认的绑定、检查范围和生成源码（generated source）。用于捕获的索引要从当前目录捕获中最近成功发布的同一份 Rust 原文和相同 Rust 版本（edition）建立。提交绑定时使用当前树的模块实例，以及交给捕获的同一 `FileReferences` 对象中的引用。给生成片段提交绑定时还要传入对应的原调用。`references` 读取模块自己的源码引用，`external_crates` 及 `references_to` 查询实际确认的外部库。某个宏或属性尚未提供生成资料时，`expansion` 会返回 `Ok(None)`。若需索引生成的表达式，可用 `FileReferences::from_fragment` 保留其在原生成文件中的位置。

确认关系只适用于当前树中已激活且解析完成的模块实例（module instance）。查询传入其他树、未能使用的模块或不属于该模块的引用时，返回相应的 `DependencyError`。合格的引用尚无绑定时，`binding` 返回 `Ok(None)`。捕获结果借用树、声明、索引和证据中的原文。可把同一树的证据交给 `TextDiagram::modules` 或 `ArchiveInput::Modules`，随逻辑模块显示或保存已确认的外部库。

```rust
# #[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use pi_rust_outline::dependencies::{
        CargoDependency, CrateDependencies, DependencyEvidence, DependencyFacts, DependencyKind,
        ExternalCrate, FileReferences, ReferenceBinding,
    };
    use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
    use pi_rust_outline::module_tree::{BuildContext, ModuleBudget, ModuleSources, ModuleTree};
    use pi_rust_outline::source::FileVersion;
    use pi_rust_outline::submission::SourceSession;
    use pi_rust_outline::syntax::RustEdition;
    use std::{num::NonZeroU32, sync::Arc};

    let root = VirtualPath::new(0, "src/lib.rs")?;
    let inventory = Arc::new(FileInventory::new(
        [InventoryEntry::File { path: root.clone(), file_id: 1, rust: None }],
        [],
    )?);
    let mut session = SourceSession::new(Arc::clone(&inventory), 1024);
    session.submit(
        FileVersion { file_id: 1, revision: 0 },
        b"pub use external_pkg::Item;".to_vec(),
    )?;
    let sources = ModuleSources::capture(&inventory, &session, [])?;
    let tree = ModuleTree::build(
        &sources,
        BuildContext {
            crate_instance_id: 1,
            root: &root,
            edition: RustEdition::Rust2021,
            target_triple: "x86_64-unknown-linux-gnu",
            compilation_mode: "library",
            cfg_source: "调用方输入",
            cfg_complete: true,
            cfg: &[],
            path_mappings: &[],
        },
        ModuleBudget { files: 8, nodes: NonZeroU32::new(32).unwrap(), candidates: 16 },
    )?;
    let module = tree.root();
    let definition = module.definition().expect("库根源码已发布");
    let references = FileReferences::from_outline(definition.outline);
    let reference = references.references().next().expect("重导出引用");
    let package_id = "external_pkg 0.1.0";
    let external = ExternalCrate::Package(package_id);
    let declarations = [CargoDependency {
        package: "external_pkg",
        alias: "external_pkg",
        package_id: Some(package_id),
        target: None,
        source: None,
        kind: DependencyKind::Normal,
    }];

    // 调用方从编译记录确认这条引用的实际绑定。
    let bindings = [DependencyEvidence {
        module,
        reference,
        expansion: None,
        binding: ReferenceBinding::External(external),
        origin: "宿主编译记录",
    }];
    let deps = CrateDependencies::capture(&tree, &declarations, [&references], DependencyFacts {
        bindings: &bindings,
        ..DependencyFacts::default()
    })?;
    assert_eq!(deps.declarations()[0].package_id, Some(package_id));
    assert_eq!(deps.references_to(module, external)?.count(), 1);
    Ok(())
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

## 读取快照（snapshot）和分页（pagination）

使用 `views::ViewSnapshot::capture` 保留当前目录和文件状态。可为所需文件请求具体语法树（CST）、单文件大纲（file outline）或二者。`CacheBudget` 限制保留的文件与 Rust 版本（edition）组合数及总原文字节。传入前一次快照（snapshot）时，同一原文对象和同一 Rust 版本的视图可以共享。未保留的视图可传字节上限按需重建，用 `details` 从大纲条目取得同源语法节点。在取得语法元素（syntax element）及其遍历（traversal）的线程读取它们。

`views::syntax_walk` 从所选语法元素开始按先序（preorder）读取，可直接遍历，或交给 `Pages` 限制每页条数。大纲的迭代器（iterator）也可交给 `Pages`。同步停止回调（callback）返回 `true` 时，本页以 `Cancelled` 返回并保留已取得的内容。可继续请求下一页。满页可能恰好到末尾，再读取一页即可确认 `Complete`。

```rust
# #[cfg(feature = "syntax")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use pi_rust_outline::inventory::{FileInventory, InventoryEntry, VirtualPath};
    use pi_rust_outline::source::FileVersion;
    use pi_rust_outline::submission::SourceSession;
    use pi_rust_outline::syntax::RustEdition;
    use pi_rust_outline::views::{
        syntax_walk, CacheBudget, PageStatus, Pages, RetainedViews, ViewRequest, ViewSnapshot,
    };
    use std::{num::NonZeroUsize, sync::Arc};

    let version = FileVersion { file_id: 1, revision: 0 };
    let edition = RustEdition::Rust2021;
    let inventory = Arc::new(FileInventory::new(
        [InventoryEntry::File {
            path: VirtualPath::new(0, "src/lib.rs")?,
            file_id: version.file_id,
            rust: None,
        }],
        [],
    )?);
    let mut session = SourceSession::new(Arc::clone(&inventory), 1024);
    session.submit(version, b"fn run() {}".to_vec())?;
    let snapshot = ViewSnapshot::capture(
        1, &inventory, &session, None,
        &[ViewRequest { file_id: version.file_id, edition, views: RetainedViews::Both }],
        CacheBudget { files: 1, source_bytes: 1024 },
    )?;
    let file = snapshot.syntax(version.file_id, edition, 1024)?;
    let outline = snapshot.outline(version.file_id, edition, 1024)?;
    assert_eq!(outline.roots().count(), 1);

    let mut pages = Pages::new(syntax_walk(file.root()));
    let limit = NonZeroUsize::new(2).unwrap();
    let first = pages.next_page(limit, None);
    assert_eq!(first.status, PageStatus::Full);
    assert_eq!(first.items[0].0, 0); // 所选根的相对深度。
    assert_eq!(first.items[1].0, 1);
    let stopped = pages.next_page(limit, Some(&mut || true));
    assert_eq!(stopped.status, PageStatus::Cancelled);
    assert!(stopped.items.is_empty());
    assert!(!pages.next_page(limit, None).items.is_empty());
    Ok(())
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

## 跨版本比较（diff）

在 `diff::DiffInput` 中显式指定旧、新两端的快照（snapshot）标识和选区。快照标识由调用方分配。文件标识（file ID）与修订号（revision）随原文保存在两端。每次比较独立，可从历史中任取两份选区兼容的视图。为多份文件分别维护各自的修订号，再按需要选择每份文件的比较端点。也可显式配对两份不同的文件，结果各侧保留各自的文件版本（file version）。逻辑模块树（logical module tree）的比较还会核对逻辑路径、递归范围与实际构建配置。

用 `SyntaxDiff::compare` 比较具体语法树（CST）或词元（token），用 `OutlineDiff::compare` 比较文件、条目或实际构建中的逻辑模块。语法比较默认包含空白与注释，大纲比较默认关注声明。用 `status` 区分完整、部分和受预算（budget）限制的结果。部分结果仍可读取已确认的变化，待定范围和候选可从 `Change::uncertainty` 读取。[远端读取示例](#remote-diff)

### 比较一个文件并在本地重放文本编辑（text edit）

启用 `syntax`。用 `TextPatch::between` 从两份源码取得至多一处 UTF-8 替换。`edit()` 给出旧字节范围和替换文本，原文相同时返回 `None`。用 `apply` 传入创建补丁时的同一个旧 `SourceText` 对象及输出字节上限，得到新版 `String`。旧对象不同会得到 `DiffError::TextBase`，新版超出上限会得到 `DiffError::TextLimit`。两处离得远的修改可能落在同一替换范围。

```rust
# #[cfg(feature = "syntax")]
fn main() {
    use pi_rust_outline::diff::{DiffInput, DiffOptions, OutlineDiff, OutlineSelection, SyntaxDiff, TextPatch};
    use pi_rust_outline::outline::FileOutline;
    use pi_rust_outline::source::{FileVersion, SourceText};
    use pi_rust_outline::syntax::{ParsedFile, RustEdition};
    use std::sync::Arc;

    let parse = |revision, text: &str| {
        let version = FileVersion { file_id: 1, revision };
        let source = SourceText::from_bytes(version, text.as_bytes().to_vec(), 1024).unwrap();
        ParsedFile::parse(Arc::new(source), RustEdition::Rust2021)
    };
    let before = parse(0, "fn answer() -> i32 { 41 }");
    let after = parse(1, "fn answer() -> i32 { 42 }");
    let syntax = SyntaxDiff::compare(
        DiffInput { snapshot: 1, view: before.root() },
        DiffInput { snapshot: 2, view: after.root() },
        DiffOptions::default(),
    );
    let before_outline = FileOutline::from_parsed(&before);
    let after_outline = FileOutline::from_parsed(&after);
    let outline = OutlineDiff::compare(
        DiffInput { snapshot: 1, view: OutlineSelection::File(&before_outline) },
        DiffInput { snapshot: 2, view: OutlineSelection::File(&after_outline) },
        DiffOptions::default(),
        &[],
    ).unwrap();
    // 函数主体发生变化，函数声明保持一致。
    assert!(!syntax.changes().is_empty());
    assert!(outline.changes().is_empty());
    let patch = TextPatch::between(before.source(), after.source());
    assert_eq!(patch.apply(before.source(), 1024).unwrap(), after.source().text());
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

### 从差异（diff）定位到具体语法树（CST）和单文件大纲（file outline）

启用 `syntax`。每条 `Change` 的 `before`、`after` 保存能确认的旧、新端实体。新增时从新端定位，删除时从旧端定位，待定变化的两侧都可能为空。`ChangeKind::Replaced` 可能定位到整个选区。用 `ChangeSubject::span` 和 `DiffSide::files` 确认原文件版本（file version），再在该侧的具体语法树（CST）或单文件大纲（file outline）中查找。编辑器（editor）若使用行列或 UTF-16 坐标，请从对应版本的原文换算 UTF-8 字节范围。

语法元素按同侧范围和语法种类查找。大纲条目可按范围、名称及声明种类查找。找到条目后，用 `OutlineNode::syntax` 取得同源语法节点（syntax node）。该调用核验解析键（parse key）及原文对象。如下例同时定位函数体中的词元（token）与签名发生变化的声明。

```rust
# #[cfg(feature = "syntax")]
fn main() {
    use pi_rust_outline::{
        diff::{ChangeField, DiffInput, DiffOptions, OutlineDiff, OutlineSelection, SyntaxDiff},
        outline::{FileOutline, OutlineName, OutlineNodeKind},
        source::{FileVersion, SourceText},
        syntax::{ParsedFile, RustEdition},
        views::syntax_walk,
    };
    use std::{ptr, sync::Arc};

    let parse = |revision, text: &str| {
        let version = FileVersion { file_id: 7, revision };
        let source = SourceText::from_bytes(version, text.as_bytes().to_vec(), 1024).unwrap();
        ParsedFile::parse(Arc::new(source), RustEdition::Rust2021)
    };
    let before = parse(1, "fn 左() -> u32 { 41 }\n");
    let after = parse(2, "fn 左() -> u64 { 42 }\n");
    let syntax = SyntaxDiff::compare(
        DiffInput { snapshot: 10, view: before.root() },
        DiffInput { snapshot: 20, view: after.root() },
        DiffOptions::default(),
    );
    let token_change = syntax.changes().iter().find(|change| {
        change.after.as_ref().and_then(|subject| subject.span)
            .and_then(|span| after.source().slice(span)) == Some("42")
    }).unwrap();
    for (parsed, side, subject, text) in [
        (&before, syntax.before(), token_change.before.as_ref().unwrap(), "41"),
        (&after, syntax.after(), token_change.after.as_ref().unwrap(), "42"),
    ] {
        assert!(ptr::eq(side.files[0].source, parsed.source()));
        assert_eq!(side.files[0].edition, parsed.key().edition);
        let span = subject.span.unwrap();
        let mut hits = syntax_walk(parsed.root()).map(|(_, element)| element).filter(|element| {
            element.span() == Some(span) && element.kind_name() == subject.kind
        });
        assert!(hits.next().unwrap().is_token());
        assert!(hits.next().is_none());
        assert_eq!(parsed.source().slice(span), Some(text));
    }

    let old_outline = FileOutline::from_parsed(&before);
    let new_outline = FileOutline::from_parsed(&after);
    let outline = OutlineDiff::compare(
        DiffInput { snapshot: 10, view: OutlineSelection::File(&old_outline) },
        DiffInput { snapshot: 20, view: OutlineSelection::File(&new_outline) },
        DiffOptions::default(),
        &[],
    ).unwrap();
    let declaration = outline.changes().iter().find(|change| {
        change.fields.contains(&ChangeField::Signature)
    }).unwrap();
    for (file, parsed, side, subject) in [
        (&old_outline, &before, outline.before(), declaration.before.as_ref().unwrap()),
        (&new_outline, &after, outline.after(), declaration.after.as_ref().unwrap()),
    ] {
        assert!(ptr::eq(side.files[0].source, file.source()));
        assert_eq!(side.files[0].edition, file.key().edition);
        let span = subject.span.unwrap();
        let mut hits = file.nodes().filter(|node| {
            node.span() == Some(span) && matches!(node.kind(), OutlineNodeKind::Function) &&
                matches!(node.name(), OutlineName::Named { text, .. } if Some(text) == subject.name)
        });
        let item = hits.next().unwrap();
        assert!(hits.next().is_none());
        let element = item.syntax(parsed).unwrap();
        assert_eq!(element.kind_name(), "FN");
        assert_eq!(element.span(), Some(span));
    }
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

示例选用两侧都有唯一匹配的变化。遇到空位置、同一范围内的多个候选或待定的语法恢复（error recovery），界面可显示已知源码位置和候选，等能够唯一确认后再跳到节点。单文件大纲（file outline）按声明组织。函数体词元（token）的变化可定位到具体语法树（CST），需要显示所属声明时可查找包围它的最内层大纲条目。比较逻辑模块时，定义位置（`definition`）可指向另一个文件，须按其版本查找。连续显示大量变化时，可为每份实际视图一次性按范围、种类建立查找索引（index）。

## 输出字符图（text diagram）

打开 `syntax` 后，用 `DiagramRoot::Node` 选取单个元素，用 `DiagramRoot::Subtree` 选取子树。可按顺序组合不相邻的选区。`TextDiagram::file_outline` 输出完整单文件大纲（file outline），`directory` 按所选 Rust 版本（edition）显示目录条目与已捕获声明，`modules` 可显示选定的逻辑模块及同树的外部库依赖（external crate dependency）证据。

用 `DiagramDetail::Structure` 显示主要结构，`Positions` 增加原始字节位置，`Full` 增加适用的词元（token）、签名（signature）或诊断（diagnostic）。每次可选择 ASCII 或 UTF-8，并限制深度、元素、行数及输出字节。结果按完整行返回，每行以 LF 结束。用 `limit()` 读取限制原因。

```rust
# #[cfg(feature = "syntax")]
fn main() {
    use pi_rust_outline::diagram::{DiagramDetail, DiagramOptions, DiagramRoot, DiagramStyle, TextDiagram};
    use pi_rust_outline::outline::FileOutline;
    use pi_rust_outline::source::{FileVersion, SourceText};
    use pi_rust_outline::syntax::{ParsedFile, RustEdition};
    use std::sync::Arc;

    let bytes = b"mod cache { pub fn clear() {} } fn setup() {}".to_vec();
    let source = SourceText::from_bytes(FileVersion { file_id: 1, revision: 0 }, bytes, 1024).unwrap();
    let parsed = ParsedFile::parse(Arc::new(source), RustEdition::Rust2021);
    let root = parsed.root();
    let module = root.children().find(|node| node.kind_name() == "MODULE").unwrap();
    let diagram = TextDiagram::syntax(
        [DiagramRoot::Subtree(module)],
        DiagramOptions { style: DiagramStyle::Ascii, ..DiagramOptions::default() },
    );
    assert!(diagram.text().contains("MODULE"));
    assert_eq!(diagram.limit(), None);

    let outline = FileOutline::from_parsed(&parsed);
    let module = outline.roots().next().unwrap();
    let row = TextDiagram::outline(
        [DiagramRoot::Node(module)],
        DiagramOptions { detail: DiagramDetail::Positions, ..DiagramOptions::default() },
    );
    assert!(row.text().contains("cache"));
    assert_eq!(row.text().lines().count(), 1);
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

## 保存与读取便携档案（archive）

启用 `syntax` 后，`Serializer::capture` 从 `ArchiveInput` 选择语法树、大纲、各自的比较结果或注释提取（comment extraction），得到可独立持有的档案（archive）。启用 `json` 后可用 `Serializer::new(Arc::new(JsonCodec), limits)` 读写 UTF-8 JSON。原位置以 UTF-8 字节表示，64 位标识和修订号采用十进制字符串。

可实现线程安全的 `Codec`，将同一 `Arc<C>` 传给 `Serializer::new`。克隆（clone）持有器（serializer）仍共享实际编解码器（codec），两种操作可能被并发调用。`encode` 将已校验的档案写给有上限的写入器（writer），`decode` 返回档案供本库核验。`ArchiveLimits` 约束编码输入与输出字节、档案条目和包含原文的独立文本总字节。自定义实现负责自身的解码分配，`CodecError` 区分档案校验与编解码错误。

回读注释档案后，用 `Archive::bind_syntax` 或 `Archive::bind_outline` 传入文件表下标、实际视图及其同源注释索引（comment index）。再用 `owner` 按记录下标定位原归属。无归属时得到 `Ok(None)`，已有归属但没有对应大纲条目时得到 `ArchiveError::Projection`。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        comments::{parse_views, CommentOptions},
        outline::OutlineName,
        serialization::{
            Archive, ArchiveInput, ArchiveKind, ArchiveLimits, Codec, JsonCodec, RecordKind, Serializer,
        },
        source::{FileVersion, SourceText},
        syntax::RustEdition,
    };
    use std::{
        io,
        sync::{atomic::{AtomicUsize, Ordering}, Arc},
    };

    // 以默认 JSON 编解码器（default JSON codec）演示如何注入可跨线程共享的实例。
    struct CountingJson(AtomicUsize);
    impl Codec for CountingJson {
        type Error = <JsonCodec as Codec>::Error;

        fn encode(&self, archive: &Archive, output: &mut dyn io::Write) -> Result<(), Self::Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            JsonCodec.encode(archive, output)
        }

        fn decode(&self, input: &[u8]) -> Result<Archive, Self::Error> {
            self.0.fetch_add(1, Ordering::Relaxed);
            JsonCodec.decode(input)
        }
    }

    let source = SourceText::from_bytes(
        FileVersion { file_id: u64::MAX, revision: 1 },
        "//@to_design: 先检查输入\npub fn run() {}\n".as_bytes().to_vec(),
        1024,
    ).unwrap();
    let (parsed, outline, extraction) = parse_views(
        Arc::new(source), RustEdition::Rust2021, CommentOptions::default(), None,
    );
    let codec = Arc::new(CountingJson(AtomicUsize::new(0)));
    let serializer = Serializer::new(Arc::clone(&codec), ArchiveLimits::default());
    let archive = serializer.capture(ArchiveInput::CommentExtraction(&extraction)).unwrap();
    let bytes = serializer.encode(&archive).unwrap();
    let decoded = serializer.clone().decode(&bytes, Some(ArchiveKind::CommentExtraction)).unwrap();
    assert_eq!(decoded.files[0].file_id, u64::MAX.to_string());
    assert_eq!(codec.0.load(Ordering::Relaxed), 2);

    let index = extraction.index();
    let item = decoded.records.iter().position(|row| row.kind == RecordKind::Extracted).unwrap();
    let item = u32::try_from(item).unwrap();
    let syntax = decoded.bind_syntax(0, &parsed, index).unwrap();
    let projected = decoded.bind_outline(0, &outline, index).unwrap();
    assert_eq!(syntax.owner(item).unwrap().unwrap().kind_name(), "FN");
    assert!(matches!(
        projected.owner(item).unwrap().unwrap().name(),
        OutlineName::Named { text: "run", .. }
    ));
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

<a id="archive-module-paths"></a>

### 按文件标识查询模块路径（module path）

`Archive::module_paths_for_file` 在 `ArchiveInput::Modules` 捕获的档案（archive）上查询。调用方可直接传入语法树（syntax tree）或单文件大纲（file outline）的 `key().version.file_id`。同一档案正确编解码后，相同的文件标识会得到相同的查询结果。自定义编解码器可在 `syntax` 下使用，以下示例选用 `json`。

结果依模块记录顺序返回。同一个文件可能定义多个模块实例（module instance），也可能只有一条路径或没有匹配。已选中但仍在等待源码的模块也可查询。根模块（root module）的 `segments` 为空，`["net", "codec"]` 可显示为 `crate::net::codec`。模块名沿用 `ModuleNode::name` 的规范化形式，例如源码中的 `r#type` 对应 `"type"`。生成 Rust 源码时可通过模块记录查看原声明。

`file_path` 和 `segments` 中的名称都借用档案，随该档案的借用有效。`file_path` 提供虚拟根标识和相对路径，`module_record` 可在本档案的 `records` 中读取模块详情。查询错误通过 `pi_result` 返回并保留 `ArchiveError`。构建上下文（build context）或模块归属变化时，用新捕获的模块档案查询新的关系。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        inventory::{FileInventory, InventoryEntry, VirtualPath},
        module_tree::{BuildContext, ModuleBudget, ModuleSources, ModuleTree},
        outline::FileOutline,
        serialization::{ArchiveInput, ArchiveKind, ArchiveLimits, JsonCodec, Serializer},
        source::FileVersion,
        submission::SourceSession,
        syntax::{ParsedFile, RustEdition},
    };
    use std::{num::NonZeroU32, sync::Arc};

    let root = VirtualPath::new(0, "src/lib.rs").unwrap();
    let shared = VirtualPath::new(0, "src/shared.rs").unwrap();
    let inventory = Arc::new(FileInventory::new(
        [(1, &root), (u64::MAX, &shared)].map(|(file_id, path)| InventoryEntry::File {
            path: path.clone(), file_id, rust: None,
        }),
        [VirtualPath::new(0, "src").unwrap()],
    ).unwrap());
    let mut session = SourceSession::new(Arc::clone(&inventory), 1024);
    // 两个模块（module）都使用同一个文件作为定义。
    session.submit(
        FileVersion { file_id: 1, revision: 0 },
        br#"#[path = "shared.rs"] mod left; #[path = "shared.rs"] mod right;"#.to_vec(),
    ).unwrap();
    let source = session.submit(
        FileVersion { file_id: u64::MAX, revision: 0 },
        b"pub fn run() {}".to_vec(),
    ).unwrap();
    let edition = RustEdition::Rust2021;
    let parsed = ParsedFile::parse(source, edition);
    let outline = Arc::new(FileOutline::from_parsed(&parsed));
    let sources = ModuleSources::capture(&inventory, &session, [Arc::clone(&outline)]).unwrap();
    let tree = ModuleTree::build(&sources, BuildContext {
        crate_instance_id: 1,
        root: &root,
        edition,
        target_triple: "x86_64-unknown-linux-gnu",
        compilation_mode: "library",
        cfg_source: "调用方输入",
        cfg_complete: true,
        cfg: &[],
        path_mappings: &[],
    }, ModuleBudget {
        files: 8,
        nodes: NonZeroU32::new(32).unwrap(),
        candidates: 16,
    }).unwrap();

    // 发送端按语法树（syntax tree）上的文件标识读取本地路径，交付模块档案字节。
    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let archive = sender.capture(ArchiveInput::Modules { tree: &tree, dependencies: None }).unwrap();
    let local = archive.module_paths_for_file(parsed.key().version.file_id).unwrap();
    let bytes = sender.encode(&archive).unwrap();

    // 接收端独立解码，用单文件大纲（file outline）上的同一标识查询。
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let received = receiver.decode(&bytes, Some(ArchiveKind::Outline)).unwrap();
    let paths = received.module_paths_for_file(outline.key().version.file_id).unwrap();
    assert_eq!(paths, local);
    assert_eq!(paths.len(), 2);
    assert_eq!(paths[0].segments, ["left"]);
    assert_eq!(paths[1].segments, ["right"]);
    assert!(paths.iter().all(|path| path.file_path.relative == "src/shared.rs"));
    assert_eq!(
        received.records[paths[1].module_record as usize].name.as_deref(),
        Some("right"),
    );
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

<a id="remote-diff"></a>

### 在远端读取多份文件、多轮比较的差异（diff）

启用 `json`。发送端持有需要比较的历史视图。每轮选定两个端点，分别捕获语法差异（syntax diff）与大纲差异（outline diff），再将编码后的字节交给远端。可以一并发送用来展示的视图快照（view snapshot），也可以复用远端已持有的版本。以下示例用两个独立的持有器（serializer）表示本地和远端，传递 `Vec<u8>` 的位置可接入实际传输。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        diff::{DiffInput, DiffOptions, OutlineDiff, OutlineSelection, SyntaxDiff},
        outline::FileOutline,
        serialization::{
            ArchiveInput, ArchiveKind, ArchiveLimits, ArchiveSpan, ArchiveValue,
            JsonCodec, RecordKind, Serializer,
        },
        source::{FileVersion, SourceText},
        syntax::{ParsedFile, RustEdition},
    };
    use std::{collections::BTreeMap, sync::Arc};

    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let mut history = BTreeMap::new();
    let mut remote = BTreeMap::new();
    for (file_id, revision, snapshot, text) in [
        (7, 1, 10, "fn value() -> u32 { 11 }\n"),
        (8, 1, 10, "fn value() -> u32 { 21 }\n"),
        (7, 2, 20, "fn value() -> u32 { 12 }\n"),
        (8, 2, 20, "fn value() -> u32 { 22 }\n"),
        (7, 3, 30, "fn value() -> u64 { 13 }\n"),
    ] {
        let version = FileVersion { file_id, revision };
        let source = SourceText::from_bytes(version, text.as_bytes().to_vec(), 1024).unwrap();
        let parsed = ParsedFile::parse(Arc::new(source), RustEdition::Rust2021);
        let outline = FileOutline::from_parsed(&parsed);
        let views = [
            (ArchiveInput::Syntax(parsed.root()), ArchiveKind::Syntax),
            (ArchiveInput::FileOutline(&outline), ArchiveKind::Outline),
        ].map(|(input, kind)| {
            let bytes = sender.encode(&sender.capture(input).unwrap()).unwrap();
            receiver.decode(&bytes, Some(kind)).unwrap()
        });
        remote.insert((file_id, revision), views);
        history.insert((file_id, revision), (snapshot, parsed, outline));
    }

    for (old, new) in [
        ((7, 1), (7, 2)), // 文件 7 第一轮
        ((8, 1), (8, 2)), // 文件 8 第一轮
        ((7, 2), (7, 3)), // 文件 7 第二轮
        ((7, 1), (7, 3)), // 直接比较两个历史版本
        ((7, 3), (7, 1)), // 反向比较，旧、新端角色互换
        ((8, 2), (8, 2)), // 比较同一份视图
        ((7, 3), (8, 2)), // 显式比较两个文件
    ] {
        let (before_id, before, before_outline) = &history[&old];
        let (after_id, after, after_outline) = &history[&new];
        let syntax = SyntaxDiff::compare(
            DiffInput { snapshot: *before_id, view: before.root() },
            DiffInput { snapshot: *after_id, view: after.root() },
            DiffOptions::default(),
        );
        let outline = OutlineDiff::compare(
            DiffInput { snapshot: *before_id, view: OutlineSelection::File(before_outline) },
            DiffInput { snapshot: *after_id, view: OutlineSelection::File(after_outline) },
            DiffOptions::default(),
            &[],
        ).unwrap();
        if old == new {
            assert!(syntax.changes().is_empty());
            assert!(outline.changes().is_empty());
        }

        for (view_index, (input, kind)) in [
            (ArchiveInput::SyntaxDiff(&syntax), ArchiveKind::SyntaxDiff),
            (ArchiveInput::OutlineDiff(&outline), ArchiveKind::OutlineDiff),
        ].into_iter().enumerate() {
            let bytes = sender.encode(&sender.capture(input).unwrap()).unwrap();
            let diff = receiver.decode(&bytes, Some(kind)).unwrap();
            for change in diff.records.iter().filter(|row| row.kind == RecordKind::Change) {
                let fields = change.fields.iter().find_map(|field| match &field.value {
                    ArchiveValue::Texts(fields) if field.name == "fields" => Some(fields),
                    _ => None,
                }).unwrap();
                println!("{} {:?}", change.type_name, fields);
            }
            for subject in diff.records.iter().filter(|row| row.kind == RecordKind::Subject) {
                let Some(span) = subject.span else { continue };
                let side = subject.fields.iter().find_map(|field| match &field.value {
                    ArchiveValue::Text(side) if field.name == "side" => Some(side.as_str()),
                    _ => None,
                }).unwrap();
                let file = &diff.files[span.file as usize];
                let key = (file.file_id.parse::<u64>().unwrap(), file.revision.parse::<u64>().unwrap());
                assert_eq!(key, if side == "before" { old } else { new });
                let view = &remote[&key][view_index];
                // 对照同版原文、文件身份和 Rust 版本（edition），再转换文件表下标。
                assert_eq!(view.files.as_slice(), std::slice::from_ref(file));
                let target = ArchiveSpan { file: 0, ..span };
                let mut hits = view.records.iter().filter(|row| {
                    row.span == Some(target) && row.type_name == subject.type_name && row.name == subject.name
                });
                let row = hits.next().unwrap();
                assert!(hits.next().is_none());
                assert!(matches!(row.kind, RecordKind::SyntaxNode | RecordKind::SyntaxToken | RecordKind::OutlineNode));
                assert_eq!(view.source_text(target), diff.source_text(span));
            }
        }
    }
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

档案（archive）的文件表和记录表下标只在该档案内有效。示例用单一历史来源中的文件标识（file ID）和修订号（revision）查找快照（snapshot），并核对完整文件表项。多个来源可能使用相同编号，请按来源分开保存，并核对原文、Rust 版本（edition）和适用的路径。完整差异档案还可以用 `Archive::source_text` 直接读取包含原文的位置。仅有位置证据时，从匹配的视图读取原文。收到不合法的档案时处理 `CodecError`。视图暂缺、候选有歧义或变化待定时，可先展示已知变化，等该侧视图可用后再定位。

<a id="json-transport-compression"></a>

## 用 gzip 传输档案（archive）

启用 `json` 后，用 `Serializer<JsonCodec>::encode_transport(&archive)` 发送一份档案。默认使用 6 级 gzip。接收端用 `decode_transport(&bytes, expected)` 根据包头（header）选择解压方式，再执行已有的 JSON 解码和档案校验。三种接口返回 `pi_result::Result`。

单次发送可调用 `encode_transport_with_compression(&archive, compress)`。`Some(CompressLevel::new(1)?)` 选择 1 级，`Some(CompressLevel::new(9)?)` 选择 9 级，`None` 发送带包头的原始 JSON。合法级别为 0 到 9，0 级仍使用 gzip 格式。`encode` 和 `decode` 直接收发原始 JSON，可用于已经对接原 JSON 格式的接收端。

### 压缩一个大纲快照（outline snapshot）

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        outline::FileOutline,
        serialization::{ArchiveInput, ArchiveKind, ArchiveLimits, CompressLevel, JsonCodec, Serializer},
        source::{FileVersion, SourceText},
        syntax::RustEdition,
    };
    use std::sync::Arc;

    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let rust = format!("{}pub fn read() {{}}\n", "/// 读取输入\n".repeat(128));
    let source = SourceText::from_bytes(
        FileVersion { file_id: 1, revision: 1 }, rust.as_bytes().to_vec(), 4096,
    ).unwrap();
    let outline = FileOutline::parse(Arc::new(source), RustEdition::Rust2021);
    let snapshot = sender.capture(ArchiveInput::FileOutline(&outline)).unwrap();

    let plain_json = sender.encode(&snapshot).unwrap();
    let packet = sender.encode_transport(&snapshot).unwrap();
    assert!(packet.len() < plain_json.len());
    let restored = receiver.decode_transport(&packet, Some(ArchiveKind::Outline)).unwrap();
    assert_eq!(restored, snapshot);
    assert_eq!(restored.files[0].text.as_deref(), Some(rust.as_str()));

    for compress in [Some(CompressLevel::new(1).unwrap()), None] {
        let bytes = sender.encode_transport_with_compression(&snapshot, compress).unwrap();
        assert_eq!(receiver.decode_transport(&bytes, Some(ArchiveKind::Outline)).unwrap(), snapshot);
    }
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

实测以本库一份 18,896 字节的 `src/outline.rs` 为输入，生成 151 条大纲条目。原始 JSON 为 94,596 字节，关闭压缩的传输包为 94,602 字节，默认 6 级 gzip 包为 12,108 字节，含包头（header）约减少 87.2%。体积随档案内容变化。

### 发送并重放一个压缩补丁（patch）

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        diff::{DiffInput, DiffOptions},
        outline::FileOutline,
        serialization::{ArchiveInput, ArchiveKind, ArchiveLimits, JsonCodec, Serializer},
        source::{FileVersion, SourceText},
        syntax::RustEdition,
    };
    use std::sync::Arc;

    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let parse = |revision, text: &str| {
        let source = SourceText::from_bytes(
            FileVersion { file_id: 1, revision }, text.as_bytes().to_vec(), 1024,
        ).unwrap();
        FileOutline::parse(Arc::new(source), RustEdition::Rust2021)
    };
    let before = parse(1, "/// 读取输入\npub fn read() -> u8 { 1 }\n");
    let after = parse(2, "/// 读取输入\npub fn read() -> u8 { 2 }\n");
    let baseline = sender.capture(ArchiveInput::FileOutline(&before)).unwrap();
    let initial = sender.encode_transport(&baseline).unwrap();
    let remote_before = receiver.decode_transport(&initial, Some(ArchiveKind::Outline)).unwrap();

    let update = sender.capture_outline_update(
        DiffInput { snapshot: 10, view: &before },
        DiffInput { snapshot: 20, view: &after },
        DiffOptions::default(), &[],
    ).unwrap();
    let diff_bytes = sender.encode_transport(&update.diff).unwrap();
    let patch_bytes = sender.encode_transport(&update.patch).unwrap();
    let diff = receiver.decode_transport(&diff_bytes, Some(ArchiveKind::OutlineDiff)).unwrap();
    let patch = receiver.decode_transport(&patch_bytes, Some(ArchiveKind::OutlinePatch)).unwrap();
    assert_eq!(diff, update.diff);
    let remote_after = receiver.apply_patch(&remote_before, &patch).unwrap();
    assert_eq!(remote_after, sender.capture(ArchiveInput::FileOutline(&after)).unwrap());
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

- 完整语法树（CST）、单文件大纲（file outline）、目录大纲（directory outline）和逻辑模块树（logical module tree）档案中，已有的完整文件源码随 JSON 一起压缩。`capture_module_snapshot` 生成的结构快照（snapshot）及其补丁只保存结构变化相关的资料，也可用同样的传输接口。
- `SyntaxPatch` 和 `OutlinePatch` 在原文件的字节范围（byte range）上表达编辑。插入或替换携带新文本，纯删除仅需位置和空替换文本。重放时从旧快照取保留的源码。全文件替换时，插入内容可能覆盖整个新文件。
- `ArchiveLimits::encoded_bytes` 同时约束传输包和展开后的 JSON。遇到损坏或截断的包、未知压缩方式或超出限额，接收端会得到明确的 `pi_result` 错误。版本（version）、源码位置及补丁摘要（digest）仍由对应档案操作校验。很小的补丁可比较实际字节数后，用 `None` 关闭本次压缩。

<a id="remote-snapshot-patch"></a>

## 用补丁（patch）同步远端快照（snapshot）

`Serializer::capture_syntax_update` 和 `capture_outline_update` 分别接收同一文件的两份完整具体语法树（CST）或单文件大纲（file outline）。返回的 `SnapshotUpdate` 有两项，可用同一个持有器（serializer）独立编码。

- `diff` 是来自 `SyntaxDiff` 或 `OutlineDiff` 的语义差异，保留比较状态、两侧文件版本、位置和变化详情。需要查看原文或完整语法诊断（syntax diagnostic）时读取对应快照（snapshot）。
- `patch` 由两份完整视图生成。它可以更新原文、语法诊断（syntax diagnostic）、位置和档案记录。只改函数体时，大纲差异（outline diff）可能为空，大纲补丁仍会同步这些数据。

下面的示例启用 `json`。先发送完整的旧具体语法树（CST），后续一次只发紧凑差异（diff）和补丁（patch）。接收端在解码所得的档案（archive）上应用补丁，取得完整新版。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        diff::{DiffInput, DiffOptions},
        serialization::{
            ArchiveInput, ArchiveKind, ArchiveLimits, ArchiveSpan, ArchiveValue,
            JsonCodec, RecordKind, Serializer,
        },
        source::{FileVersion, SourceText},
        syntax::{ParsedFile, RustEdition},
    };
    use std::sync::Arc;

    let parse = |revision, text: &str| {
        let version = FileVersion { file_id: 1, revision };
        let source = SourceText::from_bytes(version, text.as_bytes().to_vec(), 1024).unwrap();
        ParsedFile::parse(Arc::new(source), RustEdition::Rust2021)
    };
    let before = parse(4, "fn value() -> u8 { 7 }");
    let after = parse(9, "fn value() -> u8 { 8 }");
    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());

    let initial = sender.capture(ArchiveInput::Syntax(before.root())).unwrap();
    let initial_bytes = sender.encode(&initial).unwrap();
    let old = receiver.decode(&initial_bytes, Some(ArchiveKind::Syntax)).unwrap();

    let update = sender.capture_syntax_update(
        DiffInput { snapshot: 10, view: &before },
        DiffInput { snapshot: 20, view: &after },
        DiffOptions::default(),
    ).unwrap();
    let diff_bytes = sender.encode(&update.diff).unwrap();
    let patch_bytes = sender.encode(&update.patch).unwrap();

    let diff = receiver.decode(&diff_bytes, Some(ArchiveKind::SyntaxDiff)).unwrap();
    let patch = receiver.decode(&patch_bytes, Some(ArchiveKind::SyntaxPatch)).unwrap();
    assert!(diff.records.iter().any(|row| row.kind == RecordKind::Change));
    let next = receiver.apply_patch(&old, &patch).unwrap();
    assert_eq!(next.files[0].revision, "9");
    assert_eq!(next, sender.capture(ArchiveInput::Syntax(after.root())).unwrap());

    // 紧凑差异仅携带文件身份和位置，从新版快照定位变化的词元（token）。
    let new_subject = diff.records.iter().find(|row| {
        row.kind == RecordKind::Subject && row.fields.iter().any(|field| {
            matches!(&field.value, ArchiveValue::Text(side) if field.name == "side" && side == "after")
        })
    }).unwrap();
    let span = new_subject.span.unwrap();
    let file = &diff.files[span.file as usize];
    assert_eq!(file.file_id, next.files[0].file_id);
    assert_eq!(file.revision, next.files[0].revision);
    assert_eq!(file.edition, next.files[0].edition);
    let target = ArchiveSpan { file: 0, ..span };
    let mut hits = next.records.iter().filter(|row| {
        row.kind == RecordKind::SyntaxToken && row.span == Some(target) &&
            row.type_name == new_subject.type_name
    });
    assert!(hits.next().is_some());
    assert!(hits.next().is_none());
    assert_eq!(next.source_text(target), Some("8"));

    // 此补丁的基准仍是修订 4。远端拿到修订 9 后可以继续读取该快照。
    let conflict = receiver.apply_patch(&next, &patch).unwrap_err();
    assert!(conflict.downcast_ref::<pi_rust_outline::serialization::ArchiveError>().is_some());
    assert_eq!(next.files[0].revision, "9");
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

### 两份文件、多位接收端（receiver）和多轮补丁（patch）

启用 `json`。下面先向两位接收端各发送两份文件的初始视图。每轮传输同一套字节，各接收端在自己持有的基准快照（base snapshot）上应用。保留了初始版的接收端可以直接应用跨版本补丁（patch）。要从新版本回到旧版本，可以在发送端互换两次输入的角色重新生成。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        diff::{DiffInput, DiffOptions},
        outline::FileOutline,
        serialization::{ArchiveInput, ArchiveKind, ArchiveLimits, JsonCodec, Serializer},
        source::{FileVersion, SourceText},
        syntax::{ParsedFile, RustEdition},
    };
    use std::{collections::BTreeMap, sync::Arc};

    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let mut history = BTreeMap::new();
    let mut replicas = [BTreeMap::new(), BTreeMap::new()];

    for (file_id, revision, snapshot, text) in [
        (7, 1, 10, "fn value() -> u32 { 11 }\n"),
        (8, 1, 10, "fn value() -> u32 { 21 }\n"),
        (7, 2, 20, "fn value() -> u32 { 12 }\n"),
        (8, 3, 20, "fn value() -> u32 { 23 }\n"),
        (7, 4, 30, "fn value() -> u64 { 14 }\n"),
    ] {
        let version = FileVersion { file_id, revision };
        let source = SourceText::from_bytes(version, text.as_bytes().to_vec(), 1024).unwrap();
        let parsed = ParsedFile::parse(Arc::new(source), RustEdition::Rust2021);
        let outline = FileOutline::from_parsed(&parsed);
        if snapshot == 10 {
            let initial = [ArchiveInput::Syntax(parsed.root()), ArchiveInput::FileOutline(&outline)]
                .map(|input| sender.encode(&sender.capture(input).unwrap()).unwrap());
            for replica in &mut replicas {
                replica.insert((file_id, revision), [
                    receiver.decode(&initial[0], Some(ArchiveKind::Syntax)).unwrap(),
                    receiver.decode(&initial[1], Some(ArchiveKind::Outline)).unwrap(),
                ]);
            }
        }
        history.insert((file_id, revision), (snapshot, parsed, outline));
    }

    for (old, new) in [
        ((7, 1), (7, 2)),
        ((8, 1), (8, 3)),
        ((7, 2), (7, 4)),
        ((7, 1), (7, 4)), // 跳过中间修订
        ((7, 4), (7, 1)), // 向后重放
    ] {
        let (before_id, before, before_outline) = &history[&old];
        let (after_id, after, after_outline) = &history[&new];
        let syntax = sender.capture_syntax_update(
            DiffInput { snapshot: *before_id, view: before },
            DiffInput { snapshot: *after_id, view: after },
            DiffOptions::default(),
        ).unwrap();
        let outline = sender.capture_outline_update(
            DiffInput { snapshot: *before_id, view: before_outline },
            DiffInput { snapshot: *after_id, view: after_outline },
            DiffOptions::default(),
            &[],
        ).unwrap();
        let wire = [syntax, outline].map(|update| {
            (sender.encode(&update.diff).unwrap(), sender.encode(&update.patch).unwrap())
        });
        let expected = [ArchiveInput::Syntax(after.root()), ArchiveInput::FileOutline(after_outline)]
            .map(|input| sender.capture(input).unwrap());
        let kinds = [
            (ArchiveKind::SyntaxDiff, ArchiveKind::SyntaxPatch),
            (ArchiveKind::OutlineDiff, ArchiveKind::OutlinePatch),
        ];

        for replica in &mut replicas {
            let base = &replica[&old];
            let next = std::array::from_fn(|index| {
                let (diff_kind, patch_kind) = kinds[index];
                let diff = receiver.decode(&wire[index].0, Some(diff_kind)).unwrap();
                assert_eq!(diff.kind, diff_kind);
                let patch = receiver.decode(&wire[index].1, Some(patch_kind)).unwrap();
                receiver.apply_patch(&base[index], &patch).unwrap()
            });
            assert_eq!(next, expected);
            replica.insert(new, next);
        }
    }
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

- 同一来源内为每份文件维护稳定的文件标识（file ID），每次保存不同版本时分配修订号（revision）。不同文件的比较可用于查看差异（diff），补丁（patch）的两端须为同一文件。文件版本（file version）和 Rust 版本（edition）由库核验。
- 收到补丁（patch）时，选择远端持有的对应视图和基准修订，直接调用 `apply_patch`。由库核验类别、版本、源内容摘要和重放结果。调用失败时继续使用旧快照（snapshot），并从 `pi_result` 报告（report）读取原因。缺少正确的基准时可请求一份完整快照（snapshot），或请求一份以当前版本为基准的补丁。
- 应用补丁（patch）返回完整的新档案（archive），可在远端继续按文件和版本定位。两种视图分别成功后，调用方可像示例那样一次替换该文件的两份视图。需要查看旧侧变化时保留旧快照（snapshot）。
- 比较状态仍受 `DiffOptions` 影响，语法恢复（error recovery）可能留下待定范围。有限的语义差异（diff）仍可与精确重放的补丁（patch）一起使用。评估传输大小时，可分别检查 `diff_bytes.len()` 和 `patch_bytes.len()`，源码或结构大范围改变时也可发送完整快照（snapshot）。

## 判断目录声明的软件包（package）或工作区（workspace）

启用 `cargo` 后，把当前目录的 `Cargo.toml` 字节交给 `classify_cargo_directory`。普通应用可用 `std::fs::read(directory.join("Cargo.toml"))` 读取，浏览器宿主（host）可直接交付字节。宿主确认清单文件缺失时传入 `None`。读取权限或 I/O 错误由宿主处理。UTF-8、TOML 语法或顶层角色声明出错时，库返回 `pi_result` 错误，保留可用的解析位置。完整清单和工作区（workspace）成员关系由 Cargo 验证。

```rust
# #[cfg(feature = "cargo")]
fn main() {
    use pi_rust_outline::cargo::{classify_cargo_directory, CargoDirectoryKind};

    let package = b"[package]\nname = 'decoder'\nworkspace = '../..'";
    let workspace = b"[workspace]\nmembers = ['crates/*']";
    let both = b"[workspace]\nmembers = ['codec']\n[package]\nname = 'cli'";
    for (manifest, expected) in [
        (package.as_slice(), CargoDirectoryKind::Package),
        (workspace.as_slice(), CargoDirectoryKind::Workspace),
        (both.as_slice(), CargoDirectoryKind::PackageAndWorkspace),
    ] {
        assert_eq!(classify_cargo_directory(Some(manifest)).unwrap(), expected);
    }
    assert_eq!(classify_cargo_directory(None).unwrap(), CargoDirectoryKind::NoManifest);
    assert!(classify_cargo_directory(Some(b"workspace = 1")).is_err());
}
# #[cfg(not(feature = "cargo"))]
# fn main() {}
```

一个软件包目录可以声明多个编译目标（target）。`Package` 表示该目录声明软件包，也可出现在另一个工作区内。`Workspace` 表示虚拟工作区根目录。`PackageAndWorkspace` 表示根目录同时声明一个软件包。需要解析实际成员及目标入口时，宿主可运行 `cargo metadata --no-deps --format-version 1`，使用 `workspace_members` 和 `packages[].targets` 选定范围。

## 同步 crate 或工作区的模块树结构

`Serializer::capture_module_snapshot(scope, DiffInput { snapshot, view })` 从 `&FileInventory` 捕获已登记的目录和 Rust 文件（含显式标记为 Rust 的文件）。`ModuleScope::Crate(id)` 和 `ModuleScope::Workspace(id)` 区分比较范围。每次采集沿用范围标识和虚拟根标识，给每个结构版本分配快照标识。只要目录清单已齐，源码暂未读取的文件和已登记的空目录也可出现在结构快照中。

从实际文件系统采集时，宿主先确定要包含的根和成员目录，再遍历其目录和文件，将路径映射为 `VirtualPath`。调用方按项目需要处理生成目录、忽略规则和符号链接（symbolic link）。只有两次成功采集都覆盖同一选定范围时，差异中的删除才能用于判断实际文件已经消失。某目录暂时读不到时，应保留此前的快照（snapshot），等采集完成再发布新版。

### 首次同步一个 crate，再应用一次补丁（patch）

用 `json` 编码第一次完整快照。后续以两份结构快照调用 `capture_module_update`，得到 `SnapshotUpdate::diff` 和 `SnapshotUpdate::patch`。远端可单独解码 `ModuleDiff` 来展示变化，也可在匹配的旧 `ModuleSnapshot` 上应用 `ModulePatch`。示例中的文件在两个位置保留同一个文件标识（file ID）。差异显示旧位置删除和新位置新增。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        diff::DiffInput,
        inventory::{FileInventory, InventoryEntry, VirtualPath},
        serialization::{ArchiveKind, ArchiveLimits, JsonCodec, ModuleScope, RecordKind, Serializer},
    };
    use std::sync::Arc;

    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let scope = ModuleScope::Crate(5);
    let inventory = |path| {
        FileInventory::new(
            [
                InventoryEntry::File { path: VirtualPath::new(0, "src/lib.rs").unwrap(), file_id: 1, rust: None },
                InventoryEntry::File { path: VirtualPath::new(0, path).unwrap(), file_id: 2, rust: None },
            ],
            [VirtualPath::new(0, "").unwrap()],
        ).unwrap()
    };
    let old = sender.capture_module_snapshot(
        scope, DiffInput { snapshot: 1, view: &inventory("src/cache.rs") },
    ).unwrap();
    let new = sender.capture_module_snapshot(
        scope, DiffInput { snapshot: 2, view: &inventory("src/net/cache.rs") },
    ).unwrap();
    let base = receiver.decode(&sender.encode(&old).unwrap(), Some(ArchiveKind::ModuleSnapshot)).unwrap();
    let update = sender.capture_module_update(&old, &new, &[]).unwrap();
    let diff = receiver.decode(&sender.encode(&update.diff).unwrap(), Some(ArchiveKind::ModuleDiff)).unwrap();
    let kinds: Vec<_> = diff.records.iter()
        .filter(|record| record.kind == RecordKind::Change)
        .map(|record| record.type_name.as_str())
        .collect();
    assert_eq!(kinds, ["removed", "added", "added"]);

    let patch = receiver.decode(&sender.encode(&update.patch).unwrap(), Some(ArchiveKind::ModulePatch)).unwrap();
    let updated = receiver.apply_patch(&base, &patch).unwrap();
    assert_eq!(updated, new);
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

`ModuleSnapshot` 的目录及文件记录通过 `parent` 连接，`path` 字段提供虚拟根和相对路径，文件另有 `file_id`。`ModuleDiff` 的变化记录用 `type_name` 区分 `removed`、`added` 及 `file_modified_time_changed`，相同字段保存变化对象。文件或目录位置不同的结果由增删表达。原节点保持时可以只新增新节点。模块树使用档案格式 2，格式号由库设置和校验。自定义编解码器（codec）可通过同一 `Codec` 传输这些档案，须能表达新增类别及其记录。

### 向两个远端发工作区的多轮更新

以下工作区含两个成员。两个远端最初持有第 10 版，一个按顺序接收更新，另一个错过第 20 版。调用方可从保存的两个版本直接构造跨版本补丁。若只观察到某个文件的修改时间变化，可把该文件标识传入第三个参数。提示保留在差异中，结构补丁用零条节点操作推进版本。没有提示时传 `&[]`。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        diff::DiffInput,
        inventory::{FileInventory, InventoryEntry, VirtualPath},
        serialization::{Archive, ArchiveKind, ArchiveLimits, JsonCodec, ModuleScope, RecordKind, Serializer},
    };
    use std::sync::Arc;

    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let snapshot = |number, decoder_path, with_empty_dir| {
        let mut entries = [
            (1, decoder_path),
            (2, "crates/app/src/lib.rs"),
        ].map(|(file_id, path)| InventoryEntry::File {
            path: VirtualPath::new(0, path).unwrap(), file_id, rust: None,
        }).to_vec();
        if with_empty_dir {
            entries.push(InventoryEntry::Directory {
                path: VirtualPath::new(0, "crates/app/tests").unwrap(),
            });
        }
        let inventory = FileInventory::new(entries, [VirtualPath::new(0, "").unwrap()]).unwrap();
        sender.capture_module_snapshot(
            ModuleScope::Workspace(8), DiffInput { snapshot: number, view: &inventory },
        ).unwrap()
    };
    let transfer = |archive: &Archive| {
        receiver.decode(&sender.encode(archive).unwrap(), Some(archive.kind)).unwrap()
    };
    let ten = snapshot(10, "crates/decoder/src/codec.rs", false);
    let twenty = snapshot(20, "crates/decoder/src/net/codec.rs", true);
    let thirty = snapshot(30, "crates/decoder/src/net/codec.rs", true);
    let mut first = transfer(&ten);
    let mut second = transfer(&ten);

    let step = sender.capture_module_update(&ten, &twenty, &[]).unwrap();
    first = receiver.apply_patch(&first, &transfer(&step.patch)).unwrap();
    let step = sender.capture_module_update(&twenty, &thirty, &[2]).unwrap();
    let diff = transfer(&step.diff);
    assert!(diff.records.iter().any(|row| row.type_name == "file_modified_time_changed"));
    let patch = transfer(&step.patch);
    assert_eq!(patch.kind, ArchiveKind::ModulePatch);
    assert!(patch.records.iter().all(|row| row.kind != RecordKind::Change));
    first = receiver.apply_patch(&first, &patch).unwrap();

    assert!(receiver.apply_patch(&second, &patch).is_err());
    assert_eq!(second, ten);
    let catch_up = sender.capture_module_update(&ten, &thirty, &[]).unwrap();
    second = receiver.apply_patch(&second, &transfer(&catch_up.patch)).unwrap();
    assert_eq!(first, thirty);
    assert_eq!(second, thirty);

    let reverse = sender.capture_module_update(&thirty, &ten, &[]).unwrap();
    assert_eq!(receiver.apply_patch(&second, &transfer(&reverse.patch)).unwrap(), ten);
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

- `capture_module_update` 接受同一范围的任意两个快照。同一快照与自身比较时，第三个参数须为空。两个不同快照版本的树结构可能相同。
- 修改时间（modification time）提示须指向两端同一路径上的同一文件。调用方应从两个时点的观察取得这一事实。需要确定实际的源码变化时，使用单文件差异（diff）。
- `apply_patch` 会核对范围、旧快照版本及两个结构摘要（digest）。校验失败时旧档案仍可读取。传输跳步时，可从已持有版本直接构造补丁，或者重新发送目标版本的完整快照。
- 差异和补丁的传输量取决于变化记录及路径长度。一个大目录改名可能涉及多个后代节点。可按 `encode(...).len()` 选择适合本次传输的档案。

### 从结构节点打开语法树（syntax tree）或单文件大纲（file outline）

用文件节点的 `file_id` 查找在同一范围内保存的文件视图。宿主（host）为历史视图另行提供修订号（revision）和 Rust 版本（edition），以选定对应的语法树和大纲。目录变更后，未改动内容的文件视图可以继续使用。下面把结构快照、语法树与单文件大纲分别编码，接收端用文件标识、已知修订号和 Rust 版本核对两份文件视图。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        diff::DiffInput,
        inventory::{FileInventory, InventoryEntry, VirtualPath},
        outline::FileOutline,
        serialization::{Archive, ArchiveInput, ArchiveLimits, ArchiveValue, JsonCodec, ModuleScope, Serializer},
        source::{FileVersion, SourceText},
        syntax::{ParsedFile, RustEdition},
    };
    use std::sync::Arc;

    let version = FileVersion { file_id: 42, revision: 9 };
    let inventory = FileInventory::new([InventoryEntry::File {
        path: VirtualPath::new(0, "src/net/cache.rs").unwrap(),
        file_id: version.file_id,
        rust: None,
    }], []).unwrap();
    let source = SourceText::from_bytes(version, b"pub fn get() -> u8 { 1 }".to_vec(), 1024).unwrap();
    let parsed = ParsedFile::parse(Arc::new(source), RustEdition::Rust2021);
    let outline = FileOutline::from_parsed(&parsed);
    let local = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let remote = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let capture = local.capture_module_snapshot(
        ModuleScope::Crate(5), DiffInput { snapshot: 6, view: &inventory },
    ).unwrap();
    let transfer = |archive: &Archive| {
        remote.decode(&local.encode(archive).unwrap(), Some(archive.kind)).unwrap()
    };
    let structure = transfer(&capture);
    let syntax_archive = transfer(&local.capture(ArchiveInput::Syntax(parsed.root())).unwrap());
    let outline_archive = transfer(&local.capture(ArchiveInput::FileOutline(&outline)).unwrap());
    let file = structure.records.iter().find(|record| {
        record.fields.iter().any(|field| {
            field.name == "file_id" && field.value == ArchiveValue::Id(version.file_id.to_string())
        })
    }).unwrap();
    let path = file.fields.iter().find_map(|field| match (&*field.name, &field.value) {
        ("path", ArchiveValue::Path(path)) => Some(path.relative.as_str()),
        _ => None,
    }).unwrap();
    assert_eq!(path, "src/net/cache.rs");
    assert_eq!(syntax_archive.files[0].file_id, version.file_id.to_string());
    assert_eq!(syntax_archive.files[0].revision, version.revision.to_string());
    assert_eq!(syntax_archive.files[0], outline_archive.files[0]);

    let node = outline.roots().next().unwrap();
    assert_eq!(node.syntax(&parsed).unwrap().span(), node.span());
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

处理文件内容的多轮同步时，继续按文件标识和修订号发送语法树补丁和大纲补丁。结构快照中的文件路径可以与源码中的逻辑路径（logical path）同时展示。逻辑路径以具体编译实例（crate instance）的模块树为准，可通过 [按文件标识查询模块路径](#archive-module-paths) 获取。归档的文件表和记录表下标各自在所属档案内有效，跨档案使用文件标识加版本关联。接收方需要从大纲跳到具体语法节点时，用同源的 `ParsedFile` 调用 `OutlineNode::syntax`。

<a id="symbol-index-usage"></a>

## 查询和同步符号索引（symbol index）

符号索引（symbol index）覆盖选定的一个 crate 或工作区（workspace）中参与本次分析的多个编译实例（crate instance）。开启 `syntax` 即可构建和查询。开启 `json` 可用默认编解码器（default codec）传输索引档案。使用自己的 `Codec` 时，`syntax` 已提供同样的序列化入口。

[首次传输与补丁重放](#symbol-index-sync) · [构建一个 crate 的索引并查询](#symbol-index-local-queries) · [工作区多轮同步与跨 crate 查询](#symbol-index-workspace-sync) · [常用查询与注意事项](#symbol-index-query-reference)

| 入口 | 能取得的信息 |
| --- | --- |
| `ModuleTree` | 按实际构建配置确定模块归属，提供编译实例、逻辑路径、文件版本和原文 |
| `SymbolIndex::in_outline` | 从单文件大纲（file outline）的名称或签名定位声明、定义、形参和返回值类型等 |
| `SymbolIndex::in_syntax` | 从具体语法树（CST）的任意选中元素定位符号，也可检查函数体内已记录的调用和引用 |
| `Archive::bind_symbols` | 把已有的大纲或语法档案与同版索引关联，按记录编号查询。远端持有模块结构、大纲及恢复后的同轮索引时即可查询 |
| `SymbolIndex::find`、`symbol`、`at`、`in_range` | 独立于视图，按名称、编号或文件位置访问同一份索引 |

<a id="symbol-index-sync"></a>

### 将本地索引快照发给远端，再用补丁同步新版

本地和远端各自创建 `Serializer`。首次交付完整索引快照（snapshot）。远端存一份可继续打补丁（patch）的索引档案（archive），并用它恢复可查询的 `SymbolIndex`。后续交付指定基础版到目标版的补丁。

| 阶段 | 本地发送 | 远端处理 |
| --- | --- | --- |
| 首次同步 | `capture_symbol_index(&local_index)` → `encode(&snapshot)` → 发送快照字节 | 用 `ArchiveKind::SymbolIndex` 解码，保留档案，再调用 `restore_symbol_index` |
| 发送新版 | `before.compare(&after)` → `capture_symbol_update(&diff)` → `encode(&update.patch)` → 发送补丁字节 | 用 `ArchiveKind::SymbolPatch` 解码，把它应用到已保存的上一版档案。用新档案恢复索引，校验成功后替换这两项 |

这个完整示例开启 `json` 即可运行。为突出传输过程，它用没有源码位置的外部类型构建第 10 版和第 11 版。真实项目可传入用模块树和已解析事实构建的两份索引。代码中的 `snapshot_bytes` 和 `patch_bytes` 分别是交给应用传输层的两条完整消息。远端从收到的字节开始处理。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        serialization::{ArchiveKind, ArchiveLimits, JsonCodec, Serializer},
        symbols::{SymbolFact, SymbolFacts, SymbolIndex, SymbolKind, SymbolLimits, SymbolQuery},
    };
    use std::sync::Arc;

    fn local_index(snapshot: u64, types: &[(u64, &str)]) -> SymbolIndex {
        let symbols: Vec<_> = types
            .iter()
            .map(|&(id, name)| SymbolFact {
                id,
                name,
                kind: SymbolKind::Type,
                declarations: &[],
                definitions: &[],
                static_type: None,
            })
            .collect();
        SymbolIndex::build(
            &[],
            SymbolFacts {
                scope: 42,
                snapshot,
                complete: false,
                modules: &[],
                symbols: &symbols,
                references: &[],
                implementations: &[],
            },
            SymbolLimits::default(),
        )
        .unwrap()
    }

    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let before = local_index(10, &[(1, "Record")]);

    // 本地首次发送完整索引。应用发送 snapshot_bytes。
    let snapshot = sender.capture_symbol_index(&before).unwrap();
    let snapshot_bytes = sender.encode(&snapshot).unwrap();

    // 远端初始化，保留档案供下一轮重放。
    let mut remote_archive = receiver.decode(&snapshot_bytes, Some(ArchiveKind::SymbolIndex)).unwrap();
    let mut remote_index = receiver.restore_symbol_index(&remote_archive).unwrap();
    assert_eq!((remote_index.scope(), remote_index.snapshot()), (42, 10));
    assert!(remote_index.find(SymbolQuery::named("Options")).next().is_none());

    // 本地构建新版后，从第 10 版比较到第 11 版。应用发送 patch_bytes。
    let after = local_index(11, &[(1, "Record"), (2, "Options")]);
    let diff = before.compare(&after).unwrap();
    let update = sender.capture_symbol_update(&diff).unwrap();
    let patch_bytes = sender.encode(&update.patch).unwrap();

    // 远端解码并重放。先恢复可查询的索引，再同时更新两项。
    let patch = receiver.decode(&patch_bytes, Some(ArchiveKind::SymbolPatch)).unwrap();
    let next_archive = receiver.apply_patch(&remote_archive, &patch).unwrap();
    let next_index = receiver.restore_symbol_index(&next_archive).unwrap();
    (remote_archive, remote_index) = (next_archive, next_index);

    assert_eq!(remote_archive, sender.capture_symbol_index(&after).unwrap());
    assert_eq!(remote_index.snapshot(), 11);
    assert_eq!(remote_index.find(SymbolQuery::named("Options")).next().unwrap().id(), 2);
    assert!(receiver.apply_patch(&remote_archive, &patch).is_err());
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

- `SnapshotUpdate::patch` 用于同步。`SnapshotUpdate::diff` 可按需独立编码发送，供远端展示新增、删除和更新。仅同步时发送补丁即可。
- 每条补丁匹配自己的基础版本。远端漏收某轮时，本地可从远端当前确认的版本直接生成到最新版的补丁，或重新发送完整索引快照。示例末尾验证了已应用的补丁针对第 11 版会被拒绝。
- 应用前核对档案类别，重放由库核对范围、版本和摘要。接收端应处理返回的错误，校验和恢复成功后才交付新版。为同一范围保留最新成功档案，下一轮用该档案作为输入。

<a id="symbol-index-local-queries"></a>

### 构建一个 crate 的索引并查询

先从 `FileInventory` 和 `SourceSession` 构建实际对应的逻辑模块树（logical module tree）。再由名称解析（name resolution）的事实提供者填入 `SymbolFacts`。应用已有的分析器（analyzer）应直接输出稳定的符号编号、所属符号和原始字节位置。下面手写一组已知关系，展示正式构建入口的各项输入。示例选取部分关系，因此设置 `complete: false`。

```rust
# #[cfg(feature = "syntax")]
fn main() {
    use pi_rust_outline::{
        inventory::{FileInventory, InventoryEntry, VirtualPath},
        module_tree::{BuildContext, ModuleBudget, ModuleSources, ModuleTree},
        outline::OutlineName,
        source::FileVersion,
        submission::SourceSession,
        symbols::{
            SymbolFact, SymbolFacts, SymbolIndex, SymbolKind, SymbolLimits, SymbolLocation,
            SymbolModuleFact, SymbolOccurrenceKind, SymbolQuery, SymbolReference, SymbolReferenceKind,
        },
        syntax::RustEdition,
    };
    use std::{num::NonZeroU32, sync::Arc};

    let text = "pub type Count = u32;\npub static LIMIT: Count = 8;\n\
                pub fn run(value: Count) -> Count { value + LIMIT }\n";
    let path = VirtualPath::new(0, "src/lib.rs").unwrap();
    let file = FileVersion { file_id: 1, revision: 4 };
    let inventory = Arc::new(
        FileInventory::new(
            [InventoryEntry::File { path: path.clone(), file_id: file.file_id, rust: None }],
            [VirtualPath::new(0, "").unwrap()],
        )
        .unwrap(),
    );
    let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
    let source = session.submit(file, text.as_bytes().to_vec()).unwrap();
    let sources = ModuleSources::capture(&inventory, &session, []).unwrap();
    let tree = ModuleTree::build(
        &sources,
        BuildContext {
            crate_instance_id: 10,
            root: &path,
            edition: RustEdition::Rust2021,
            target_triple: "x86_64-unknown-linux-gnu",
            compilation_mode: "lib",
            cfg_source: "example",
            cfg_complete: true,
            cfg: &[],
            path_mappings: &[],
        },
        ModuleBudget { files: 4, nodes: NonZeroU32::new(16).unwrap(), candidates: 16 },
    )
    .unwrap();

    // 本例只在固定的原文中定位已知关系。应用应使用分析器输出的字节位置。
    let at = |fragment: &str, name: &str| {
        let start = (text.find(fragment).unwrap() + fragment.find(name).unwrap()) as u32;
        SymbolLocation { module: 11, start, end: start + name.len() as u32 }
    };
    let annotation = at("LIMIT: Count", "Count");
    let limit_use = at("+ LIMIT", "LIMIT");
    let sites = [
        ("Count", SymbolKind::Type, at("type Count", "Count")),
        ("LIMIT", SymbolKind::Static, at("static LIMIT", "LIMIT")),
        ("run", SymbolKind::Function, at("fn run", "run")),
    ];
    let symbols: Vec<_> = sites
        .iter()
        .enumerate()
        .map(|(i, (name, kind, location))| SymbolFact {
            id: i as u64 + 1,
            name,
            kind: *kind,
            declarations: std::slice::from_ref(location),
            definitions: std::slice::from_ref(location),
            static_type: (*kind == SymbolKind::Static).then_some(annotation),
        })
        .collect();
    let references = [
        SymbolReference {
            target: 1,
            location: annotation,
            kind: SymbolReferenceKind::StaticType,
            owner: Some(2),
        },
        SymbolReference {
            target: 1,
            location: at("value: Count", "Count"),
            kind: SymbolReferenceKind::Type,
            owner: Some(3),
        },
        SymbolReference {
            target: 1,
            location: at("-> Count", "Count"),
            kind: SymbolReferenceKind::Type,
            owner: Some(3),
        },
        SymbolReference {
            target: 2,
            location: limit_use,
            kind: SymbolReferenceKind::Value,
            owner: Some(3),
        },
    ];
    let index = SymbolIndex::build(
        &[&tree],
        SymbolFacts {
            scope: 10,
            snapshot: 1,
            complete: false,
            modules: &[SymbolModuleFact { id: 11, module: tree.root(), source: &source, complete: false }],
            symbols: &symbols,
            references: &references,
            implementations: &[],
        },
        SymbolLimits::default(),
    )
    .unwrap();

    // 从函数大纲查两个签名类型位置，再从对应语法节点查函数体内的 LIMIT 引用。
    let outline = tree.root().definition().unwrap().outline;
    let run =
        outline.nodes().find(|node| matches!(node.name(), OutlineName::Named { text: "run", .. })).unwrap();
    let signature = index.in_outline(&run).unwrap();
    assert_eq!(signature.iter().filter(|hit| hit.symbol.name() == "Count").count(), 2);
    assert!(!signature.iter().any(|hit| hit.symbol.name() == "LIMIT"));

    let parsed = outline.parse_syntax();
    let function = run.syntax(&parsed).unwrap();
    let implementation = index.in_syntax(&function).unwrap();
    assert!(implementation.iter().any(|hit| hit.symbol.name() == "LIMIT"
        && hit.kind == SymbolOccurrenceKind::Reference(SymbolReferenceKind::Value)));

    // 按名称、种类、编译实例及逻辑模块路径查静态项。空路径指向 crate 根模块。
    let limit = index
        .find(SymbolQuery {
            kind: Some(SymbolKind::Static),
            crate_instance_id: Some(10),
            module_path: Some(&[]),
            ..SymbolQuery::named("LIMIT")
        })
        .next()
        .unwrap();
    let declaration = limit.declarations()[0];
    let definition = limit.definitions()[0];
    assert_eq!(declaration, definition);
    assert_eq!(index.module(definition.module).unwrap().path.relative(), "src/lib.rs");

    // 查静态项的类型标注，再把光标位置解析成该位置引用的类型。
    let annotation = limit.static_type().unwrap();
    let hits = index.at(file, annotation.start).unwrap();
    assert!(hits.iter().any(|hit| hit.symbol.name() == "Count"
        && hit.kind == SymbolOccurrenceKind::Reference(SymbolReferenceKind::StaticType)));

    // 按源码范围查引用，或从符号反查使用位置并找到所属函数。
    let uses = index.in_range(file, limit_use.start..limit_use.end).unwrap();
    assert_eq!(uses[0].symbol.id(), limit.id());
    let reference = limit.references()[0];
    assert_eq!(reference.location, limit_use);
    assert_eq!(reference.owner.and_then(|id| index.symbol(id)).unwrap().name(), "run");
}
# #[cfg(not(feature = "syntax"))]
# fn main() {}
```

`declarations()` 与 `definitions()` 可以指向同一个位置。没有实现体的函数声明仍可保存声明位置。外部符号（external symbol）也可以拥有编号和入向引用，声明与定义位置为空。解析器（parser）可以从部分无效源码恢复视图。事实不足时提交已确认的关系并保留部分覆盖状态（partial coverage）。`is_complete()` 为假时，空查询结果只表示这份索引未记录匹配项。

<a id="symbol-index-workspace-sync"></a>

### 同步工作区索引并从远端大纲查询

每个选定的语义快照（semantic snapshot）拥有独立的只读索引（read-only index）。同一版本的多个视图可以借用同一实例。需要共同持有时可由应用使用 `Arc<SymbolIndex>`。工作区示例覆盖 A、B 两个 crate 的本次构建实例。A 的签名通过导入别名（import alias）使用 B 的类型，并在函数体里调用 B 的自由函数（free function）。初次发送索引快照、模块结构和 A 的大纲。接着用同一解码入口接收 10→20、20→35 两轮变化，并演示从第 10 版直接追到第 35 版，以及从第 35 版回到第 20 版。远端持有编码后的大纲，查询过程无需构建语法树。

```rust
# #[cfg(feature = "json")]
fn main() {
    use pi_rust_outline::{
        diff::{DiffInput, DiffOptions},
        inventory::{FileInventory, InventoryEntry, VirtualPath},
        module_tree::{BuildContext, ModuleBudget, ModuleSources, ModuleTree},
        outline::FileOutline,
        serialization::{
            Archive, ArchiveInput, ArchiveKind, ArchiveLimits, ArchiveValue, JsonCodec, ModuleScope,
            RecordKind, Serializer,
        },
        source::FileVersion,
        submission::SourceSession,
        symbols::{
            SymbolFact, SymbolFacts, SymbolIndex, SymbolKind, SymbolLimits, SymbolLocation,
            SymbolModuleFact, SymbolOccurrenceKind, SymbolQuery, SymbolRecord, SymbolReference,
            SymbolReferenceKind, TraitImplementation,
        },
        syntax::RustEdition,
    };
    use std::{
        collections::{BTreeSet, VecDeque},
        num::NonZeroU32,
        sync::Arc,
    };

    const SCOPE: u64 = 90;
    const B: &str = "pub struct User;\npub trait Draw {}\nimpl Draw for User {}\n\
                     pub fn load(user: User) -> User { check(user) }\n\
                     pub fn save(user: User) -> User { check(user) }\n\
                     pub fn check(user: User) -> User { user }\n";
    struct Version {
        index: SymbolIndex,
        outline: FileOutline,
        structure: Archive,
    }

    fn site(module: u64, text: &str, fragment: &str, name: &str) -> SymbolLocation {
        let start = (text.find(fragment).unwrap() + fragment.rfind(name).unwrap()) as u32;
        SymbolLocation { module, start, end: start + name.len() as u32 }
    }

    fn build(revision: u64, callee: (&str, u64), codec: &Serializer<JsonCodec>) -> Version {
        let a = format!(
            "pub use b::User as Account;\npub fn run(user: Account) -> Account {{ b::{}(user) }}\n",
            callee.0
        );
        let paths =
            [VirtualPath::new(0, "a/src/lib.rs").unwrap(), VirtualPath::new(0, "b/src/lib.rs").unwrap()];
        let inventory = Arc::new(
            FileInventory::new(
                paths.iter().enumerate().map(|(i, path)| InventoryEntry::File {
                    path: path.clone(),
                    file_id: i as u64 + 1,
                    rust: None,
                }),
                [VirtualPath::new(0, "").unwrap()],
            )
            .unwrap(),
        );
        let mut session = SourceSession::new(Arc::clone(&inventory), 4096);
        let a_source = session.submit(FileVersion { file_id: 1, revision }, a.as_bytes().to_vec()).unwrap();
        let b_source =
            session.submit(FileVersion { file_id: 2, revision: 1 }, B.as_bytes().to_vec()).unwrap();
        let sources = ModuleSources::capture(&inventory, &session, []).unwrap();
        let tree = |i: usize| {
            ModuleTree::build(
                &sources,
                BuildContext {
                    crate_instance_id: i as u64 + 101,
                    root: &paths[i],
                    edition: RustEdition::Rust2021,
                    target_triple: "x86_64-unknown-linux-gnu",
                    compilation_mode: "lib",
                    cfg_source: "example",
                    cfg_complete: true,
                    cfg: &[],
                    path_mappings: &[],
                },
                ModuleBudget { files: 4, nodes: NonZeroU32::new(16).unwrap(), candidates: 16 },
            )
            .unwrap()
        };
        let a_tree = tree(0);
        let b_tree = tree(1);

        let entries = [
            (1, "User", SymbolKind::Type, site(22, B, "struct User", "User")),
            (2, "Draw", SymbolKind::Trait, site(22, B, "trait Draw", "Draw")),
            (3, "run", SymbolKind::Function, site(11, &a, "fn run", "run")),
            (4, "load", SymbolKind::Function, site(22, B, "fn load", "load")),
            (5, "save", SymbolKind::Function, site(22, B, "fn save", "save")),
            (6, "check", SymbolKind::Function, site(22, B, "fn check", "check")),
        ];
        let symbols: Vec<_> = entries
            .iter()
            .map(|(id, name, kind, location)| SymbolFact {
                id: *id,
                name,
                kind: *kind,
                declarations: std::slice::from_ref(location),
                definitions: std::slice::from_ref(location),
                static_type: None,
            })
            .collect();
        let references = [
            SymbolReference {
                target: 1,
                location: site(11, &a, "use b::User", "User"),
                kind: SymbolReferenceKind::Import,
                owner: None,
            },
            SymbolReference {
                target: 1,
                location: site(11, &a, "user: Account", "Account"),
                kind: SymbolReferenceKind::Type,
                owner: Some(3),
            },
            SymbolReference {
                target: 1,
                location: site(11, &a, "-> Account", "Account"),
                kind: SymbolReferenceKind::Type,
                owner: Some(3),
            },
            SymbolReference {
                target: callee.1,
                location: site(11, &a, &format!("b::{}", callee.0), callee.0),
                kind: SymbolReferenceKind::Call,
                owner: Some(3),
            },
            SymbolReference {
                target: 6,
                location: site(22, B, "load(user: User) -> User { check", "check"),
                kind: SymbolReferenceKind::Call,
                owner: Some(4),
            },
            SymbolReference {
                target: 6,
                location: site(22, B, "save(user: User) -> User { check", "check"),
                kind: SymbolReferenceKind::Call,
                owner: Some(5),
            },
        ];
        let index = SymbolIndex::build(
            &[&a_tree, &b_tree],
            SymbolFacts {
                scope: SCOPE,
                snapshot: revision,
                complete: false,
                modules: &[
                    SymbolModuleFact { id: 11, module: a_tree.root(), source: &a_source, complete: false },
                    SymbolModuleFact { id: 22, module: b_tree.root(), source: &b_source, complete: false },
                ],
                symbols: &symbols,
                references: &references,
                implementations: &[TraitImplementation {
                    trait_symbol: 2,
                    location: site(22, B, "impl Draw for User", "impl Draw for User"),
                    self_type: Some(1),
                }],
            },
            SymbolLimits::default(),
        )
        .unwrap();
        let structure = codec
            .capture_module_snapshot(
                ModuleScope::Workspace(SCOPE),
                DiffInput { snapshot: revision, view: &inventory },
            )
            .unwrap();
        Version { index, outline: FileOutline::parse(a_source, RustEdition::Rust2021), structure }
    }

    // 广度优先遍历（breadth-first search）。同一快照里，每个符号至多入队一次。
    fn calls(index: &SymbolIndex, seed: u64, max_hops: u32) -> Vec<u64> {
        let mut seen = BTreeSet::from([seed]);
        let mut queue = VecDeque::from([(seed, 0)]);
        let mut found = Vec::new();
        while let Some((id, hops)) = queue.pop_front() {
            if hops == max_hops {
                continue;
            }
            let Some(symbol) = index.symbol(id) else { continue };
            for edge in symbol.outgoing().filter(|edge| edge.kind == SymbolReferenceKind::Call) {
                if seen.insert(edge.target) {
                    found.push(edge.target);
                    queue.push_back((edge.target, hops + 1));
                }
            }
        }
        found
    }

    let sender = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    let receiver = Serializer::new(Arc::new(JsonCodec), ArchiveLimits::default());
    // 示例把网络收发压缩成一次字节交接。实际传输分别发送编码后的字节。
    let transmit = |archive: &Archive, kind| {
        let bytes = sender.encode(archive).unwrap();
        receiver.decode(&bytes, Some(kind)).unwrap()
    };

    let v10 = build(10, ("load", 4), &sender);
    let v20 = build(20, ("save", 5), &sender);
    let v35 = build(35, ("check", 6), &sender);
    assert_eq!(calls(&v10.index, 3, 1), [4]);
    assert_eq!(calls(&v10.index, 3, 2), [4, 6]);

    let baseline =
        Arc::new(transmit(&sender.capture_symbol_index(&v10.index).unwrap(), ArchiveKind::SymbolIndex));
    let mut remote_index = Arc::clone(&baseline);
    let mut remote_structure = transmit(&v10.structure, ArchiveKind::ModuleSnapshot);
    let mut remote_outline =
        transmit(&sender.capture(ArchiveInput::FileOutline(&v10.outline)).unwrap(), ArchiveKind::Outline);
    for (before, after) in [(&v10, &v20), (&v20, &v35)] {
        let compared = before.index.compare(&after.index).unwrap();
        assert!(compared.changes().any(|change| matches!(
            change.after, Some(SymbolRecord::Reference(edge)) if edge.kind == SymbolReferenceKind::Call
        )));
        let update = sender.capture_symbol_update(&compared).unwrap();
        let diff = transmit(&update.diff, ArchiveKind::SymbolDiff);
        let changed_calls: Vec<_> = diff
            .records
            .iter()
            .filter_map(|row| {
                if !matches!(row.type_name.as_str(), "symbol_reference" | "remove_symbol_reference") {
                    return None;
                }
                let field = row.fields.iter().find(|field| field.name == "data")?;
                let ArchiveValue::Texts(cells) = &field.value else { return None };
                match cells.as_slice() {
                    [target, _, _, _, role, _] if role == "call" => {
                        Some((row.type_name.as_str(), target.as_str()))
                    }
                    _ => None,
                }
            })
            .collect();
        assert_eq!(changed_calls.len(), 2);
        assert!(changed_calls.iter().any(|(kind, _)| *kind == "remove_symbol_reference"));
        let index_patch = transmit(&update.patch, ArchiveKind::SymbolPatch);
        let next_index = receiver.apply_patch(&remote_index, &index_patch).unwrap();
        assert!(receiver.apply_patch(&next_index, &index_patch).is_err());

        let layout = sender.capture_module_update(&before.structure, &after.structure, &[]).unwrap();
        let next_structure = receiver
            .apply_patch(&remote_structure, &transmit(&layout.patch, ArchiveKind::ModulePatch))
            .unwrap();
        let view = sender
            .capture_outline_update(
                DiffInput { snapshot: before.index.snapshot(), view: &before.outline },
                DiffInput { snapshot: after.index.snapshot(), view: &after.outline },
                DiffOptions::default(),
                &[],
            )
            .unwrap();
        let next_outline = receiver
            .apply_patch(&remote_outline, &transmit(&view.patch, ArchiveKind::OutlinePatch))
            .unwrap();

        // 应用在所有检查成功后统一替换这一轮展示的数据。
        (remote_index, remote_structure, remote_outline) =
            (Arc::new(next_index), next_structure, next_outline);
    }

    let skipped = sender.capture_symbol_update(&v10.index.compare(&v35.index).unwrap()).unwrap();
    assert_eq!(
        &receiver.apply_patch(&baseline, &transmit(&skipped.patch, ArchiveKind::SymbolPatch)).unwrap(),
        remote_index.as_ref()
    );

    let reverse = sender.capture_symbol_update(&v35.index.compare(&v20.index).unwrap()).unwrap();
    let rolled_back =
        receiver.apply_patch(&remote_index, &transmit(&reverse.patch, ArchiveKind::SymbolPatch)).unwrap();
    assert_eq!(receiver.restore_symbol_index(&rolled_back).unwrap().snapshot(), 20);

    // 用远端恢复的索引及同轮大纲，从 A 的函数签名追到 B 的类型定义。
    let index = receiver.restore_symbol_index(&remote_index).unwrap();
    assert_eq!(index.snapshot(), 35);
    assert_eq!(remote_structure, v35.structure);
    let run_record = remote_outline
        .records
        .iter()
        .position(|row| row.kind == RecordKind::OutlineNode && row.name.as_deref() == Some("run"))
        .unwrap();
    let binding = remote_outline.bind_symbols(&index).unwrap();
    let signature = binding.in_record(run_record as u32).unwrap();
    let user = signature
        .iter()
        .find(|hit| hit.kind == SymbolOccurrenceKind::Reference(SymbolReferenceKind::Type))
        .unwrap()
        .symbol;
    let definition = user.definitions()[0];
    let module = index.module(definition.module).unwrap();
    assert_eq!(module.path.relative(), "b/src/lib.rs");
    assert_eq!(module.file, FileVersion { file_id: 2, revision: 1 });
    assert_eq!(user.references().iter().filter(|edge| edge.owner == Some(3)).count(), 2);
    assert!(signature
        .iter()
        .all(|hit| hit.kind != SymbolOccurrenceKind::Reference(SymbolReferenceKind::Call)));

    // 限定在 B 的 crate 根模块查特征及其实现头部，再取得实现目标。
    let draw = index
        .find(SymbolQuery {
            kind: Some(SymbolKind::Trait),
            crate_instance_id: Some(102),
            module_path: Some(&[]),
            ..SymbolQuery::named("Draw")
        })
        .next()
        .unwrap();
    let implementation = draw.implementations()[0];
    assert_eq!(index.module(implementation.location.module).unwrap().path.relative(), "b/src/lib.rs");
    let implemented_for = implementation.self_type.unwrap();
    assert_eq!(index.symbol(implemented_for).unwrap().name(), "User");

    // 直接查询索引中已传来的调用关系，可以继续跨模块查询和反查。
    assert_eq!(calls(&index, 3, 2), [6]);
    let check = index.find(SymbolQuery::named("check")).next().unwrap();
    let callers: BTreeSet<_> = check
        .references()
        .iter()
        .filter(|edge| edge.kind == SymbolReferenceKind::Call)
        .filter_map(|edge| edge.owner.and_then(|id| index.symbol(id)))
        .map(|caller| caller.name())
        .collect();
    assert_eq!(callers, BTreeSet::from(["load", "run", "save"]));
}
# #[cfg(not(feature = "json"))]
# fn main() {}
```

<a id="symbol-index-query-reference"></a>

### 常用查询和注意事项

| 要查的信息 | 调用方式 | 可运行示例 |
| --- | --- | --- |
| 一个已知编号的符号，或某 crate 下同名候选 | `index.symbol(id)`。按名称用 `index.find(SymbolQuery { kind, crate_instance_id, module_path, .. })` | [查静态项 LIMIT](#symbol-index-local-queries) |
| 原文件的一个字节位置，或区间里的符号 | `index.at(file, byte)` 和 `index.in_range(file, start..end)` | [查类型标注和使用位置](#symbol-index-local-queries) |
| 声明、定义和源码所在文件 | `symbol.declarations()` 或 `symbol.definitions()`，再用 `index.module(location.module)` 取文件路径和修订号 | [从 A 的大纲跳到 B 的类型定义](#symbol-index-workspace-sync) |
| 静态项显式类型的构成 | `symbol.static_type()` 取整个标注范围，在该范围查 `StaticType` 引用 | [查 LIMIT 的 Count 类型](#symbol-index-local-queries) |
| 特征由哪些类型实现 | `trait_symbol.implementations()`，按 `location` 跳到实现头部，按非空的 `self_type` 找目标类型 | [查 Draw 的实现](#symbol-index-workspace-sync) |
| 一个函数调用了谁，谁调用了它 | 用 `outgoing()` 跟随 `target`，用 `references()` 反查 `Call` 并跟随 `owner` | [逐层调用与反查](#symbol-index-workspace-sync) |
| 所选大纲条目或语法节点涉及哪些符号 | 本地用 `in_outline`、`in_syntax`。远端用 `archive.bind_symbols(&index)?.in_record(record_id)` | [本地选择视图](#symbol-index-local-queries) · [远端选择大纲记录](#symbol-index-workspace-sync) |

- **精确查询。** `find` 按完整名称返回候选，可用 `kind`、`crate_instance_id` 和 `module_path` 收窄，根模块的路径段为空。`find` 对每个匹配的符号编号返回一次。`at` 和 `in_range` 保留同一文件在多个模块中的位置命中，可从 `module(hit.location.module)` 得到命中的实例和逻辑路径。已得到符号编号时用 `symbol(id)`。对调用点或别名用 `at(FileVersion, byte)`，结果的 `symbol` 是提交事实时确定的目标。`in_range` 只返回完整落入给定半开区间的命中。
- **定位和继续查。** `SymbolLocation::module` 是本索引的模块编号。经 `module(id)` 可取实际文件、逻辑路径和 Rust 版本（edition），再用原始 UTF-8 字节位置打开相应版本的语法树或大纲。静态项的 `static_type()` 给出整个显式类型标注的位置，区间内的 `StaticType` 引用可以指向多个组成类型。特征（trait）的 `implementations()` 直接给出实现头部位置，可选择沿 `self_type` 读取具体类型。
- **级联（cascade）和多级查询（multi-hop query）。** 从签名位置的命中取得目标，再读该目标的定义或所属模块，就完成一次级联。进一步用 `outgoing()` 逐级跟随 `target`。设置最大层级并按当前快照中的编号去重，可以处理循环引用（cyclic reference）。`references()` 从目标反查引用位置，有 `owner` 时可继续反查调用方或使用者。索引能回答提供者已记录的函数体关系，大纲选中范围始终以名称或签名为界。
- **身份和覆盖。** 语义快照版本与文件修订号各自分配。同一范围的稳定模块编号及符号编号跨版本指向同一实体。新增实体使用新编号。工作区有多个构建目标或配置时，按实际编译实例输入各棵逻辑模块树。构建过程中缺源码、遇到未知配置或未覆盖模块时，覆盖标记可为假。没有语义事实的远端可以从收到的索引恢复全部已记录关系。
- **比较与传输。** `compare` 比较同一范围内任意两个已构建版本。相同版本和内容具有空差异（empty diff），同版标识发生内容冲突时返回错误。仅文件修订号、内容摘要等来源证据变化时，语义差异可为空，补丁仍推进到目标快照。差异用于展示前后记录，补丁只编码重放所需的变化和摘要。多位接收端（receiver）持有同一基础版本时可共享同一对编码结果。
- **自动验证。** `apply_patch` 核对档案类别、范围、版本、预算和两端摘要（digest），返回完整新版档案。失败保留原快照。索引、模块结构、语法树和大纲的补丁各自匹配自己的基础数据。应用可以独立缓存并在匹配时组合展示。`bind_symbols` 核对文件版本、Rust 版本、原文及索引位置。`in_record` 核对所选档案记录的范围。本地解析器可从残缺函数恢复签名。远端大纲缺少可确认的函数主体或分号边界时，仅按名称定位声明与定义。多个语义快照共享同一份文件时，调用方用本轮范围和语义版本选取索引，文件字节相同也可能对应不同的跨库绑定。
- **档案和限额。** `SymbolIndex`、`SymbolDiff`、`SymbolPatch` 使用档案格式 3。先通过 `capture_symbol_index` 或 `capture_symbol_update` 生成档案，再用配置的 `Codec` 编解码。差异根记录含范围和新旧语义版本。差异中的旧侧使用 `remove_` 前缀，同键更新也保留该旧侧。补丁同键更新只发新版记录，删除使用 `remove_`。优先从只读索引和公开差异借用结构化结果。保留合适的 `SymbolLimits` 与 `ArchiveLimits`，只给实际需要的大小。应用负责认证发送方，远端大纲的签名等语法信息来自可信生成端捕获的视图。
