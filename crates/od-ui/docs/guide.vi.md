# Hướng dẫn Contour

Contour biến một mô tả thành thiết kế: trang web, prototype, slide deck, tài liệu, ảnh và video. Mọi thứ chạy trên máy này. Agent lập trình đang dùng (Claude Code, Codex, Gemini CLI…) hoặc API key riêng làm việc; không có gì được tải lên trừ khi cấu hình provider.

## Bắt đầu

1. **Chọn agent.** Lần đầu mở, chọn một agent đã cài để Contour thử kết nối, hoặc dán API key.
2. **Thương hiệu (tuỳ chọn).** Nhập website, Contour trích design system (bảng màu, kiểu chữ, component). Project mới dùng nó từ đầu.
3. **Mô tả thứ cần làm** ở Home rồi bấm Tạo. Studio mở ra và agent bắt đầu.

## Home

- Các tab loại trên ô brief (Prototype, Slide deck, App mobile, Motion; thêm loại trong **⋯**) quyết định agent làm gì. Loại media có thêm tỉ lệ, thời lượng, độ phân giải.
- **+** đính file, plugin, skill, MCP server hoặc tài nguyên trong thư viện media. Gõ **@** để nhắc tới các thứ đó ngay trong câu, **/** để gọi lệnh.
- **Bắt đầu từ** chọn design system, template và thư mục làm việc.
- **Bắt đầu từ template** hiện các thẻ theo loại đang chọn. Bấm một thẻ để bắt đầu từ template đó. Cần wireframe, tài liệu hay trang WebGL thì bấm `Cmd/Ctrl+K` rồi gõ tên.
- **Làm tiếp việc đang dở** hiện các project gần đây, mỗi project kèm trạng thái.

## Studio

- Chat bên trái, preview ở giữa, file bên phải. Nút **Files** trên thanh tab ẩn hoặc hiện cột file. Project có từ 3 file trở xuống thì cột này ẩn lúc mở.
- **Desktop** dựng trang ở bề rộng 1280 px rồi thu nhỏ cho vừa preview hẹp hơn. Nút zoom trên thanh công cụ ghi mức zoom.
- Muốn tự sửa trang, bấm **Sửa** trên preview. Bấm một phần tử để đổi kiểu hoặc nội dung. Bấm đúp vào chữ để gõ lại.
- Thanh trên preview còn có Bình luận, Vẽ, Tweaks, Bảng màu và Lint. Bình luận được đính vào tin nhắn kế tiếp.
- **Export** lưu HTML, ZIP, PDF, ảnh, PowerPoint, MP4 hoặc Markdown.
- **Design Jury** chấm thiết kế qua nhiều vòng trước khi giao. Bật trong menu ⋯ của chat. Bấm **Ngắt** (hoặc Esc) để dừng; vòng tốt nhất đến lúc đó được giao. **Xem lại** phát lại một lần chấm đã xong.
- Khi agent tạo ảnh, âm thanh hay video, một dòng trong chat hiện từng mục khi nó được tạo.

## Design system

Tạo từ website, repo GitHub, file, DESIGN.md hay biến CSS dán vào, hoặc chép một bộ có sẵn. Tải lên file font và logo; khi chưa có font thương hiệu, preview dùng font thay thế.

## Bộ nhớ

Settings ▸ Bộ nhớ giữ những điều mọi project cần tuân theo. Tắt bộ nhớ bằng công tắc chính. Memory hooks chọn phần nào tự chạy: hồ sơ, viết lại yêu cầu ngắn, tự kiểm theo quy tắc và học từ chat. **Nhập** đọc các mục từ file Markdown; **Sửa MEMORY.md** chọn mục nào vào prompt. Trong chat, mở đầu tin nhắn bằng "Ghi nhớ rằng…" để lưu một điều cho project đó.

## Bàn phím

- `Cmd/Ctrl+K` bảng lệnh, `?` mọi phím tắt, `Cmd/Ctrl+,` Settings.
- Trong Studio: `Cmd/Ctrl+B` cột file, `Cmd/Ctrl+T` tab mới, `Cmd/Ctrl+P` tìm file, `Cmd/Ctrl+Shift+F` tìm chữ trong mọi file.

## Khi có lỗi

- **Agent không trả lời:** Settings ▸ Model ▸ Thử, hoặc Làm mới ở màn onboarding.
- **Export PDF hay ảnh lỗi:** cài Chrome, Edge hoặc Chromium, hoặc đặt `OD_CHROME_PATH`.
- **Bản mới:** Help ▸ Check for Updates (hoặc Settings ▸ About ▸ Kiểm tra bản cập nhật) cho biết bản phát hành mới nhất. Trong app desktop, Cập nhật ngay tải bản đó về, chỉ cài khi chữ ký đúng của Contour, rồi Khởi động lại để mở bản mới; Xem bản phát hành mở trang của bản đó, có ghi chú và file tải về. Contour chỉ kiểm tra và chỉ tải về khi được bấm.
- **Báo lỗi:** Help ▸ Report Issue chép bản tóm tắt chẩn đoán (phiên bản, nền tảng, agent, các run gần đây, không có gì bí mật) vào clipboard và mở thư mục log của run. Dán nó vào nơi báo lỗi. Settings ▸ About ▸ Export diagnostics lưu bản lưu trữ đầy đủ.
