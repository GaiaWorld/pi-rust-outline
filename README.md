# pi-rust-outline

本库读取 Rust 源码，生成和比较具体语法树（CST）与模块大纲（module outline）。适合编辑器（editor）、源码浏览器（source browser）及文档工具（documentation tool）按原始位置展示语法、声明和注释（comment）。输入文件的内容、目录清单和构建配置由调用方提供。读取文件、解析 Cargo 清单、宏展开（macro expansion）和名称解析（name resolution）由调用方或其工具负责。

本库使用 Rust 2021。已验证的工具链（toolchain）为 `rustc 1.99.0-nightly (eff8269f7)`。验证范围包括默认、`syntax` 和 `json` 的调试配置，以及 `json` 的发布配置。

| 目标三元组（target triple） | 已验证范围 |
| --- | --- |
| `x86_64-unknown-linux-gnu` | Linux 原生编译和运行 |
| `wasm32-unknown-unknown` | 交叉编译（cross-compilation），在浏览器专用工作线程（Dedicated Web Worker）运行 |
| `x86_64-linux-android` | 交叉编译（cross-compilation），在 Android 9 API 28 虚拟设备运行 |
| `x86_64-pc-windows-msvc` | 交叉编译（cross-compilation）和链接（linking），在 Windows `10.0.26300.0` 原生运行 |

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
| `syntax` | 单文件解析（single-file parsing）、两种视图及其关联、目录大纲（directory outline）、逻辑模块树（logical module tree）、注释提取（comment extraction）、外部库依赖（external crate dependency）查询、快照（snapshot）、分页（pagination）、跨版本比较（diff）、字符图（text diagram）及自定义编解码器（codec） |
| `json` | 自动开启 `syntax`，增加基于 `serde_json` 的默认 JSON 编解码器（default JSON codec） |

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

启用 `syntax` 后，`comments::parse_syntax`、`parse_outline` 或 `parse_views` 可在生成选定视图时同步提取注释。用 `CommentIndex::from_syntax` 或 `CommentIndex::from_outline` 从已有结果建立注释索引（comment index）。`comments` 遍历完整注释，`for_outline` 和 `for_syntax` 查询确切归属的注释。用 `raw` 读取带符号的原始注释，`body` 读取正文，`owner` 查看可确认的归属。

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
    assert!(extracted.index().for_outline(&function)?
        .any(|comment| comment.raw() == "/// ``` mermaid"));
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

在 `diff::DiffInput` 中指定两端的快照（snapshot）标识和选区。用 `SyntaxDiff::compare` 比较具体语法树（CST）或词元（token），用 `OutlineDiff::compare` 比较文件、条目或实际构建中的逻辑模块。语法比较默认包含空白与注释，大纲比较默认关注声明。用 `status` 区分完整、部分和受预算（budget）限制的结果，已确认的变化仍可读取。以 `TextPatch::between` 取得可重放的 UTF-8 编辑，`apply` 要求创建补丁时的同一个旧原文对象及输出字节上限。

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
