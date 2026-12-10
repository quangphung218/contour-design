<p align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="assets/brand/contour-wordmark-dark.svg">
    <img src="assets/brand/contour-wordmark.svg" alt="Contour" height="56">
  </picture>
</p>

<p align="center">
  <a href="README.md">English</a> · <b>Tiếng Việt</b>
</p>

<p align="center">
  <b>Contour là app thiết kế trên desktop, chạy bằng chính coding agent AI đang dùng.</b><br>
  App dành cho designer, founder và developer làm trang web, slide, tài liệu trên máy mình, không tài khoản, không telemetry.
</p>

<p align="center">
  <a href="https://github.com/quangphung218/contour-design/actions/workflows/ci.yml"><img alt="CI" src="https://github.com/quangphung218/contour-design/actions/workflows/ci.yml/badge.svg"></a>
  <a href="https://github.com/quangphung218/contour-design/releases"><img alt="Bản phát hành mới nhất" src="https://img.shields.io/github/v/release/quangphung218/contour-design?include_prereleases&sort=semver"></a>
  <img alt="Trạng thái: beta" src="https://img.shields.io/badge/status-beta-d69e2e">
  <img alt="macOS · Windows · Linux" src="https://img.shields.io/badge/macOS%20%C2%B7%20Windows%20%C2%B7%20Linux-desktop-2d81ff">
  <a href="LICENSE"><img alt="Giấy phép: Apache-2.0" src="https://img.shields.io/badge/license-Apache--2.0-blue.svg"></a>
</p>

<p align="center">
  <a href="#tải-về"><b>Tải về</b></a> ·
  <a href="#bắt-đầu-trong-3-bước">Bắt đầu</a> ·
  <a href="#làm-được-gì">Tính năng</a> ·
  <a href="#quyền-riêng-tư">Quyền riêng tư</a> ·
  <a href="#giới-hạn-đã-biết">Giới hạn</a> ·
  <a href="#tài-liệu">Tài liệu</a>
</p>

<p align="center">
  <img src="docs/images/demo.gif" alt="Contour khi dùng: gõ brief ở Home rồi gửi; project mở ra, kế hoạch và câu trả lời của agent hiện dần trong khung chat bên trái, trang tiệm trà hiện ở bản xem trước bên phải; một comment ghim lên tiêu đề yêu cầu đổi sang xanh lá, agent sửa theo, rồi trang được export thành một file HTML" width="100%">
  <br>
  <sub>Brief → xem trước trực tiếp → comment → export, trong 20 giây. Agent trong demo là bản giả lập, lần nào cũng trả lời giống nhau; agent thật sẽ tự viết trang của nó.</sub>
</p>

## Bắt đầu trong 3 bước

1. **Cài Contour.** Tải bản cho macOS, Windows hoặc Ubuntu ở mục [Tải về](#tải-về).
2. **Kết nối agent.** Cài một coding agent và đăng nhập một lần, ví dụ
   `npm install -g @anthropic-ai/claude-code`, rồi chạy `claude`. Lần mở đầu tiên, Contour tự tìm thấy agent.
   Chưa có agent thì chọn **API key** và dán key của nhà cung cấp model.
3. **Mô tả thứ cần làm.** Gõ brief ở Home, ví dụ *"Landing page cho tiệm trà, tông màu ấm"*, rồi nhấn Enter.
   Trang hiện dần khi agent viết. Comment, sửa tay, rồi **Export**.

Xem hướng dẫn đầy đủ, ghi rõ mỗi bước thấy gì, ở [Getting started](docs/getting-started.md) (tiếng Anh).

## Làm được gì

<table>
  <tr>
    <td width="50%" valign="top">
      <h3>Dùng agent sẵn có</h3>
      Contour chạy được với 15 coding-agent CLI, như Claude Code, Codex, Cursor, Copilot, OpenCode, Qwen Code và Gemini CLI. Máy chưa cài agent nào? Dùng API key với một trong 28 preset nhà cung cấp.
    </td>
    <td width="50%" valign="top">
      <h3>Xem, comment, sửa</h3>
      Bản xem trước tải lại mỗi khi agent ghi file. Ghim comment lên bất kỳ phần tử nào để agent sửa ở lượt sau, hoặc tự đổi chữ và style. Mọi thay đổi đều ghi ngược vào file nguồn.
    </td>
  </tr>
  <tr>
    <td width="50%" valign="top">
      <h3>Có sẵn chất liệu tốt</h3>
      Kèm sẵn 169 skill, 173 template và 152 design system. Tự tạo design system riêng từ một website, một repo hay một đoạn mô tả thương hiệu.
    </td>
    <td width="50%" valign="top">
      <h3>Giữ mọi phiên bản, export đủ kiểu</h3>
      Mỗi trang giữ lịch sử riêng, khôi phục được bất kỳ bản đã lưu. Export ra 9 loại file: HTML, ZIP, PDF, PNG, JPEG, WebP, PowerPoint, MP4 và Markdown.
    </td>
  </tr>
</table>

<table>
  <tr>
    <td width="50%" valign="top">
      <img src="docs/images/home.png" alt="Màn Home của Contour: sidebar có các nhóm Create, Library, Automate; ô brief có tab Prototype, Slide deck, Motion, Image ở trên và nút Start from; ba thẻ ví dụ; project tiệm trà nằm dưới Continue where you left off, trạng thái Done" width="100%"><br>
      <sub><b>Home:</b> chọn loại sản phẩm, mô tả bằng một câu.</sub>
    </td>
    <td width="50%" valign="top">
      <img src="docs/images/studio.png" alt="Studio của Contour ở chế độ sáng: khung chat với agent bên trái; bên phải là một thanh gồm tab file, Files, Desktop 1280, các công cụ và Export, dưới thanh là bản xem trước trang tiệm trà dựng ở 1280 rồi thu nhỏ cho vừa" width="100%"><br>
      <sub><b>Studio:</b> chat bên trái, xem trước bên phải. Cột file mở bằng nút Files.</sub>
    </td>
  </tr>
  <tr>
    <td colspan="2" valign="top">
      <img src="docs/images/studio-dark.png" alt="Cùng studio và trang tiệm trà ở chế độ tối" width="100%"><br>
      <sub><b>Chế độ tối:</b> cùng project đó. Giao diện có 20 ngôn ngữ, gồm tiếng Việt.</sub>
    </td>
  </tr>
</table>

Contour còn có các tính năng sau:

- Dựng phim Motion theo link video dán vào làm mẫu. Tính năng này cần mạng, và yt-dlp tải video.
- Slide kèm ghi chú thuyết trình.
- Tab terminal.
- Automation chạy theo lịch.
- MCP server và CLI `od`.

Xem danh sách đầy đủ ở [Features](docs/features.md).

## Tải về

Mọi bản build nằm ở [trang Releases](https://github.com/quangphung218/contour-design/releases).
Bản beta được đánh dấu pre-release.

| Hệ điều hành | File | Cài đặt |
|---|---|---|
| macOS 13.3 trở lên, Apple silicon và Intel | `Contour_<version>_universal.dmg` | Kéo Contour vào Applications, rồi [cho phép mở một lần](#lần-mở-đầu-trên-macos) |
| Windows 10 và 11, x64 | `Contour_<version>_x64_en-US.msi` | SmartScreen hỏi một lần: **More info ▸ Run anyway** ([chi tiết](docs/getting-started.md#install-on-windows)) |
| Ubuntu 22.04 và 24.04, x64 | `Contour_<version>_amd64.deb` hoặc `.AppImage` | `sudo apt install ./Contour_<version>_amd64.deb` ([chi tiết](docs/getting-started.md#install-on-ubuntu)) |

Mỗi bản phát hành có file `SHA256SUMS` để kiểm tra file tải về
([cách làm](docs/getting-started.md#check-a-download)).

### Lần mở đầu trên macOS

App chưa ký bằng Apple Developer ID. Lần mở đầu tiên, macOS báo **"Contour" Not Opened**.
Bấm **Done**, rồi chạy lệnh này một lần trong Terminal:

```sh
xattr -dr com.apple.quarantine /Applications/Contour.app
```

Không muốn dùng Terminal? macOS 15 trở lên: vào **System Settings ▸ Privacy & Security ▸ Open Anyway**.
macOS 13.3 đến 14: Control-click vào app rồi chọn **Open**
([từng bước](docs/getting-started.md#open-a-build-without-developer-id-on-macos)).

### Build từ source

Cần Rust 1.89+, Node.js 20+ và `trunk`. Chạy `make setup`, rồi chạy `make app-release`.
Xem các bước đầy đủ ở [Getting started](docs/getting-started.md#build-from-source) và
[Development](docs/development.md).

## Trạng thái

> [!IMPORTANT]
> **Contour đang ở giai đoạn beta.** Các bản `0.2.0-beta.N` ra thường xuyên; xem
> [Changelog](CHANGELOG.md).
>
> - **Đã kiểm tay:** luồng chính (agent → design → comment và sửa → export) với Claude Code trên bản macOS
>   đã phát hành.
> - **Kiểm bằng test tự động:** cài trên Windows và Ubuntu, các agent khác (so với output đã ghi lại),
>   export PPTX và MP4.
>
> [docs/STATUS.md](docs/STATUS.md) liệt kê từng phần và cách kiểm. Gặp lỗi?
> [Mở issue](https://github.com/quangphung218/contour-design/issues).

## Quyền riêng tư

- **Không telemetry, không tài khoản, không cloud.** Trong code không có client analytics, báo crash hay tracing.
- **File nằm trên máy.** Project là thư mục bình thường. Dữ liệu chỉ gửi ra ngoài tới các dịch vụ do người dùng
  cấu hình. Đó là agent hoặc nhà cung cấp model, cùng MCP server hay nhà cung cấp media thêm vào.
- **Chỉ tải thứ người dùng yêu cầu.** Contour dùng yt-dlp để tải link video dán vào làm mẫu.
  Nếu máy chưa có yt-dlp, Contour tải bản chính thức một lần và kiểm SHA-256 trước khi chạy.
- **Chỉ cập nhật khi bấm.** **Help ▸ Check for Updates** hỏi GitHub Releases. Contour không bao giờ tự kiểm tra ngầm.

## Giới hạn đã biết

- **Nền tảng:** macOS 13.3+, Windows 10/11 x64 và Ubuntu 22.04/24.04 x64. Chưa có bản ARM cho Windows và Linux.
- **Bản build chưa ký:** macOS và Windows hỏi một lần khi mở lần đầu (xem ở trên).
- **Export PDF, ảnh, PowerPoint và MP4 cần Chrome, Edge hoặc Chromium.** Contour không tự tải trình duyệt.
  MP4 cần thêm `ffmpeg`.
- **Bản `.deb` và bản build từ source không tự cập nhật.** Cài bản mới bằng tay.
- **MCP server bên ngoài chỉ tới được Claude, các ACP agent và OpenCode.**

Chi tiết ở [docs/STATUS.md](docs/STATUS.md#known-limitations).

## Khác OpenDesign ở đâu?

Contour bắt đầu là bản viết lại bằng Rust của [OpenDesign](https://github.com/nexu-io/open-design). Contour
giữ hành vi, nội dung và prompt của OpenDesign. Contour bỏ những gì cần tài khoản hay dịch vụ cloud.

| | Contour | OpenDesign |
|---|---|---|
| Telemetry | Không có | Bật sẵn, tắt được một phần |
| Tài khoản và cloud | Không có | Cloud tuỳ chọn, cần đăng nhập |
| Viết bằng | Rust: daemon axum, UI Leptos/WASM, vỏ Tauri 2 | TypeScript: daemon Node, UI Next.js, vỏ Electron |

Xem so sánh từng tính năng ở [docs/parity.md](docs/parity.md#how-contour-differs). Xem lý do của từng lựa chọn ở
[docs/decisions.md](docs/decisions.md).

## Tài liệu

Tài liệu chi tiết viết bằng tiếng Anh.

| Cho | Đọc |
|---|---|
| Dùng Contour | [Getting started](docs/getting-started.md), [Features](docs/features.md), [Troubleshooting](docs/troubleshooting.md) |
| Cái gì đã chạy | [Status](docs/STATUS.md), [Parity với OpenDesign](docs/parity.md), [Changelog](CHANGELOG.md) |
| Đóng góp | [CONTRIBUTING.md](CONTRIBUTING.md), [Development](docs/development.md), [Architecture](docs/architecture.md), [Release](docs/release.md) |
| Thiết kế | [Spec](docs/spec.md), [Decisions](docs/decisions.md), [Design system](docs/design-system.md), [Brand](docs/brand.md) |
| Bảo mật | [SECURITY.md](SECURITY.md) |

## Giấy phép và ghi công

Contour dùng [Apache License 2.0](LICENSE), giống OpenDesign. Contour xây trên OpenDesign của nexu-io và các
contributor. Các phần sau lấy từ OpenDesign (commit `e03d5c2`): skill, design system, craft guide, plugin, prompt
và 112 trên 173 template. Các phần này giữ nguyên giấy phép và ghi công gốc. 61 template còn lại làm riêng cho Contour.
[NOTICE](NOTICE) liệt kê code bên thứ ba đi kèm và các file Contour đã sửa.
[THIRD-PARTY-LICENSES](THIRD-PARTY-LICENSES) chứa văn bản giấy phép của mọi Rust crate và asset đi kèm.
App hiện cả hai ở **Settings ▸ About ▸ Licenses** (Cài đặt ▸ Giới thiệu ▸ Giấy phép).

**Nhãn hiệu.** 90 trên 152 design system mang tên một công ty hay sản phẩm có thật (Airbnb, Apple,
Stripe và các tên khác). Mỗi bộ lấy ý tưởng từ ngôn ngữ thiết kế công khai của thương hiệu đó. Contour không liên kết với,
và không được bất kỳ thương hiệu nào trong số đó bảo trợ. Claude Code, Codex, Cursor, Copilot và các tên
khác là nhãn hiệu của chủ sở hữu tương ứng.
