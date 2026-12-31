# PeekSort 双端通用预览引擎架构规范（macOS + Windows）

> **文档状态**：Phase 4 架构基准真相源（SSOT）  
> **配套格式真相源**：`SharedPreviewEngine/formats.json`（`schema_version: 1`，共 400 项无冲突扩展名，18 项文档包，5 组规范人群预设 `persona_presets`）  
> **适用范围**：`SharedPreviewEngine/`（共享 Rust 核心 + 进程外沙箱 Worker + Bench CLI + C ABI + macOS XCFramework）、`PeekSort/`（macOS Swift 6 + XPC Service 打包模板）、`PeekSortWindows/`（Windows Tauri 2 + Rust）

---

## 1. 产品红线与设计目标

PeekSort 的核心体验是「**纯键盘、零等待、零焦虑地审阅并清理海量文件**」。无论文件是 12KB 的配置文件还是 10GB 的日志文件、4K 电影、量化大模型权重或百万行 Parquet 数据集，用户按下 `↓`/`J` 切到该文件时，主画布必须在 **< 1 秒内**呈现足以支撑 `D`（移入废纸篓）/ `M`（归档）/ `↓`（跳过）决策的高信噪比首屏，且快速连按方向键时 **零卡顿、零内存飙升、零崩溃**。

### 不可违背的工程护栏

| 护栏维度 | 强制约束 |
| :--- | :--- |
| **100% 纯本地离线** | 严禁任何网络请求、云端上传、遥测上报或在线渲染服务。 |
| **零 AI / 零 LLM** | 不引入任何端侧大模型推理（无 MLX / Ollama / llama.cpp 推理）；`.gguf` / `.safetensors` 仅做 O(1) 二进制头元信息审阅以便用户辨识和清理。 |
| **沙箱与删除安全** | 兼容 macOS App Sandbox 与 Windows AppContainer；删除一律走系统废纸篓/回收站并记录事务级撤销；压缩包内单文件速览统一流式落盘至会话隔离临时槽位，切走即焚。 |
| **许可证合规** | 仅允许 Permissive（MIT / Apache-2.0 / BSD / ISC / zlib）或严格隔离动态链接的 LGPL-2.1+ 原生内核；严禁 GPL-only 静态混编污染宿主应用。 |
| **9 大扫描分类不变** | 严格保持 9 大顶级 `ScanFileType`（`images`, `videos`, `audio`, `documents`, `archives`, `installers`, `design`, `plainText`, `other`）与左侧 `0–9` 键盘切片（`0` 固定为全部文件）。 |
| **零扩展名冲突** | 双端共享唯一 `formats.json`：严禁破坏 `.ts -> plainText`（TypeScript）、`.mm -> plainText`（Objective-C++）等历史强约定；彻底修复 macOS 10 项 `documentPackageExtKeys` 归类缺口。 |

---

## 2. 双端 Monorepo 工程布局

通过「**一份共享 Rust 核心 + 一份单一格式真相源 + 双端极薄原生壳**」，彻底消除 macOS 与 Windows 在分类、魔数探测和 O(1) 结构解析上的逻辑漂移：

```text
PeekSort/
├── SharedPreviewEngine/                     # 跨平台预览引擎单一真相源
│   ├── formats.json                         # 400 项格式分类/文档包/预览层级/魔数 + 5 组 persona_presets SSOT
│   ├── ARCHITECTURE.md                      # 本文档：架构、内核矩阵、C ABI、XCFramework 与演进路线
│   ├── Cargo.toml                           # Rust Workspace 入口
│   ├── scripts/
│   │   └── build_macos_xcframework.sh       # 离线可复现 arm64-apple-darwin XCFramework 构建脚本
│   ├── dist/
│   │   └── CPeekSortPreviewCore.xcframework # 标准 macOS XCFramework 产物（staticlib + header + modulemap）
│   └── crates/
│       ├── peeksort-preview-core/           # 共享纯 Rust 核心（rlib + staticlib + cdylib）
│       │   ├── include/
│       │   │   └── peeksort_preview_core.h  # 供 macOS Swift / C 调用的稳定 C ABI 头文件
│       │   └── src/
│       │       ├── lib.rs                   # 公共 Rust API 导出
│       │       ├── byte_source.rs           # 无状态定位读 ByteSource + BudgetedByteSource
│       │       ├── format_registry.rs       # 编译期嵌入 formats.json（含 persona_presets）+ Magic Sniffer
│       │       ├── provider.rs              # PreviewSource / PreviewStage / PreviewPayload / Registry
│       │       ├── supervisor.rs            # 进程外 Worker 守护进程（超时强杀 / 崩溃自愈 / <200ms L4 降级）
│       │       ├── ffi.rs                   # Panic-safe extern "C" FFI 边界
│       │       └── providers/               # 零全量读 O(1) L2 解析器集合
│       │           ├── virtual_text.rs      # 10GB 字节偏移 & 比例跳转虚拟窗口文本读取器
│       │           ├── virtual_hex.rs       # 10GB 通用虚拟十六进制 + Shannon 熵 + 可打印字符串提取
│       │           ├── geometry.rs          # O(1) 3D/CAD 几何统计 + 2D 归一化线框投影（STL/OBJ/PLY/DXF/GCODE）
│       │           ├── gguf.rs              # GGUF 模型头元数据解析（<= 64KB）
│       │           ├── safetensors.rs       # Safetensors 8B LE + 有界 JSON 头解析
│       │           ├── torrent.rs           # 纯 Rust Bencode 种子清单解析
│       │           ├── parquet.rs           # 纯 Rust O(1) Parquet Thrift Compact Schema + 压缩页 RowGroup0 解析
│       │           └── binary_inspector.rs  # Mach-O/ELF/PE/WASM/SQLite/ZIP/PCAP/QCOW2/VMDK/DMG
│       ├── peeksort-preview-worker/         # 进程外沙箱隔离 Worker 可执行文件（4B BE Length-Prefixed JSON IPC）
│       │   └── src/main.rs
│       └── peeksort-preview-bench/          # 可复现离线微基准 CLI（4.5 GiB 稀疏文件/Parquet/CAD/GGUF/Torrent）
│           └── src/main.rs
│
├── PeekSort/                                # macOS 原生薄壳（Swift 6 + SwiftUI + AppKit）
│   ├── Package.swift                        # .binaryTarget 链接 Frameworks/CPeekSortPreviewCore.xcframework
│   ├── Frameworks/
│   │   └── CPeekSortPreviewCore.xcframework # 同步自 SharedPreviewEngine/dist/
│   ├── Packaging/
│   │   └── XPCPreviewWorker/                # com.peeksort.mac.PreviewWorker.xpc 打包模板与最小沙箱权限
│   └── Sources/PeekSortCore/
│       ├── Models/FormatRegistry.swift      # 与 formats.json 1:1 强校验对齐的 Swift 单一注册表（含 5 组人群预设）
│       ├── Models/FileItem.swift            # 委托 FormatRegistry，无重复后缀表
│       ├── Scanner/BulkScanner.swift        # 委托 FormatRegistry 生成零分配 InlineASCIIKey 查找表
│       └── Preview/
│           ├── RustPreviewCoreBridge.swift  # Swift 6 Sendable 封装，直调 CPeekSortPreviewCore C ABI
│           ├── IsolatedDecodeWorker.swift   # 进程外沙箱守护 Actor（XPC-ready Transport / 超时强杀 / 自愈）
│           └── ...                          # IOSurface + Metal + VideoToolbox + QuickLook + ImageIO + PDFKit
│
└── PeekSortWindows/                         # Windows 原生薄壳（Tauri 2 + Rust + React/WebView2）
    └── src-tauri/
        ├── Cargo.toml                       # 原生直连 path = "../../SharedPreviewEngine/crates/peeksort-preview-core"
        └── src/
            ├── models.rs                    # 委托 peeksort_preview_core::FormatRegistry
            ├── platform/worker_sandbox.rs   # Win32 Job Object（512 MiB 硬限 + KILL_ON_JOB_CLOSE）+ Supervisor 门面
            ├── preview/                     # DXGI + D3D11VA + MediaFoundation + WIC + IThumbnailProvider + 有界大图/视频
            └── parsers/                     # Windows 端 Office/OLE2/国际文档复用与渐进迁移
```

### 双端薄壳硬件与安全映射对照

| 系统能力 | macOS 原生薄壳（`PeekSort/`） | Windows 原生薄壳（`PeekSortWindows/`） |
| :--- | :--- | :--- |
| **共享核心接入** | `staticlib` / XCFramework + `peeksort_preview_core.h` C ABI FFI | Rust Cargo `rlib` 原生零开销直连 |
| **进程外沙箱隔离** | XPC Service（`com.peeksort.PreviewWorker.xpc`，无网络权限，独立地址空间） | Low-Integrity AppContainer 子进程 + Win32 Job Object（硬限 RAM/CPU/句柄） |
| **零拷贝像素/帧传输** | `IOSurface` 跨进程共享句柄 -> Metal / `CALayer` 直接上屏 | `DXGI` Shared Surface / Named Shared Memory Section -> WebView2 / Native HWND 合成 |
| **硬件视频解码** | `AVFoundation` + `VideoToolbox`（H.264 / HEVC / ProRes / AV1） | `MediaFoundation` + `D3D11VA` / `DXVA2` 硬解 |
| **L1 图片/缩略图** | `ImageIO`（`CGImageSourceCreateThumbnailAtIndex`）+ `QuickLookThumbnailing` | WIC（Windows Imaging Component）+ Shell `IThumbnailProvider` / `IShellItemImageFactory` |
| **L1 文档/PDF** | `PDFKit` + `QLPreviewView`（严格由 AppKit 顶层拦截键盘焦点） | `PDFium`（BSD-3）离线渲染 + WebView2 沙箱视图 |
| **L1 3D 场景** | `SceneKit` / `ModelIO`（USDZ/OBJ/DAE/STL 原生硬渲染） | 轻量离线 WebGL2 / wgpu 视口 + 嵌入缩略图优先 |

---

## 3. 五层通用预览引擎架构

```mermaid
flowchart TD
    subgraph L1["Layer 1: ByteSource（无状态定位 I/O 与预算控制）"]
        BS1["PositionedFileSource\nUnix pread / Windows seek_read"]
        BS2["BudgetedByteSource\n硬字节预算上限 + AtomicBool 取消令牌"]
        BS3["ArchiveSlotSource / MemorySource\n流式解压临时槽位 / 内存切片"]
        BS1 --> BS2
        BS3 --> BS2
    end

    subgraph L2["Layer 2: FormatRegistry（单一真相源 + 魔数嗅探）"]
        FR1["formats.json 编译期嵌入表\n400 格式 / 9 ScanFileType / 18 文档包"]
        FR2["Magic-Byte Sniffer\n读取 <= 4KB 头部与尾部挽救无后缀/误后缀"]
        FR1 <--> FR2
    end

    subgraph L3["Layer 3: 四级渐进 PreviewProviderRegistry"]
        T1["Tier L1: OS 原生零拷贝硬解\nImageIO / AVFoundation / PDFKit / WIC / MF"]
        T2["Tier L2: Rust O(1) 有界结构解析\nVirtualText / GGUF / Safetensors / Torrent / Parquet / ZIP-EOCD / 3MF / OFD"]
        T3["Tier L3: 沙箱重型编解码内核\nFFmpeg LGPL / libarchive / OpenEXR / CAD / DjVu / CAJ"]
        T4["Tier L4: 通用头尾二进制检查器\nMach-O / ELF / PE / DMG / VMDK / QCOW2 / 零白屏兜底"]
        T1 -->|"返回 nil / 不支持"| T2
        T2 -->|"需要重型解码或 Refined"| T3
        T3 -->|"损坏 / 加密 / 超时降级"| T4
    end

    subgraph L4["Layer 4: 进程外沙箱隔离与零拷贝 IPC"]
        IPC1["macOS: XPC Service + IOSurface + 超时 Watchdog"]
        IPC2["Windows: AppContainer + Job Object + DXGI / Shared Section"]
    end

    subgraph L5["Layer 5: 虚拟化渲染舞台（两阶段 Initial -> Refined）"]
        UI1["macOS SwiftUI + Metal / AppKit 顶层键盘拦截"]
        UI2["Windows Tauri WebView2 + 虚拟视口 + Native Overlay"]
    end

    L1 --> L2 --> L3 --> L4 --> L5
```

### 各层核心契约

1. **Layer 1 `ByteSource`**：
   - 严禁使用共享游标 `seek + read`（多线程/取消重入会产生竞态）；强制基于无状态定位读 `read_at(offset: u64, buf: &mut [u8])`（Unix `FileExt::read_at` / Windows `FileExt::seek_read`）。
   - 所有 L2 解析器必须通过 `BudgetedByteSource` 访问文件，内置 **硬读取总量上限**（如 `max_total_bytes = 2 MiB`）与 **`Arc<AtomicBool>` 取消令牌**，单次 `read_at` 超额直接返回 `BudgetExceeded`，从数学上杜绝 10GB 文件 OOM。
2. **Layer 2 `FormatRegistry`**：
   - 编译期直接通过 `include_str!("../../../formats.json")`（Rust）及单元测试强校验的 `FormatRegistry.swift`（Swift）加载，保证 100% 零漂移。
   - **后缀优先 + 魔数挽救**：已知文本/源码后缀（如 `.ts`、`.mm`）绝不被二进制魔数劫持；未知/无后缀或 `.bin`/`.dat`/损坏后缀文件触发头尾魔数嗅探（如识别出 `GGUF`、`PAR1`、`SQLite format 3`、`PK\x03\x04`、`%PDF-`、`koly`）。
3. **Layer 3 四级 `PreviewProviderRegistry`**：
   - **两阶段流式生命周期**：`PreviewStage::Initial`（目标 `< 150ms` ~ `< 1s`，绝不阻塞键盘切项）与 `PreviewStage::Refined`（后台异步增强高清帧/完整波形/深层结构，用户按键切换即刻置位取消令牌并丢弃结果）。
   - **严格降级链**：高优先级 Provider 返回 `None` 或超时后无缝回落下一级，直至 `L4` 二进制/元数据检查器兜底，**全应用零空白画布**。
4. **Layer 4 进程外沙箱 IPC**：
   - 所有非内存安全 C/C++ 内核（FFmpeg、libarchive、OpenEXR、CAD、DjVu、旧版二进制格式）在 Phase 2+ 全部迁入独立 Worker 进程（macOS XPC / Windows AppContainer + Job Object），配置硬内存上限（例如 512MB）与硬超时（单帧 2s），崩溃自动拉起并在主 UI 无缝回落至 L4 卡片。
5. **Layer 5 虚拟化渲染舞台**：
   - 主 UI 永远只持有「**当前视口可见的一屏数据**」（如文本 120 行、表格 100 行、压缩包 200 项、视频 6–12 张关键帧），严禁将全量字符串/数组序列化过 FFI 或 Tauri IPC。

---

## 4. 10GB < 1s 零卡顿工程规范（七大魔鬼文件专项方案）

| 魔鬼文件类别 | 典型格式与 10GB 场景 | 零卡顿 O(1) 首屏策略（< 1s） | 内存上界 & 复杂度 | 异步 Refined / 交互能力 |
| :--- | :--- | :--- | :--- | :--- |
| **1. 超大文本 / 日志 / JSONL / CSV** | `.log`, `.txt`, `.json`, `.jsonl`, `.csv`, `.sql`, `.har`, `.crash` | **Virtual Byte-Offset Window**：仅 `read_at(offset, 64KB)`；用 SIMD `memchr` 快速定位行边界；向前/向后回退最多 4 字节对齐 UTF-8 字符边界；采样前 8KB 自动判定 UTF-8 / UTF-16 BOM / GB18030 / Shift-JIS；滑动条按字节比例定位任意偏移（支持 3.5GB 处 `< 50ms` 瞬跳）。 | 内存 `< 2 MB`<br>时间 `O(window)` | 后台按 16MB 稀疏块增量建立行号锚点表；支持按字节偏移流式正则过滤。 |
| **2. 超大视频 / 冷门封装与电影 RAW** | `.mkv`, `.mp4`, `.mov`, `.mxf`, `.avi`, `.ts`(m2ts/mts), `.vob`, `.braw`, `.r3d` | **头尾索引直读 + fMP4 零转码重封装**：仅解封装容器头尾（`moov`/`Cues`/索引表）提取时长、分辨率、编码、音轨/字幕轨；优先直接从关键帧（I-Frame）通过 `VideoToolbox` / `D3D11VA` 抽 6 张缩略图；兼容编解码（H.264/HEVC/AAC）以 `-c copy` 零重编码流式重封装为 fMP4 分片秒播。 | 内存 `< 64 MB`<br>首屏 `< 400 ms` | 按需流式喂给原生播放器（macOS `AVPlayer` / Windows `MediaFoundation`）；冷门编码（RV40/VC-1/BRAW）回落多帧 Filmstrip + 轨道卡片。 |
| **3. 超大压缩包 / 多层归档** | `.zip`, `.7z`, `.rar`, `.tar`, `.tar.zst`, `.tar.gz`, `.cbz`, `.cb7`, `.torrent` | **尾部目录直跳 + 增量分页**：ZIP 仅读尾部 `65KB` 找 EOCD/ZIP64 Central Directory（10GB ZIP 读目录 `< 20ms`）；7z 仅读 32B 头 + 尾部 Packed Header；TAR/流式压缩按需扫描前 500 条先上屏；`.torrent` 纯 Rust Bencode O(1) 解析文件树。 | 内存 `< 16 MB`<br>ZIP/7z `O(dir)` | 压缩包内单文件速览统一经 `libarchive` 恒定内存（64KB 缓冲）流式解压至 `PeekSortArchivePreview/<session>/`，复用同一 `PreviewProviderRegistry`，切走即删。 |
| **4. 超大图 / RAW / 分层设计与 HDR** | `.psb`, `.psd`, `.tif`, `.dng`, `.cr3`, `.iiq`, `.3fr`, `.exr`, `.procreate`, `.clip` | **嵌入预览直提 + 下采样金字塔**：优先 O(1) 提取内嵌 JPEG/PNG 缩略图（RAW EXIF/IFD、PSD Image Resource Block `0x040C`/合成图层、Procreate `QuickLook/Thumbnail.png`、Clip SQLite 缩略图）；常规大图使用 `CGImageSourceCreateThumbnailAtIndex` / WIC `IWICBitmapScaler` 限制最大边 2048px，严禁全像素解码。 | 内存 `< 48 MB`<br>首屏 `< 250 ms` | 放大检视时切入 **Tiled Pyramid**，仅解码当前视口对应 512×512 瓦片并上传 GPU 纹理。 |
| **5. 超大列存 / 数据库 / 科学矩阵** | `.parquet`, `.sqlite`, `.db`, `.h5`, `.hdf5`, `.npy`, `.npz`, `.sav`, `.dta`, `.mat` | **头尾 Schema 直读 + 列式分页**：Parquet 仅读头 4B `PAR1` + 尾 8B（4B FooterLen + `PAR1`）及 Thrift FileMetaData 立即展示列名、类型、RowGroup 数与压缩比；SQLite 以 `READONLY` + `immutable` 仅查 `sqlite_master` 与 `SELECT * LIMIT 100`；NumPy `.npy` 仅读前 4KB dict header 展示 dtype 与 shape。 | 内存 `< 8 MB`<br>首屏 `< 50 ms` | 翻页按 RowGroup / `OFFSET` 惰性拉取单页数据，绝不将千万行加载进内存。 |
| **6. 超大 AI 权重与磁盘/虚拟镜像** | `.gguf`, `.safetensors`, `.onnx`, `.pt`, `.dmg`, `.iso`, `.vmdk`, `.qcow2`, `.vhd`, `.vhdx` | **固定头尾描述符解析**：GGUF 仅读前 64KB 提取魔数、版本、张量数、KV 元数据（架构/模型名/量化类型/上下文长度）；Safetensors 读前 8B LE 长度 + 有界 JSON Header 统计 dtype 分布；DMG 仅读尾部 512B `koly` Trailer；QCOW2/VMDK/VHD 读前 4KB/尾 512B 提取虚拟容量与挂载格式。 | 内存 `< 4 MB`<br>首屏 `< 15 ms` | 零全量读取、零权重反序列化、零 `pickle` 代码执行（彻底杜绝 PyTorch `.pt`/`.ckpt` 恶意反序列化风险）。 |
| **7. 超大 3D / CAD / BIM 模型** | `.usdz`, `.glb`, `.obj`, `.stl`, `.ply`, `.3mf`, `.step`, `.dwg`, `.rvt`, `.blend`, `.max` | **嵌入缩略图秒开 + 渐进 LOD 采样**：3MF（ZIP `Metadata/thumbnail.png`）、RVT/MAX（OLE2 预览流）、BLEND（`TEST` 缩略图块）、SKP 优先 O(1) 提取预览图；STL/PLY/OBJ 仅读头/按步长采样顶点统计面数与包围盒，首屏渲染受限面数（`<= 100K` tris）预览。 | 内存 `< 64 MB`<br>首屏 `< 300 ms` | 后台沙箱按视口分辨率异步生成高精度 LOD 网格或 2D 正交线框投影（DXF/DWG/STEP）。 |

---

## 5. 12 大原生编解码与解析内核矩阵及许可证审计

所有原生内核均满足 **100% 离线、零网络、App Sandbox 兼容、商业闭源分发合规**：

| # | 内核名称 | 覆盖格式范围 | 预览层级 | 开源许可证 | 合规边界与链接方式 | 平台覆盖 |
| :-: | :--- | :--- | :-: | :--- | :--- | :--- |
| **1** | **peeksort-preview-core**（自研 Rust） | VirtualText、GGUF、Safetensors、Torrent、Parquet、Binary/Mach-O/ELF/PE/PCAP/DMG/VMDK/QCOW2、Magic Sniffer | L2 / L4 | 自研私有 | macOS `staticlib`（C ABI）；Windows `rlib` 直连 | macOS + Win |
| **2** | **OS Native Media & Image**（ImageIO/AVFoundation/PDFKit/WIC/MediaFoundation） | JPG/PNG/HEIC/WebP/RAW/PDF/MP4/MOV/MP3/M4A/FLAC/USDZ/Fonts | L1 | 系统内置 | 零额外体积、天然硬件加速与零拷贝 | macOS + Win |
| **3** | **FFmpeg（LGPL 严格裁剪版）** | MKV/WebM/AVI/FLV/WMV/MXF/VOB/OGV/APE/WV/DSF/DFF/MKA/AC3 + fMP4 重封装 | L3 | **LGPL-2.1+** | 禁用 `--enable-gpl`/`--enable-nonfree`（无 x264/x265）；独立动态库（`.dylib`/`.dll`）并置于沙箱 Worker 进程，开启 `VideoToolbox`/`D3D11VA` 硬解 | macOS + Win |
| **4** | **libarchive（含 zstd/lzma/bz2/rar5/7z）** | ZIP/RAR/RAR5/7Z/TAR/GZ/BZ2/XZ/ZST/LZ4/CAB/CPIO/LZH/CB7/CBR/CBT/ISO | L2 / L3 | **BSD-2-Clause** | 动态框架内置（无 GPL 传染），恒定 64KB 缓冲流式单条目解压 | macOS + Win |
| **5** | **PDFium** | PDF 离屏渲染、页数、文本抽取（Windows 主力；macOS 沿用原生 PDFKit） | L1 / L3 | **BSD-3-Clause** | Windows 端静态/动态链接，彻底摆脱系统缺少 PDF 预览器的问题 | Windows |
| **6** | **libsqlite3**（系统 / bundled） | `.sqlite`, `.sqlite3`, `.db`, `.clip`（内部 SQLite 缩略图） | L2 | **Public Domain** | 仅以 `SQLITE_OPEN_READONLY` 只读打开，严禁建 WAL/写锁 | macOS + Win |
| **7** | **Parquet / Thrift / HDF5-Lite Rust 解析器** | `.parquet`, `.h5`, `.hdf5`, `.npy`, `.npz`, `.sav`, `.dta`, `.mat` | L2 | **Apache-2.0 / MIT** | 纯 Rust O(1) 头尾元数据与列分页读取，无 C 内存越界风险 | macOS + Win |
| **8** | **OpenEXR / `exrs` + `image-rs` + LibRaw（LGPL）** | `.exr`, `.hdr`, `.tga`, `.dds`, `.ktx2`, `.fits`, `.3fr`, `.fff`, `.iiq`, `.x3f`, `.nrw` | L2 / L3 | **BSD-3 / MIT / LGPL-2.1** | `exrs`/GPU 纹理纯 Rust 零越界；专业中画幅 RAW 经动态库沙箱解码（首选内嵌 JPEG 缩略图） | macOS + Win |
| **9** | **OOXML / OLE2 / OFD / Ebook 解析器（自研 Rust/Swift）** | `.docx`/`.docm`/`.dotx`, `.pptx`/`.pptm`/`.potx`, `.xlsx`/`.xlsb`/`.xltx`, `.doc`/`.xls`/`.ppt`/`.msg`/`.hwp`/`.jtd`, `.ofd`, `.epub`/`.mobi`/`.azw3`/`.chm` | L2 | **MIT / 自研** | 基于 ZIP-EOCD 与 OLE2 MiniStream 定点提取文本与内嵌缩略图，避免全包解压 | macOS + Win |
| **10** | **QuickLook / Windows Shell IThumbnailProvider 桥接** | iWork（Pages/Key/Numbers）、macOS 文档包（Logic/Scrivener/Notability）、第三方已装 App 专有格式 | L1 / L3 | 系统内置 | 仅作为系统安全扩展桥接，受独立超时期限约束 | macOS + Win |
| **11** | **3D / CAD 轻量解析器（`gltf` / `stl` / `dxf` / OpenCASCADE-LGPL）** | `.glb`/`.gltf`, `.obj`, `.stl`, `.ply`, `.3mf`, `.gcode`, `.dxf`, `.step`/`.stp`, `.iges`, `.dwg` | L2 / L3 | **MIT / Apache-2.0 / LGPL-2.1** | Phase 1–2 纯 Rust 解析 3MF/GLB/STL/OBJ/DXF/GCode；Phase 3 沙箱接入 OCCT（LGPL 动态库）做 STEP/IGES 降采样网格化 | macOS + Win |
| **12** | **学术文档沙箱解码器（DjVuLibre / CAJ 解析器）** | `.djvu`, `.caj`, `.kfx` | L3 | **LGPL / BSD / MIT** | 独立进程外沙箱渲染首页与目录；严禁在主进程解析复杂压缩位图（防 CVE 内存破坏） | macOS + Win |

---

## 6. 精确 C ABI 与 JSON `PreviewPayload` 契约

为了保证 `@rust-core`、`@mac-sync`（Swift 6）和 `@win-sync`（Windows Tauri）在 Phase 1 即可 100% 对齐编译与联调，统一定义如下稳定契约：

### 6.1 C ABI 头文件契约（`include/peeksort_preview_core.h`）

- 所有导出函数均使用 `extern "C"` 且内部包裹 `std::panic::catch_unwind`，**严禁 Rust panic 跨 FFI 边界**。
- `ps_engine_version(void)` 返回静态只读 `\0` 结尾 UTF-8 版本号字符串（`const char *`），**严禁**传入 `ps_string_free`。
- 其余所有 `ps_*_json` 函数返回以 `\0` 结尾的堆分配 **UTF-8 JSON**（`char *`），调用方（Swift/C）使用完毕后 **必须** 调用 `ps_string_free(ptr)` 释放；输入空指针或内部异常时返回含 `{"ok": false, "error": "..."}` 的 JSON（绝不崩溃）。

```c
#ifndef PEEKSORT_PREVIEW_CORE_H
#define PEEKSORT_PREVIEW_CORE_H

#include <stdint.h>
#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/**
 * 返回静态只读 NUL 结尾 UTF-8 引擎版本号字符串（如 "0.1.0"）。
 * 注意：静态字符串，严禁传入 ps_string_free()！
 */
const char *ps_engine_version(void);

/**
 * 根据扩展名（可带或不带前导点，大小写无关）返回分类 JSON。
 * 返回 JSON 结构：FormatClassifyResponse
 */
char *ps_format_classify_json(const char *ext_utf8);

/**
 * 返回 `formats.json` 中的 5 组规范人群预设 JSON（供 macOS/Windows 设置页 1:1 同步）。
 * 返回 JSON 结构：PersonaPresetsResponse
 */
char *ps_persona_presets_json(void);

/**
 * 对本地文件执行 O(1) 有界预览探测（L2/L4 共享核心 Provider 链）。
 * max_budget_bytes == 0 时使用引擎默认安全预算（2 MiB）。
 * 返回 JSON 结构：PreviewInspectResponse（内嵌 tagged PreviewPayload）
 */
char *ps_preview_inspect_json(const char *path_utf8, uint64_t max_budget_bytes);

/**
 * 10GB 级虚拟字节偏移文本窗口读取（自动 UTF-8 边界与换行对齐，含上下页与进度导航信息）。
 * 返回 JSON 结构：VirtualTextWindowResponse
 */
char *ps_virtual_text_window_json(
    const char *path_utf8,
    uint64_t byte_offset,
    uint32_t max_bytes,
    uint32_t max_lines
);

/**
 * 按进度比例 ratio（0.0..=1.0，自动钳制）直接定位并读取 10GB 级虚拟文本窗口。
 * 供 UI 进度滑块（0%–100% Scrubber）实现 < 5ms O(1) 瞬跳。
 * 返回 JSON 结构：VirtualTextWindowResponse
 */
char *ps_virtual_text_ratio_json(
    const char *path_utf8,
    double ratio,
    uint32_t max_bytes,
    uint32_t max_lines
);

/**
 * 10GB 级通用虚拟十六进制、ASCII 对照、Shannon 熵与可打印字符串窗口读取。
 * max_bytes == 0 默认 4096 B（硬上限 64 KiB）；bytes_per_row == 0 默认 16（允许 8..=32）。
 * 返回 JSON 结构：VirtualHexWindowResponse；调用方必须使用 ps_string_free() 释放。
 */
char *ps_virtual_hex_window_json(
    const char *path_utf8,
    uint64_t byte_offset,
    uint32_t max_bytes,
    uint32_t bytes_per_row
);

/**
 * 释放所有由 ps_*_json() 函数返回的堆分配 UTF-8 JSON 字符串。
 * ptr == NULL 时安全无操作；严禁传入 ps_engine_version() 返回的静态指针。
 */
void ps_string_free(char *ptr);

#ifdef __cplusplus
}
#endif

#endif /* PEEKSORT_PREVIEW_CORE_H */
```

### 6.1.1 Phase 2 macOS XCFramework 打包布局（`CPeekSortPreviewCore.xcframework`）

由 `SharedPreviewEngine/scripts/build_macos_xcframework.sh` 以 `--release --offline` 模式编译 `arm64-apple-darwin` 静态库并打包输出至 `SharedPreviewEngine/dist/CPeekSortPreviewCore.xcframework`（供 `PeekSort/Package.swift` 通过 `.binaryTarget` 引入）：

```text
CPeekSortPreviewCore.xcframework/
├── Info.plist                                # CFBundlePackageType = XFWK, macos-arm64 LibraryEntry
└── macos-arm64/
    ├── libpeeksort_preview_core.a            # arm64 staticlib (含全部 _ps_* 符号)
    └── Headers/
        ├── peeksort_preview_core.h           # 唯一 C ABI 头文件
        └── module.modulemap                  # module CPeekSortPreviewCore { header "peeksort_preview_core.h"; export * }
```

### 6.2 JSON 响应与 `PreviewPayload` 契约

所有字段统一采用 **`camelCase`** 命名（与 macOS Swift `Codable` 及 Windows `#[serde(rename_all = "camelCase")]` 保持 100% 语义一致）：

#### 1) `FormatClassifyResponse`（`ps_format_classify_json`）
```json
{
  "ok": true,
  "extension": "gguf",
  "category": "installer",
  "scanType": "installers",
  "isDocumentPackage": false,
  "previewTier": "L2",
  "notes": "GGUF quantized ML model weights"
}
```
> 未知扩展名时：`category: "other"`, `scanType: "other"`, `isDocumentPackage: false`, `previewTier: "L4"`。

#### 2) `PersonaPresetsResponse`（`ps_persona_presets_json`）
```json
{
  "ok": true,
  "presets": [
    {
      "id": "daily",
      "titleEn": "Daily Cleanup",
      "titleZh": "日常高频清理",
      "enabledScanTypes": ["images", "videos", "audio", "documents", "archives", "installers"],
      "descriptionEn": "Default 6 everyday types: photos, videos, audio, documents, archives, and installers.",
      "descriptionZh": "默认 6 类日常高频格式：图片、视频、音频、文档表格、压缩包与安装包。"
    }
  ]
}
```
> 5 组规范预设 ID 固定为：`daily`、`photo_video`、`design_3d`、`dev_ai`、`academic`；`enabledScanTypes` 严格限定为 9 大 `ScanFileType` ID 子集，绝不改变 `0–9` 键盘切片语义。

#### 3) `VirtualTextWindowResponse`（`ps_virtual_text_window_json` / `ps_virtual_text_ratio_json`）
```json
{
  "ok": true,
  "window": {
    "fileSizeBytes": 4294967296,
    "requestedOffset": 3758096384,
    "actualStartOffset": 3758096390,
    "prevOffset": 3758030854,
    "nextOffset": 3758104512,
    "hasMoreBefore": true,
    "hasMoreAfter": true,
    "progressRatio": 0.875,
    "lineCount": 120,
    "eof": false,
    "encoding": "UTF-8",
    "newlineStyle": "LF",
    "lines": ["2026-12-30T04:59:00Z INFO ..."],
    "bytesRead": 8122,
    "isBinaryLikely": false
  }
}
```
> **向后兼容约束**：Phase 2 新增 `prevOffset`、`hasMoreBefore`、`hasMoreAfter`、`progressRatio`（`0.0..=1.0`）与 `lineCount`，完整保留 Phase 1 全部既有字段（`fileSizeBytes`、`requestedOffset`、`actualStartOffset`、`nextOffset`、`eof`、`encoding`、`newlineStyle`、`lines`、`bytesRead`、`isBinaryLikely`）。

#### 4) `PreviewInspectResponse` 与 Tagged `PreviewPayload`（`ps_preview_inspect_json`）

外层响应包裹 `stage`（`"initial"` / `"refined"`）、`providerId`（如 `"core.gguf"`）与内部 tagged `payload`（`#[serde(tag = "type", rename_all = "camelCase", rename_all_fields = "camelCase")]`）：

```json
{
  "ok": true,
  "providerId": "core.gguf",
  "stage": "initial",
  "bytesRead": 4096,
  "payload": {
    "type": "infoCard",
    "badge": "GGUF",
    "title": "Qwen2.5-7B-Instruct",
    "subtitle": "GGUF v3 · 291 tensors",
    "fields": [
      { "label": "Architecture", "value": "qwen2" },
      { "label": "Quantization", "value": "Q4_K_M" },
      { "label": "Tensor Count", "value": "291" },
      { "label": "Metadata KV", "value": "28" }
    ],
    "items": []
  }
}
```

核心共享 `PreviewPayload` 变体清单（Phase 1 冻结基准，向下兼容扩展）：

| `type` 标签 | 适用场景 | 核心字段 |
| :--- | :--- | :--- |
| `"virtualText"` | 超大文本/日志/代码/CSV 字节窗口 | `window: VirtualTextWindow`, `languageHint: string?` |
| `"infoCard"` | GGUF / Safetensors / Parquet / DMG / QCOW2 / VMDK / PCAP / Mach-O / ELF / PE / 通用元数据 | `badge: string`, `title: string`, `subtitle: string?`, `fields: [{label, value}]`, `items: [string]` |
| `"torrent"` | `.torrent` Bencode 清单 | `name: string`, `totalBytes: u64`, `fileCount: usize`, `announce: string?`, `comment: string?`, `createdAt: i64?`, `files: [{path, sizeBytes}]`, `truncated: bool` |
| `"parquet"` | `.parquet` 列存 Schema 与样本行预览 | `valid`, `fileSizeBytes`, `footerLength`, `footerLengthBytes`, `validHeaderMagic`, `validFooterMagic`, `version?`, `numRows?`, `rowGroupCount?`, `createdBy?`, `totalCompressedBytes?`, `totalUncompressedBytes?`, `columns[]`, `keyValueMetadata[]`, `headers[]`, `sampleRows[][]`, `fields[]`（详见第 7.2 / 8.1 节） |
| `"geometrySummary"` | 3D/CAD 几何统计与 2D 线框矢量预览（STL/OBJ/PLY/DXF/GCODE） | `format`, `fileSizeBytes`, `vertexCount`, `faceCount`, `entityCount`, `layerCount?`, `boundingBox?: {min, max}`, `isEstimated`, `units?`, `fields[]`, `previewSegments2D: [[f64;4]]`（详见第 8.3 节） |
| `"binaryInspector"` | 魔数嗅探结果与 L4 通用二进制安全兜底 | `detectedFormat: string`, `mimeHint: string?`, `magicHex: string`, `architecture: string?`, `fields: [{label, value}]` |
| `"unsupported"` | 权限拒绝 / 文件不存在 / 预算耗尽时的友好回落 | `reason: string` |

> **宿主桥接规则**：
> - **macOS（`PeekSort/`）**：Phase 1 通过 `FormatRegistry.swift` 与 `formats.json` 保持 1:1 强校验，并在 `PreviewPluginSystem.swift` 内将新 L2 Provider 映射为现有原生 `PreviewPayload.infoCard` / `.design` / `.markdown` / `.document`，实现零 UI 破坏；Phase 2 起通过 XCFramework 链接 `peeksort_preview_core.h` 直调 Rust 引擎。
> - **Windows（`PeekSortWindows/`）**：Phase 1 即在 `Cargo.toml` 直接依赖 `peeksort-preview-core`，`models.rs` 委托 `FormatRegistry` 分类，`preview/mod.rs` 直接消费 `peeksort-preview-core` 的 O(1) L2 Providers 并映射到前端已有 `PreviewPayload::InfoCard` / `PlainText` 契约，零前端破坏。

---

## 7. Phase 3 工程规范（进程外沙箱 IPC、Parquet 列式预览与大媒体守卫）

### 7.1 进程外沙箱 Worker IPC 协议 v1（`peeksort-preview-worker`）

为防止畸形/恶意大文件导致解析器崩溃、死循环或 OOM 拖垮宿主 UI，Phase 3 建立跨平台统一的进程外沙箱 Worker 协议，供 macOS `IsolatedDecodeWorker`（支持未来零改动切换 `.xpc` 传输层）与 Windows `WorkerSupervisor` + Win32 Job Object 共用。

#### 帧格式（Transport Framing）
- **通道**：子进程标准输入（`stdin` 请求流）与标准输出（`stdout` 响应流）；子进程严禁向 `stdout` 打印日志（诊断输出一律走 `stderr`）。
- **分帧**：**4 字节大端无符号整数（Big-Endian `u32`）长度前缀** + 紧随其后的 **UTF-8 JSON 字节载荷**。
- **防爆帧保护**：单帧最大长度硬限制为 `16 MiB`（`16 * 1024 * 1024`），超限立即断开并重启 Worker。

```text
+---------------------------+----------------------------------------+
|  payload_len: u32 (BE)    |  UTF-8 JSON Envelope (payload_len B)   |
+---------------------------+----------------------------------------+
```

#### 请求信封（Host -> Worker，`camelCase`）
```json
{
  "id": 42,
  "op": "inspect",
  "path": "/path/to/file.parquet",
  "byteOffset": null,
  "ratio": null,
  "maxBytes": null,
  "maxLines": null,
  "maxBudgetBytes": 2097152
}
```

| `op` 值 | 必需字段 | 语义 |
| :--- | :--- | :--- |
| `"ping"` | `id` | 健康探针，返回引擎版本号与 Worker PID |
| `"inspect"` | `id`, `path`, 可选 `maxBudgetBytes` | 执行共享 4-Tier O(1) `PreviewProviderRegistry::inspect_path` |
| `"virtual_text_window"` | `id`, `path`, `byteOffset`, `maxBytes`, `maxLines` | 读取字节偏移对齐的虚拟文本窗口 |
| `"virtual_text_ratio"` | `id`, `path`, `ratio`, `maxBytes`, `maxLines` | 按 `0.0..=1.0` 比例读取虚拟文本窗口 |
| `"virtual_hex_window"` | `id`, `path`, `byteOffset`, `maxBytes`, `bytesPerRow` | 读取 10GB 级二进制虚拟十六进制、Shannon 熵与可打印字符串窗口（详见第 8.2 节） |
| `"simulate_crash"` | `id` | 测试专用崩溃注入（`std::process::abort()`），验证守护进程自愈与 L4 降级 |
| `"simulate_hang"` | `id` | 测试专用挂起注入（长时间阻塞），验证超时强杀与自愈 |

#### 响应信封（Worker -> Host，`camelCase`）
```json
{
  "id": 42,
  "ok": true,
  "payload": { "...": "PreviewInspectResponse / VirtualTextWindow / PingInfo" },
  "error": null
}
```

#### 硬性 SLA 与隔离护栏
| 护栏维度 | 强制要求 |
| :--- | :--- |
| **单请求墙钟超时** | 默认 `<= 2000 ms`（可按测试/场景配置，例如单测 `150 ms`）；超时立即向子进程发送强杀信号（Unix `SIGKILL` / Windows `TerminateProcess` 或关闭 Job Object）。 |
| **内存与进程硬限** | Unix Worker 启动时通过 `RLIMIT_DATA` / `RLIMIT_AS`（视平台安全上限，不破坏 Rust 虚拟内存映射）叠加 `BudgetedByteSource` 约束；Windows 通过 Win32 Job Object 设置 `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE \| JOB_OBJECT_LIMIT_PROCESS_MEMORY`（默认 `512 MiB`）并在 `AssignProcessToJobObject` 后由 RAII `Drop` 托管。 |
| **崩溃/超时自愈 SLA** | 检测到 EOF / Broken Pipe / 超时强杀后，Supervisor 必须在 **`< 200 ms`** 内回收僵尸进程、返回结构化 **L4 `BinaryInspector` 降级载荷**（附带降级原因，绝不抛未捕获异常、绝不卡死主线程），并在下一次请求（或后台）自动拉起新 Worker。 |

---

### 7.2 Parquet Thrift Compact Protocol Schema 与 RowGroup 预览契约

`peeksort-preview-core/src/providers/parquet.rs` 采用**零第三方依赖纯 Rust Apache Thrift Compact Protocol（`TCompactProtocol`）解码器**，严格只读取文件尾部 Footer（`[file_len - 8 - footer_len .. file_len - 8]`，硬预算上限 **`4 MiB`**），绝不扫描 10GB 数据体。

#### 向下兼容的 `PreviewPayload::Parquet` 契约（`camelCase` JSON）
完整保留 Phase 1 既有字段（`fileSizeBytes`, `footerLength`, `validHeaderMagic`, `validFooterMagic`, `fields`），新增 Phase 3 完整 Schema 与样本行字段：

```json
{
  "type": "parquet",
  "valid": true,
  "fileSizeBytes": 1073741824,
  "footerLength": 4096,
  "footerLengthBytes": 4096,
  "validHeaderMagic": true,
  "validFooterMagic": true,
  "version": 2,
  "numRows": 12500000,
  "rowGroupCount": 16,
  "createdBy": "parquet-rs version 52.0.0",
  "totalCompressedBytes": 412876543,
  "totalUncompressedBytes": 1843200000,
  "columns": [
    {
      "name": "user_id",
      "physicalType": "INT64",
      "convertedType": null,
      "repetition": "REQUIRED",
      "codec": "ZSTD",
      "compressedBytes": 18432000,
      "uncompressedBytes": 100000000
    }
  ],
  "keyValueMetadata": [
    { "label": "pandas", "value": "{...}" }
  ],
  "headers": ["user_id", "score", "country"],
  "sampleRows": [
    ["1001", "98.5", "CN"],
    ["1002", "94.2", "US"]
  ],
  "fields": [
    { "label": "Format", "value": "Apache Parquet v2" },
    { "label": "Rows", "value": "12,500,000" }
  ]
}
```

#### 安全预算与双端表格渲染规则
- **Footer 预算**：最大 `4 MiB`；`keyValueMetadata` 最多保留 `32` 条（单值截断至 `256` 字符）；`columns` 最多提取 `128` 列。
- **RowGroup 0 样本行解码条件**：仅当 RowGroup 0 列块为 `UNCOMPRESSED` 且 Data Page v1 采用 `PLAIN` 编码时触发，严格限制 **单列 `<= 256 KiB`、最多 `24` 列、最多 `50` 行**（支持 `BOOLEAN`/`INT32`/`INT64`/`FLOAT`/`DOUBLE`/`BYTE_ARRAY`/`FIXED_LEN_BYTE_ARRAY`）。
- **双端宿主映射**：macOS（`ParquetPreviewProvider`）与 Windows（`preview/mod.rs`）统一将 `Parquet` 载荷映射为交互式 **`Spreadsheet`** 双工作表：
  - 若解码出 `headers` + `sampleRows`：Sheet 1 = **`Data Preview`**（展示前 50 行真实样本数据），Sheet 2 = **`Schema & Codecs`**（列：Name / Physical Type / Logical Type / Repetition / Codec / Compressed / Uncompressed）；
  - 若为 `ZSTD`/`SNAPPY`/`GZIP` 等压缩列仅解出 Schema：仍直接渲染 **`Schema & Codecs`** 表格与元信息摘要，零白屏、零 UI 退化。

---

### 7.3 10GB 有界渐进视频重封装与超高分辨率金字塔大图契约

#### 1) 10GB 非原生容器视频有界重封装守卫（MKV / AVI / MXF / FLV / WMV / VOB / OGV）
- **首屏硬预算**：非原生容器重封装（`remuxPlayablePreview` / Windows `video_decoder`）强制执行 **文件体积阈值 + 墙钟超时预算（`<= 800 ms`）与有界探测/预览片段上限**。
- **超大文件快速路径**：超过安全整包重封装阈值（如 `> 256 MB`）或探测超预算的 10GB MKV/AVI/MXF 文件，**立即跳过全文件重封装**，在 `< 500 ms` 内直接输出 `VideoToolbox` / `D3D11VA` / `FFmpeg` 关键帧 Filmstrip、时长、分辨率、编码与音字幕轨信息，确保连按方向键零卡顿。

#### 2) 超高分辨率金字塔大图渐进加载契约（`max(W, H) > 4096 px` 或 `> 20 MB`）
- **Tier 0 首屏下采样**：对 PSB / BigTIFF / 中画幅 RAW / 超大 PNG·JPEG 强制通过 `CGImageSourceCreateThumbnailAtIndex`（macOS）或有界降采样器（Windows）输出 **`<= 2400 px`** 首屏预览图，严禁直接将原始全分辨率位图（或数十 MB 原始 base64）塞入主内存或 WebView。
- **Tier 1 缩放局部高清解码（macOS `ImagePreviewStageView`）**：当用户将大图放大至 **`> 1.5x`** 或切换 **1:1 检视** 时，在 `DecodeExecutor` 后台按当前缩放档位与显存安全上限（例如 `<= 4800 px` 或视口区域裁切解码）异步加载高清层，并展示克制的 Graphite/Cobalt 分辨率档位徽章（严格使用 `PeekSortTheme` Token + `.monospacedDigit()`）；用户切走或重新平移缩放时立即取消旧解码任务。

---

## 8. Phase 4 专业解码、虚拟十六进制、3D/CAD 线框与 XPC 打包规范

### 8.1 Parquet 压缩数据页解码规范（`UNCOMPRESSED` / `SNAPPY` / `GZIP` / `ZSTD`）

Phase 4 将第 7.2 节的纯 Rust Parquet RowGroup 0 解码器从仅支持 `UNCOMPRESSED` 扩展至业界主流全压缩格式，同时严格防御恶意压缩炸弹：

- **支持压缩编解码器**：
  - `UNCOMPRESSED`：直读原始切片；
  - `SNAPPY`：零外部依赖纯 Rust Raw Snappy Block 解码器（完整校验 tag/offset/length 边界，零 `unsafe`）；
  - `GZIP`：`flate2::read::GzDecoder` + 有界 `Read::take`；
  - `ZSTD`：`ruzstd::decoding::StreamingDecoder` + 有界 `Read::take`。
- **支持页面类型**：
  - `DATA_PAGE`（v1）：整页载荷按列块 codec 解压后，顺序读取 definition/repetition levels 与 PLAIN values；
  - `DATA_PAGE_V2`：`repetition_levels` 与 `definition_levels` 在页面内保持**未压缩**直读，仅尾部 `values` 字节切片按列块 codec（除非 `is_compressed == false`）解压后解 PLAIN values。
- **防压缩炸弹硬预算**：
  - 单页解压硬上限：**`512 KiB`**（通过 `Take` 截断，严禁分配未校验的 `uncompressed_page_size`）；
  - 最大采样列数：**`<= 24` 列**；最大采样行数：**`<= 50` 行**；单列原始读取上限保持有界。
  - 双端零改动自动收益：macOS（`ParquetPreviewProvider`）与 Windows（`preview/mod.rs`）均直接将解出的 `headers` + `sampleRows` 渲染至 `Spreadsheet` 的 **`Data Preview`** + **`Schema & Codecs`** 双表。

---

### 8.2 10GB 通用虚拟十六进制与可打印字符串检查器契约（`VirtualHexWindow`）

为任意未知二进制、固件镜像、抓包文件或 10GB+ 原始数据提供 O(1) 零卡顿的底层检视能力（告别“二进制文件无法查看”）：

- **C ABI（第 8 个导出 `_ps_*` 符号）**：
  - `char *ps_virtual_hex_window_json(const char *path_utf8, uint64_t byte_offset, uint32_t max_bytes, uint32_t bytes_per_row);`
  - 内部 `catch_unwind` 保护；调用方必须以 `ps_string_free` 释放；
  - 默认 `max_bytes = 4096 B`（硬上限 **`64 KiB`**）；默认 `bytes_per_row = 16`（允许范围 `8..=32`）。
- **Worker IPC v1 Op**：`"virtual_hex_window"`
  - 请求字段：`{ "id": 7, "op": "virtual_hex_window", "path": "...", "byteOffset": 3758096384, "maxBytes": 4096, "bytesPerRow": 16 }`
- **精确 JSON 响应契约（`camelCase`）**：
```json
{
  "ok": true,
  "window": {
    "fileSizeBytes": 4831838208,
    "requestedOffset": 3758096384,
    "actualStartOffset": 3758096384,
    "bytesRead": 4096,
    "bytesPerRow": 16,
    "prevOffset": 3758092288,
    "nextOffset": 3758100480,
    "hasMoreBefore": true,
    "hasMoreAfter": true,
    "progressRatio": 0.7778,
    "shannonEntropy": 3.42,
    "rows": [
      {
        "offset": 3758096384,
        "hex": "47 47 55 46 03 00 00 00 00 00 00 00 00 00 00 00",
        "ascii": "GGUF............"
      }
    ],
    "extractedStrings": ["PeekSort-Marker-3.5GiB"]
  }
}
```
- **语义规则**：
  - `shannonEntropy`：基于当前窗口字节直方图计算的香农熵（`0.0..=8.0` bits/byte，便于瞬间分辨明文/压缩/加密数据）；
  - `extractedStrings`：扫描当前窗口连续可打印 ASCII 字符（长度 `>= 4`），最多保留 `64` 条；
  - 双端 UI（macOS `DesignAndQuickLookPreviewView` / Windows Binary Stage）均采用 Graphite & Cobalt 配色（零紫色）、`.monospacedDigit()` / `tabular-nums` 等宽列，支持 0%–100% 字节偏移滑块与 4KB 上/下翻页。

---

### 8.3 O(1) 3D / CAD 几何统计与 2D 线框投影契约（`PreviewPayload::GeometrySummary`）

为 CAD 工程图与 3D 制造模型提供零第三方 C++ 引擎依赖的毫秒级 O(1) 几何检查与矢量线框预览：

- **覆盖格式与预算**：Binary / ASCII **`STL`**、**`OBJ`**、**`PLY`**、ASCII **`DXF`**（`LINE`、`LWPOLYLINE`、`CIRCLE`、`ARC`）、**`GCODE`**（`G0`/`G1` 挤出/移动轨迹与 Z 切片层计数）；硬读取预算严格限制 **`<= 2 MiB`**（大文件按头段采样并置 `isEstimated: true`）。
- **精确 JSON 契约（`type: "geometrySummary"`，`camelCase`）**：
```json
{
  "type": "geometrySummary",
  "format": "DXF",
  "fileSizeBytes": 184320,
  "vertexCount": 1240,
  "faceCount": 0,
  "entityCount": 310,
  "layerCount": 6,
  "boundingBox": {
    "min": [0.0, 0.0, 0.0],
    "max": [120.0, 80.0, 12.0]
  },
  "isEstimated": false,
  "units": "mm",
  "fields": [
    { "label": "Format", "value": "AutoCAD DXF" },
    { "label": "Entities", "value": "310" },
    { "label": "Layers", "value": "6" }
  ],
  "previewSegments2D": [
    [0.05, 0.10, 0.95, 0.10],
    [0.95, 0.10, 0.95, 0.90]
  ]
}
```
- **矢量线框绘制规则**：
  - `previewSegments2D` 最多输出 **`400`** 条已归一化至 `[0.0, 1.0]` 正方形视口空间的等轴测（3D）或正交（2D DXF）投影线段 `[x1, y1, x2, y2]`；
  - macOS（SwiftUI `Canvas`）与 Windows（React `SVG`）均在冷静石墨实体表面上以钴蓝（`#2563EB` / Dark `#3B82F6`）绘制线框，并配合 `.monospacedDigit()` / `tabular-nums` 展示顶点数、面数、实体数、层数与包围盒尺寸。

---

### 8.4 macOS XPC Service 打包模板与全链路基准 SLA（`peeksort-preview-bench`）

#### 1) macOS XPC Service 发布包嵌入布局（`PeekSort/Packaging/XPCPreviewWorker/`）
```text
PeekSort.app/
└── Contents/
    ├── MacOS/PeekSort
    ├── Helpers/
    │   └── peeksort-preview-worker                       # 可选独立只读 Helper 二进制
    └── XPCServices/
        └── com.peeksort.mac.PreviewWorker.xpc/
            └── Contents/
                ├── Info.plist                            # CFBundlePackageType=XPC!, ServiceType=Application
                ├── _CodeSignature/                       # 使用 PreviewWorker.entitlements 独立签名
                └── MacOS/PreviewWorker
```
- **最小化沙箱权限（`PreviewWorker.entitlements`）**：
  - `com.apple.security.app-sandbox = true`；
  - **显式禁止网络**：不含 `com.apple.security.network.client` / `com.apple.security.network.server`；
  - **最小文件权限**：不直接申请全盘读写，仅接收主进程经由 Security-Scoped Bookmark / 只读文件描述符传递的单个待预览文件句柄。

#### 2) 可复现离线基准套件 SLA（`SharedPreviewEngine/crates/peeksort-preview-bench`）
通过 `cargo run --release --offline -p peeksort-preview-bench` 在临时目录自动构造全部合成魔鬼样本并输出 Markdown 延迟表，所有项强制满足 **`< 20 ms`** SLA：

| 基准项 | 合成样本规格 | 目标延迟 SLA |
| :--- | :--- | :---: |
| **4.5 GiB 稀疏文本跳窗** | 4.5 GiB 稀疏 `.log` @ `3.5 GiB` 偏移 | `< 20 ms` |
| **4.5 GiB 稀疏十六进制/字符串** | 4.5 GiB 稀疏 `.bin` @ `3.5 GiB` 偏移（4KB 窗 + 熵 + Strings） | `< 20 ms` |
| **压缩 Parquet（Snappy / GZIP / ZSTD）** | 真二进制 Parquet Thrift + 压缩数据页解码 50 行 | `< 20 ms` |
| **3D / CAD 线框投影（STL / DXF / GCODE）** | Binary STL 网格 + ASCII DXF 图元 + 多层 GCODE 路径 | `< 20 ms` |
| **AI 权重与种子清单（GGUF / Torrent）** | GGUF v3 元数据头 + 多文件 Bencode Torrent | `< 20 ms` |

---

## 9. Phase 1 – Phase 4 演进路线图

```mermaid
flowchart LR
    P1["Phase 1（已验收 ✅）\n统一真相源 + Rust Core + 双端对齐"]
    P2["Phase 2（已验收 ✅）\nXCFramework + 10GB 虚拟文本 + 5 人群预设"]
    P3["Phase 3（已验收 ✅）\n进程外沙箱 IPC + Parquet Thrift + 大媒体守卫"]
    P4["Phase 4（当前收官）\n压缩 Parquet + 10GB Hex + 3D/CAD 线框 + XPC + Bench"]
    P1 --> P2 --> P3 --> P4
```

| 阶段 | 核心里程碑 | 验收量化指标 |
| :--- | :--- | :--- |
| **Phase 1（已验收 ✅）** | 1. 确立 `SharedPreviewEngine/formats.json`（400 格式，18 文档包，0 冲突）；<br>2. 构建 `peeksort-preview-core`（`ByteSource`、`FormatRegistry`、`PreviewProviderRegistry`、6 大 O(1) L2 Provider、C ABI）；<br>3. macOS `FormatRegistry.swift` 单一化重构 + 补齐 10 项文档包 + 新增 L2 插件 + `ArchiveEntryPreviewer` 统一走注册表；<br>4. Windows `PeekSortWindows` 直连 `peeksort-preview-core` 实现双端 100% 分类与 O(1) 预览对齐。 | - 双端 400 项扩展名分类 100% 一致；<br>- 4.5 GiB 稀疏文本文件 3.5 GiB 偏移读窗 `0.41 ms`；<br>- Rust 17/17、macOS 111/111、Windows 94/94 全部通过。 |
| **Phase 2（已验收 ✅）** | 1. SSOT 扩展 5 组规范 `persona_presets`（`daily`/`photo_video`/`design_3d`/`dev_ai`/`academic`）；<br>2. Rust Core 升级 `VirtualTextWindow` 导航字段与 `read_window_at_ratio`，离线打包 `1.4 MB` `arm64` `CPeekSortPreviewCore.xcframework`；<br>3. macOS 正式通过 `.binaryTarget` 链接 `CPeekSortPreviewCore.xcframework`，上线 10GB 字节跳转栏、250ms 流式压缩包与 5 组人群预设；<br>4. Windows 暴露 `read_virtual_text_window_at_ratio` / `get_persona_presets`，上线 React 10GB 滑块、有界 tarball 与 5 组人群预设。 | - 双端 400 格式 + 5 组 `persona_presets` 四向 100% 一致；<br>- macOS Swift 真实经由 C ABI FFI 跳转 4.5 GiB 稀疏文件 `2.16 ms`；<br>- Rust 19/19、macOS 115/115、Windows 96 Rust + 33 Web + Vite 构建全部绿灯。 |
| **Phase 3（已验收 ✅）** | 1. 落地跨平台 `peeksort-preview-worker` 进程外沙箱 IPC v1 与 `WorkerSupervisor`（macOS `IsolatedDecodeWorker` + Windows Win32 Job Object 512 MiB 硬限）；<br>2. 落地零依赖纯 Rust Parquet Thrift Compact Protocol Schema + RowGroup 0 样本行解码，双端直出 `Spreadsheet`（Data + Schema 双表）；<br>3. 落地 10GB 有界视频重封装守卫与 `> 4096px` / `> 20 MB` 渐进金字塔大图缩放；<br>4. 重建并同步 `CPeekSortPreviewCore.xcframework` 至 `PeekSort/Frameworks/`。 | - `simulate_crash` 降级恢复 `0.19 ms`（macOS）/ `2.17 ms`（Rust），远低于 `200 ms` SLA；<br>- Parquet Thrift 真文件解码 `0.25 ms`（Swift FFI）/ `2.30 ms`（Rust）；<br>- 273/273 全部测试与 4 向一致性 100% 绿灯。 |
| **Phase 4（当前收官）** | 1. Parquet 支持 `UNCOMPRESSED` / `SNAPPY` / `GZIP` / `ZSTD`（v1 & v2 数据页，512 KiB 解压硬限）；<br>2. 落地 10GB 通用虚拟十六进制、Shannon 熵与可打印字符串检查器（第 8 个 C ABI 符号 + Worker IPC + 双端交互 UI）；<br>3. 落地 O(1) 3D/CAD（STL/OBJ/PLY/DXF/GCODE）几何统计与 2D 线框矢量预览（macOS Canvas + Windows SVG）；<br>4. 交付 macOS `XPCPreviewWorker` 打包模板与 `peeksort-preview-bench` 离线全链路基准 CLI。 | - 全部 8 个 `_ps_*` C ABI 符号就绪且 XCFramework SHA-256 双端一致；<br>- `peeksort-preview-bench` 全场景延迟 `< 20 ms`；<br>- 400 格式 + 18 包 + 9 分类 + 5 人群预设四向 100% 零回归。 |

### Phase 4 交付验收清单

- [ ] **Architecture (`@architect`)**：`SharedPreviewEngine/ARCHITECTURE.md` 完成压缩 Parquet、10GB Virtual Hex、3D/CAD `GeometrySummary`、XPC 打包布局与 Bench SLA 规范（`formats.json` 保持冻结）。
- [ ] **Rust Core, Worker, Bench & XCFramework (`@rust-core`)**：Snappy/GZIP/ZSTD Parquet v1/v2 解码、`VirtualHexInspector` + `ps_virtual_hex_window_json` + Worker `virtual_hex_window`、`GeometrySummary`（STL/OBJ/PLY/DXF/GCODE）、`peeksort-preview-bench`、重建 8 符号 `CPeekSortPreviewCore.xcframework` 且 `cargo test --offline` 100% 通过。
- [ ] **macOS (`@mac-sync`)**：同步新版 XCFramework、`RustPreviewCoreBridge` + `IsolatedDecodeWorker` 升级、10GB Hex/Strings Inspector UI、DXF/GCODE 线框 Canvas 视图、`PeekSort/Packaging/XPCPreviewWorker/` 模板、7 语言全量对齐、`swift build && swift test --no-parallel` 0 错误 0 警告。
- [ ] **Windows (`@win-sync`)**：`read_virtual_hex_window` Tauri 命令、`GeometryWireframe` 后端与 SVG 线框舞台、10GB Hex/Strings UI、7 语言全量对齐、`cargo test --offline` + `npm test` + `npm run build` 100% 绿灯。
- [ ] **终审验收 (`@verifier`)**：全协议一致、Bench 实测延迟表、8 符号 XCFramework SHA-256 一致、全双端测试与 4 向 400 格式/5 预设零回归。
