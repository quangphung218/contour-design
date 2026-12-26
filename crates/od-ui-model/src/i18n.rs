//! UI strings (spec 1.5 i18n): English and Vietnamese built in, the other
//! languages of the original app loaded on demand.
//!
//! Every visible string goes through [`t`] or [`tf`]. The table is one
//! macro call, so a key without both en and vi does not compile.
//! Vietnamese follows the vi-VN UI conventions: impersonal, kiểu mới tone
//! marks, product terms (agent, preview, deck, template…) kept in English.
//!
//! The other languages live in `locales/<tag>.txt` (`Key = text` lines),
//! served next to the bundle and fetched when picked, so they do not grow
//! the wasm. A key a file lacks falls back to English.

use std::cell::{Cell, RefCell};
use std::collections::HashMap;
use std::rc::Rc;

macro_rules! locales {
    ($($variant:ident => $tag:literal, $name:literal;)*) => {
        /// A UI language.
        #[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
        pub enum Locale {
            #[default]
            $($variant),*
        }

        impl Locale {
            pub const ALL: &'static [Self] = &[$(Self::$variant),*];

            /// BCP 47 tag, also the value stored as `locale` in app settings.
            #[must_use]
            pub fn tag(self) -> &'static str {
                match self { $(Self::$variant => $tag),* }
            }

            /// The language's own name, for the picker.
            #[must_use]
            pub fn native_name(self) -> &'static str {
                match self { $(Self::$variant => $name),* }
            }
        }
    };
}

// Same set and order as the original app's `LOCALES`, plus Vietnamese.
locales! {
    En => "en", "English";
    Vi => "vi", "Tiếng Việt";
    Id => "id", "Bahasa Indonesia";
    De => "de", "Deutsch";
    ZhCn => "zh-CN", "简体中文";
    ZhTw => "zh-TW", "繁體中文";
    PtBr => "pt-BR", "Português (Brasil)";
    EsEs => "es-ES", "Español (España)";
    Ru => "ru", "Русский";
    Fa => "fa", "فارسی";
    Ar => "ar", "العربية";
    Ja => "ja", "日本語";
    Ko => "ko", "한국어";
    Pl => "pl", "Polski";
    Hu => "hu", "Magyar";
    Fr => "fr", "Français";
    Uk => "uk", "Українська";
    Tr => "tr", "Türkçe";
    Th => "th", "ภาษาไทย";
    It => "it", "Italiano";
}

impl Locale {
    /// Exact tag first, then Chinese by script or region, then the first
    /// language with the same primary subtag (`de-AT` → `de`, `pt` →
    /// `pt-BR`); anything else is English. Mirrors the original
    /// `resolveSystemLocale`.
    #[must_use]
    pub fn parse(tag: &str) -> Self {
        let tag = tag.trim();
        if let Some(exact) = Self::ALL.iter().find(|l| l.tag().eq_ignore_ascii_case(tag)) {
            return *exact;
        }
        let lower = tag.to_ascii_lowercase().replace('_', "-");
        let mut parts = lower.split('-');
        let language = parts.next().unwrap_or("");
        if language == "zh" {
            return match parts.next() {
                Some("hant" | "tw" | "hk" | "mo") => Self::ZhTw,
                _ => Self::ZhCn,
            };
        }
        Self::ALL
            .iter()
            .find(|l| l.tag().split('-').next() == Some(language))
            .copied()
            .unwrap_or(Self::En)
    }

    /// Whether the strings come from a `locales/<tag>.txt` file.
    #[must_use]
    pub fn is_loaded_on_demand(self) -> bool {
        !matches!(self, Self::En | Self::Vi)
    }

    /// Arabic and Persian run right to left (`<html dir>`).
    #[must_use]
    pub fn is_rtl(self) -> bool {
        matches!(self, Self::Ar | Self::Fa)
    }
}

thread_local! {
    static CURRENT: Cell<Locale> = const { Cell::new(Locale::En) };
    /// Parsed `locales/<tag>.txt` files, by locale; slots follow [`T::ALL`].
    static DICTS: RefCell<HashMap<Locale, Rc<[Option<&'static str>]>>> =
        RefCell::new(HashMap::new());
}

/// Sets the language [`t`] uses. The app re-renders after a change.
pub fn set_locale(locale: Locale) {
    CURRENT.with(|c| c.set(locale));
}

#[must_use]
pub fn locale() -> Locale {
    CURRENT.with(Cell::get)
}

/// Whether `locale`'s strings are ready ([`install_dict`] ran, or built in).
#[must_use]
pub fn has_dict(locale: Locale) -> bool {
    !locale.is_loaded_on_demand() || DICTS.with(|d| d.borrow().contains_key(&locale))
}

/// Parses a `locales/<tag>.txt` file and keeps it for `locale`. Returns
/// the lines that name no key (a stale file), for logging.
pub fn install_dict(locale: Locale, text: String) -> Vec<String> {
    // Loaded at most once per language for the page's life, so leaking
    // the text keeps every string `'static` like the built-in ones.
    let text: &'static str = Box::leak(text.into_boxed_str());
    let (slots, unknown) = parse_dict(text);
    DICTS.with(|d| d.borrow_mut().insert(locale, slots.into()));
    unknown
}

/// `Key = text` lines (`#` comments and blank lines skipped) into one slot
/// per [`T::ALL`] key, plus the keys that do not exist. `\n` in a text is
/// a line break.
fn parse_dict(text: &'static str) -> (Vec<Option<&'static str>>, Vec<String>) {
    let index: HashMap<&str, usize> = T::ALL
        .iter()
        .enumerate()
        .map(|(i, k)| (k.name(), i))
        .collect();
    let mut slots = vec![None; T::ALL.len()];
    let mut unknown = Vec::new();
    for line in text.lines() {
        let line = line.trim_end_matches('\r');
        if line.trim().is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once(" = ") else {
            unknown.push(line.to_owned());
            continue;
        };
        let Some(&i) = index.get(key.trim()) else {
            unknown.push(key.trim().to_owned());
            continue;
        };
        let value = value.trim();
        slots[i] = Some(if value.contains("\\n") {
            &*Box::leak(value.replace("\\n", "\n").into_boxed_str())
        } else {
            value
        });
    }
    (slots, unknown)
}

fn lookup(locale: Locale, key: T) -> Option<&'static str> {
    DICTS.with(|d| {
        d.borrow()
            .get(&locale)
            .and_then(|slots| slots.get(key as usize).copied().flatten())
    })
}

macro_rules! messages {
    ($($key:ident => $en:literal, $vi:literal;)*) => {
        /// A UI string key.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        pub enum T { $($key),* }

        impl T {
            pub const ALL: &'static [T] = &[$(T::$key),*];

            /// The key's name, as written in `locales/<tag>.txt`.
            #[must_use]
            pub fn name(self) -> &'static str {
                match self { $(T::$key => stringify!($key)),* }
            }

            /// The text in `locale`; English when that language's file
            /// is not loaded or lacks the key.
            #[must_use]
            pub fn text(self, locale: Locale) -> &'static str {
                match locale {
                    Locale::En => match self { $(T::$key => $en),* },
                    Locale::Vi => match self { $(T::$key => $vi),* },
                    other => lookup(other, self).unwrap_or_else(|| self.text(Locale::En)),
                }
            }
        }
    };
}

messages! {
    // Shell
    NavHome => "Home", "Trang chủ";
    NavProjects => "Projects", "Project";
    NavSettings => "Settings", "Cài đặt";
    NavGroupCreate => "Create", "Tạo";
    NavGroupLibrary => "Library", "Thư viện";
    NavGroupAutomate => "Automate", "Tự động";
    OpenSettings => "Open Settings", "Mở Cài đặt";
    PageNotFound => "Page not found", "Không tìm thấy trang";
    PageNotFoundBody => "The link may be old or mistyped.", "Link có thể đã cũ hoặc gõ sai.";
    GoToHome => "Go to Home", "Về trang chủ";
    JustNow => "just now", "vừa xong";
    MinAgo => "{0} min ago", "{0} phút trước";
    HoursAgo => "{0} h ago", "{0} giờ trước";
    DaysAgo => "{0} d ago", "{0} ngày trước";
    Loading => "Loading…", "Đang tải…";
    Cancel => "Cancel", "Huỷ";
    Save => "Save", "Lưu";
    SaveAgent => "Save agent", "Lưu agent";
    Saved => "Saved", "Đã lưu";
    Delete => "Delete", "Xoá";
    Close => "Close", "Đóng";
    Refresh => "Refresh", "Làm mới";
    DaemonUnreachable => "Lost the connection to Contour. Check that the app is still running, then try again.", "Mất kết nối với Contour. Kiểm tra app còn chạy rồi thử lại.";
    UnexpectedResponse => "Unexpected response: {0}", "Phản hồi không hợp lệ: {0}";
    ErrBadRequest => "The request was not accepted", "Yêu cầu chưa hợp lệ";
    ErrForbidden => "Not allowed", "Không có quyền";
    ErrNotFound => "Not found", "Không tìm thấy";
    ErrConflict => "Conflicts with a change in progress", "Đang vướng một thay đổi khác";
    ErrTooLarge => "Too large", "Dữ liệu quá lớn";
    ErrServer => "Contour could not finish this. Try again.", "Contour chưa làm được việc này. Thử lại nhé.";
    ErrNoWritePermission => "No permission to write", "Không có quyền ghi";
    ErrNoReadPermission => "No permission to read", "Không có quyền đọc";
    ErrStorageFull => "Disk full", "Ổ đĩa đã đầy";
    ErrTrashUnavailable => "The Trash is not available here; nothing was deleted", "Không có Thùng rác ở đây, chưa xoá gì";
    // A refusal with a code of its own, worded here from its values,
    // never from the daemon's English (#441).
    ErrInvalidFileName => "The file name is not allowed.", "Tên file không hợp lệ.";
    ErrInvalidFileNameNamed => "{0}: the file name is not allowed.", "{0}: tên file không hợp lệ.";
    ErrReservedFileName => "Hidden folders and Contour’s own folders (.open-design) cannot be used here.", "Không dùng được thư mục ẩn hay thư mục riêng của Contour (.open-design) ở đây.";
    ErrFileNameTooLong => "The file name is too long, or not allowed on this disk. Use a shorter name.", "Tên file quá dài hoặc ổ đĩa này không cho phép. Hãy đặt tên ngắn hơn.";
    ErrFileNameTooLongNamed => "{0}: the file name is too long, or not allowed on this disk. Use a shorter name.", "{0}: tên file quá dài hoặc ổ đĩa này không cho phép. Hãy đặt tên ngắn hơn.";
    ErrNotAnArchive => "The file is not a ZIP archive, or it is damaged.", "File không phải ZIP hoặc đã hỏng.";
    ErrArchiveEncrypted => "The ZIP is password-protected.", "File ZIP có đặt mật khẩu.";
    ErrArchiveEntryRefused => "{0} in the ZIP cannot be imported.", "Không nhập được {0} trong file ZIP.";
    ErrArchiveTooManyFiles => "The ZIP has more than {0} files.", "File ZIP có hơn {0} file.";
    ErrZipTooLarge => "The files are larger than {0} MB together. The largest part is {1}.", "Tổng dung lượng file lớn hơn {0} MB. Phần lớn nhất là {1}.";
    ErrArchiveTooLarge => "The ZIP is larger than {0} MB.", "File ZIP lớn hơn {0} MB.";
    ErrFileTooLarge => "{0} is larger than {1} MB.", "{0} lớn hơn {1} MB.";
    ErrOverLimit => "Too large: the limit is {0} MB.", "Quá lớn: giới hạn là {0} MB.";
    ErrNamesCollide => "{0} and {1} name the same file.", "{0} và {1} trùng tên nhau.";
    ErrNoHtmlEntry => "The ZIP has no HTML page to open.", "File ZIP không có trang HTML nào để mở.";
    ErrOfficeUnreadable => "The file is damaged, or not a Word, PowerPoint or Excel file.", "File bị hỏng hoặc không phải file Word, PowerPoint, Excel.";
    ErrFileTypeRefused => "{0}: only images (PNG, JPG, SVG…) and fonts.", "{0}: chỉ nhận ảnh (PNG, JPG, SVG…) và font.";
    ErrInvalidSearchPattern => "Not a valid regular expression. Check the brackets and escapes.", "Biểu thức chính quy không hợp lệ. Hãy kiểm tra dấu ngoặc và ký tự thoát.";
    ErrFileUnreadable => "{0} cannot be read, so it was left as it is. Fix the file or remove it.", "Không đọc được {0} nên Contour giữ nguyên file. Hãy sửa hoặc xoá file đó.";
    ErrFilmFileTooLarge => "{0} is larger than {1} MB, and the film would miss it. Make the file smaller, then export again.", "{0} lớn hơn {1} MB nên video sẽ thiếu file này. Hãy giảm dung lượng file rồi xuất lại.";
    ErrFilmFileUnreadable => "{0} cannot be read, and the film would miss it. Check that the file opens and that you may read it, then export again.", "Không đọc được {0} nên video sẽ thiếu file này. Hãy kiểm tra file có mở được và có quyền đọc không, rồi xuất lại.";
    ErrFilmFileLate => "The page waited {0} s for a file that did not load, and the film would miss it. Export again. If it fails again, make the page’s pictures smaller.", "Trang chờ {0} giây mà một file vẫn chưa tải xong nên video sẽ thiếu file đó. Hãy xuất lại. Nếu vẫn lỗi, hãy giảm dung lượng ảnh trong trang.";
    ErrExportFileUnreadable => "{0} cannot be read. Check that the file opens and that you may read it, then export again.", "Không đọc được {0}. Hãy kiểm tra file có mở được và có quyền đọc không, rồi xuất lại.";
    ErrExportFileNotText => "{0} is not UTF-8 text. Save it as UTF-8, then export again.", "{0} không phải văn bản UTF-8. Hãy lưu file ở dạng UTF-8 rồi xuất lại.";
    ErrExportTooManyFiles => "The page uses more than {0} files.", "Trang dùng hơn {0} file.";
    ErrExportTooLarge => "The page and its files are larger than {0} MB together. Make its pictures and videos smaller, then export again.", "Tổng dung lượng trang và các file đi kèm lớn hơn {0} MB. Hãy giảm dung lượng ảnh và video rồi xuất lại.";
    ErrExportStylesCircular => "These stylesheets import each other in a circle: {0}. Remove one of the imports, then export again.", "Các file CSS này import vòng qua nhau: {0}. Hãy bỏ một lệnh import rồi xuất lại.";
    ErrNotMotion => "This project is not a motion video, so it has no film to render. Make one with Motion on Home.", "Project này không phải video chuyển động nên không có gì để render. Hãy tạo project bằng Motion ở Trang chủ.";
    // What was not done, then why ({0}); an internal failure ends the
    // sentence with "Try again." instead (`api::failure`, QA-081).
    JuryOnFailed => "Could not turn on the Design Jury: {0}", "Không bật được Design Jury: {0}";
    JuryOffFailed => "Could not turn off the Design Jury: {0}", "Không tắt được Design Jury: {0}";
    JuryStopFailed => "Could not stop the Design Jury: {0}", "Không dừng được Design Jury: {0}";
    DuplicateFailed => "Could not duplicate the project: {0}", "Không nhân bản được project: {0}";
    CopyOf => "Copy of {0}", "Bản sao – {0}";
    ProjectCreateFailed => "Could not create the project: {0}", "Không tạo được project: {0}";
    TranscriptFailed => "Could not download the conversation: {0}", "Không tải được cuộc trò chuyện: {0}";
    SessionModeFailed => "Could not change the mode: {0}", "Không đổi được chế độ: {0}";
    MemoryFailed => "Could not update the memory: {0}", "Không cập nhật được bộ nhớ: {0}";
    MemoryIndexLoadFailed => "Could not load the index: {0}", "Không tải được mục lục: {0}";
    FileCreateFailed => "Could not create the file: {0}", "Không tạo được file: {0}";
    FolderCreateFailed => "Could not create the folder: {0}", "Không tạo được thư mục: {0}";
    RenameFailed => "Could not rename: {0}", "Không đổi tên được: {0}";
    MoveFailed => "Could not move: {0}", "Không chuyển được: {0}";
    DeleteFailed => "Could not delete: {0}", "Không xoá được: {0}";
    DownloadFailed => "Could not download: {0}", "Không tải xuống được: {0}";
    CopyPathFailed => "Could not copy the path: {0}", "Không chép được đường dẫn: {0}";
    ManualApplyFailed => "The edit was not applied: {0}", "Chỉnh sửa chưa được áp dụng: {0}";
    MessageFailed => "Could not send the message: {0}", "Không gửi được tin nhắn: {0}";
    ManualReadFailed => "Could not read this element from the source: {0}", "Không đọc được phần tử này từ source: {0}";
    TestRunFailed => "Could not run the test: {0}", "Không chạy được bài test: {0}";
    ConversationCreateFailed => "Could not start a new conversation: {0}", "Không mở được cuộc trò chuyện mới: {0}";
    DsSwitchFailed => "Could not change the design system: {0}", "Không đổi được design system: {0}";
    DsUpdateFailed => "Could not update the design system: {0}", "Không cập nhật được design system: {0}";
    InstallFailed => "Could not install: {0}", "Không cài được: {0}";
    UninstallFailed => "Could not uninstall: {0}", "Không gỡ được: {0}";
    LinkFolderFailed => "Could not link the folder: {0}", "Không liên kết được thư mục: {0}";
    UnlinkFolderFailed => "Could not unlink the folder: {0}", "Không bỏ liên kết được thư mục: {0}";
    VersionOpenFailed => "Could not open this version: {0}", "Không mở được phiên bản này: {0}";
    ScanFailed => "Could not scan the folders: {0}", "Không quét được các thư mục: {0}";
    ModelsFetchFailed => "Could not fetch the models: {0}", "Không lấy được danh sách model: {0}";
    RoutineUpdateFailed => "Could not update the automation: {0}", "Không cập nhật được automation: {0}";
    RoutineRunFailed => "Could not run the automation: {0}", "Không chạy được automation: {0}";
    AgentDetectFailed => "Could not check for the agent: {0}", "Không kiểm tra được agent: {0}";
    McpSignInFailed => "Could not start the sign-in: {0}", "Không bắt đầu đăng nhập được: {0}";
    McpLoadFailed => "Could not load the MCP servers: {0}. Nothing can be added or saved until they load.", "Không tải được danh sách MCP server: {0}. Chưa thêm hay lưu được gì cho tới khi tải xong.";
    ReportIssueFailed => "Could not prepare the issue report: {0}", "Không chuẩn bị được báo cáo lỗi: {0}";
    MediaQueueFailed => "Could not start the generation: {0}", "Không bắt đầu tạo được: {0}";
    ScreenshotAttachFailed => "Could not attach the screenshot: {0}", "Không đính kèm được ảnh chụp: {0}";
    PendingAttachFailed => "Could not attach the files and @ mentions to the first message: {0}", "Không gắn được file và mục @ vào tin nhắn đầu: {0}";
    SketchAttachFailed => "Could not attach the sketch: {0}", "Không đính kèm được sketch: {0}";

    // Home
    HomeTitle => "What do you want to design?", "Hôm nay thiết kế gì?";
    BriefPlaceholder => "Describe a page, an app screen or a deck…", "Mô tả một trang web, một màn hình app hay một deck…";
    OutputType => "Output type", "Loại đầu ra";
    ChipPrototype => "Prototype", "Prototype";
    ChipDeck => "Slide deck", "Slide deck";
    Create => "Create", "Tạo";
    Creating => "Creating…", "Đang tạo…";
    DesignSystem => "Design system", "Design system";
    NoneOption => "No design system", "Không dùng design system";
    NewDesignSystem => "New design system…", "Tạo design system…";
    DesignSystemNamePlaceholder => "Name, e.g. Tea House", "Tên, ví dụ Tea House";
    DesignSystemBriefPlaceholder => "Describe the brand: mood, colours, type, audience…", "Mô tả thương hiệu: không khí, màu, kiểu chữ, đối tượng…";
    GenerateDesignSystem => "Generate", "Tạo";
    GeneratingDesignSystem => "Generating…", "Đang tạo…";
    GeneratingDesignSystemHint => "The agent is writing DESIGN.md and tokens.css…", "Agent đang viết DESIGN.md và tokens.css…";
    DesignSystemCreated => "Created design system {0}.", "Đã tạo design system {0}.";
    DesignSystemFailed => "Could not create the design system: {0}", "Không tạo được design system: {0}";
    Template => "Template", "Template";
    DefaultTemplate => "Default template", "Template mặc định";
    AllProjects => "All projects", "Tất cả project";
    KindPrototype => "Prototype", "Prototype";
    KindDeck => "Deck", "Deck";
    KindProject => "Project", "Project";

    // Projects
    ProjectsTitle => "Projects", "Project";
    OpenFolder => "Open folder…", "Mở thư mục…";
    NewProject => "New project", "Project mới";
    NoProjects => "No projects yet.", "Chưa có project nào.";
    Rename => "Rename", "Đổi tên";
    Duplicate => "Duplicate", "Nhân bản";
    ConfirmDeleteProject => "Move this project to the Trash? Its files go too.", "Chuyển project này vào Thùng rác? Các file của project cũng đi theo.";
    ConfirmRemoveImported => "Remove this project from Contour? Its folder stays where it is.", "Gỡ project này khỏi Contour? Thư mục của project vẫn giữ nguyên.";
    ConfirmDeleteProjectsForGood => "The Trash is not available here. Delete {0} project(s) and their files permanently? This cannot be undone.", "Không có Thùng rác ở đây. Xoá vĩnh viễn {0} project cùng các file? Không hoàn tác được.";
    FolderPathLabel => "Folder path", "Đường dẫn thư mục";
    FolderPathPlaceholder => "/Users/me/my-site", "/Users/me/my-site";
    OpenAsProject => "Open as project", "Mở thành project";
    FolderHint => "The project points at this folder; files stay where they are.", "Project trỏ thẳng vào thư mục này, file không bị sao chép.";

    // ---- Management screens (Projects, Settings, Automations, Integrations) ----
    // Projects page
    SortBy => "Sort", "Sắp xếp";
    SortNewest => "Newest first", "Mới nhất trước";
    SortOldest => "Oldest first", "Cũ nhất trước";
    SortName => "Name", "Tên";
    ViewMode => "View mode", "Kiểu xem";
    ViewGrid => "Grid view", "Dạng lưới";
    ViewList => "List view", "Dạng danh sách";
    SearchProjects => "Search projects and conversations", "Tìm project và cuộc trò chuyện";
    SearchProjectsPlaceholder => "Search projects, conversations, messages…", "Tìm project, cuộc trò chuyện, tin nhắn…";
    SearchResults => "Search results", "Kết quả tìm";
    HitProject => "Project", "Project";
    HitConversation => "Conversation", "Cuộc trò chuyện";
    HitMessage => "Message", "Tin nhắn";
    UntitledConversation => "Untitled conversation", "Cuộc trò chuyện chưa đặt tên";
    NoProjectsMatch => "No projects match your filters.", "Không có project nào khớp bộ lọc.";
    SelectMode => "Select", "Chọn";
    SelectProject => "Select project", "Chọn project";
    SelectedCount => "{0} selected", "Đã chọn {0}";
    DeleteSelected => "Delete selected", "Xoá mục đã chọn";
    ConfirmDeleteSelected => "Move {0} project(s) to the Trash? Opened folders stay where they are.", "Chuyển {0} project vào Thùng rác? Thư mục đã mở từ máy vẫn giữ nguyên.";
    DeletedProjects => "{0} project(s) moved to the Trash.", "Đã chuyển {0} project vào Thùng rác.";
    DeletedProjectsPartial => "Moved {0} project(s) to the Trash; {1} failed.", "Đã chuyển {0} project vào Thùng rác, {1} project lỗi.";
    StatusNotStarted => "Not started", "Chưa chạy";
    StatusRunning => "Running", "Đang chạy";
    StatusFailed => "Failed", "Lỗi";
    StatusCanceled => "Stopped", "Đã dừng";
    ImportMenu => "Import", "Import";
    ProjectFilters => "Filter projects", "Lọc project";
    FilterAll => "All", "Tất cả";
    FilterPrototypes => "Prototypes", "Prototype";
    FilterDecks => "Decks", "Slide deck";
    CardDone => "Done", "Xong";
    CardNeedsYou => "Needs you", "Chờ phản hồi";
    CoverDone => "Done, no page to show yet", "Đã xong, chưa có trang để xem";
    CoverRunning => "The agent is working on it…", "Agent đang làm…";
    CoverNeedsYou => "The agent is waiting for your answer", "Agent đang chờ câu trả lời";
    CoverFailed => "The last run failed", "Lần chạy gần nhất bị lỗi";
    CoverStopped => "The run was stopped", "Lần chạy đã dừng";
    CoverNotStarted => "Waiting for its first turn", "Chờ lượt chạy đầu tiên";
    NoBriefYet => "No brief yet", "Chưa có brief";
    NoProjectsMatchHint => "Try other words, or show every project.", "Thử từ khác, hoặc xem mọi project.";
    EmptyRunningHint => "A project shows here while the agent works on it.", "Project hiện ở đây khi agent đang làm.";
    EmptyNeedsYouHint => "A project shows here when the agent asks a question or leaves a plan open.", "Project hiện ở đây khi agent hỏi hoặc plan còn việc chưa xong.";
    EmptyNotStartedHint => "A new project shows here until its first turn runs.", "Project mới hiện ở đây cho đến lượt chạy đầu tiên.";
    EmptyTypeHint => "No project of this type yet.", "Chưa có project loại này.";
    ShowAllProjects => "Show all projects", "Xem mọi project";
    SelectProjects => "Select…", "Chọn…";
    SortLastOpened => "Last opened", "Mở gần đây";
    Freeform => "freeform", "tự do";
    TagPrototype => "Prototype", "Prototype";
    TagSlide => "Slide", "Slide";
    TagWebClone => "Website clone", "Clone website";
    TagMedia => "Media", "Media";
    TagOther => "Other", "Khác";
    ImportZip => "Import ZIP", "Import ZIP";
    ImportZipTitle => "Import a Claude Design .zip export", "Import file .zip xuất từ Claude Design";
    ImportingZip => "Importing…", "Đang import…";
    ImportZipFailed => "Import failed: {0}", "Import lỗi: {0}";
    ProjectNameRequired => "A project name is required.", "Cần nhập tên project.";
    ProjectInstructions => "Project instructions", "Chỉ dẫn cho project";
    ProjectInstructionsHint => "Included in every message of this project. They win over the global rules in Settings.", "Gửi kèm mọi tin nhắn của project này. Khi mâu thuẫn, chỉ dẫn này thắng luật chung trong Cài đặt.";
    ProjectInstructionsPlaceholder => "Instructions for this project…", "Chỉ dẫn cho project này…";
    InstructionsActive => "Instructions active", "Đang dùng chỉ dẫn";
    // New-project panel
    NewProjectHint => "Pick what to make. The choices go to the agent with every turn.", "Chọn loại cần làm. Các lựa chọn này được gửi cho agent ở mọi lượt.";
    ProjectType => "Project type", "Loại project";
    ProjectName => "Name", "Tên";
    NoDesignSystem => "No design system", "Không dùng design system";
    TabPrototype => "Prototype", "Prototype";
    TabDeck => "Slide deck", "Slide deck";
    TabTemplate => "From template", "Từ template";
    TabMedia => "Media", "Media";
    TabOther => "Other", "Khác";
    TargetPlatforms => "Target platforms", "Nền tảng đích";
    PlatformResponsive => "Responsive web", "Web responsive";
    PlatformDesktopWeb => "Desktop web", "Web desktop";
    PlatformIos => "iOS app", "App iOS";
    PlatformAndroid => "Android app", "App Android";
    PlatformTablet => "Tablet app", "App tablet";
    PlatformDesktopApp => "Desktop app", "App desktop";
    CompanionSurfaces => "Companion surfaces", "Bề mặt đi kèm";
    IncludeLandingPage => "Include landing page", "Thêm landing page";
    IncludeOsWidgets => "Include OS widgets", "Thêm widget hệ điều hành";
    Fidelity => "Fidelity", "Độ chi tiết";
    FidelityWireframe => "Wireframe", "Wireframe";
    FidelityHigh => "High fidelity", "Chi tiết cao";
    UseSpeakerNotes => "Use speaker notes", "Dùng speaker notes";
    UseSpeakerNotesHint => "Less text on slides, keep talking points in notes.", "Ít chữ trên slide, ý nói để trong notes.";
    PickTemplate => "Pick a template", "Chọn template";
    IncludeAnimations => "Include animations", "Thêm animation";
    IncludeAnimationsHint => "Add motion (entrance, hover, transitions) on top of the template.", "Thêm chuyển động (xuất hiện, hover, chuyển cảnh) trên nền template.";
    MediaSurface => "Media type", "Loại media";
    SurfaceImage => "Image", "Ảnh";
    SurfaceVideo => "Video", "Video";
    SurfaceAudio => "Audio", "Âm thanh";
    MediaModel => "Model", "Model";
    Aspect => "Aspect", "Tỉ lệ";
    VideoLength => "Length", "Độ dài";
    Seconds => "{0} s", "{0} giây";
    AudioKind => "Audio type", "Loại âm thanh";
    AudioSpeech => "Speech / TTS", "Giọng nói / TTS";
    AudioSfx => "SFX", "Hiệu ứng âm thanh";
    Duration => "Duration", "Thời lượng";
    CreateFromTemplate => "Create from template", "Tạo từ template";
    // Settings
    SettingsSections => "Settings sections", "Các mục cài đặt";
    ManageIn => "Manage in {0}", "Quản lý ở {0}";
    SettingsElsewhere => "On their own pages", "Ở trang riêng";
    SettingsElsewhereHint => "Set up where they are used.", "Thiết lập ngay nơi dùng chúng.";
    SettingsModels => "Models & providers", "Model và provider";
    SettingsModelsHint => "Use an installed coding agent, or your own API key.", "Dùng agent CLI đã cài, hoặc API key riêng.";
    ExecutionMode => "Execution mode", "Chế độ chạy";
    LocalCli => "Coding agent", "Agent CLI";
    InstalledCount => "{0} installed", "Đã cài {0}";
    ApiProvider => "API provider", "Provider qua API";
    ModelCliDefault => "CLI default", "Mặc định của CLI";
    ModelSourceBuiltIn => "Built-in list", "Danh sách có sẵn";
    ModelSourceSuggested => "Suggested models", "Model gợi ý";
    ReasoningEffort => "Reasoning effort", "Mức suy luận";
    ServiceTier => "Service tier", "Gói dịch vụ";
    TierDefault => "Default", "Mặc định";
    TierFast => "Fast", "Nhanh";
    EffortOff => "Off", "Tắt";
    EffortMinimal => "Minimal", "Tối thiểu";
    EffortLow => "Low", "Thấp";
    EffortMedium => "Medium", "Trung bình";
    EffortHigh => "High", "Cao";
    EffortXhigh => "Extra high", "Rất cao";
    EffortMax => "Max", "Tối đa";
    EffortUltra => "Ultra", "Siêu cao";
    Test => "Test", "Kiểm tra";
    TestRunning => "Testing connection…", "Đang kiểm tra kết nối…";
    TestSuccessCli => "{0} is ready", "{0} đã sẵn sàng";
    TestSuccessApi => "Connected.", "Đã kết nối.";
    TestAuthFailed => "Authentication failed. Check the API key.", "Xác thực lỗi. Kiểm tra lại API key.";
    TestForbidden => "Access denied: {0}", "Bị từ chối: {0}";
    TestNotFoundModel => "Model '{0}' not found on this endpoint.", "Endpoint này không có model '{0}'.";
    TestInvalidBaseUrl => "Base URL is not usable: {0}", "Base URL không dùng được: {0}";
    TestRateLimited => "Rate limited. Try again in a moment.", "Bị giới hạn tần suất. Thử lại sau ít phút.";
    TestTimeout => "Test timed out after {0} ms.", "Hết giờ kiểm tra sau {0} ms.";
    TestTimeoutMac => "Test timed out after {0} ms. macOS may be waiting on a permission dialog for Contour.", "Hết giờ kiểm tra sau {0} ms. Có thể macOS đang chờ trả lời hộp thoại xin quyền cho Contour.";
    TestAgentMissing => "{0} is not installed or not in PATH.", "{0} chưa cài hoặc không có trong PATH.";
    TestAgentSpawn => "Could not start {0}: {1}.", "Không chạy được {0}: {1}.";
    TestUnknown => "Test failed: {0}", "Kiểm tra lỗi: {0}";
    AdvancedEnv => "Advanced: proxy & custom paths", "Nâng cao: proxy và đường dẫn riêng";
    AdvancedEnvHint => "Extra environment for this agent's runs. Saved values are not shown again.", "Biến môi trường thêm cho các run của agent này. Giá trị đã lưu không hiện lại.";
    Provider => "Provider", "Provider";
    CustomProvider => "Custom provider", "Provider tự nhập";
    Protocol => "Protocol", "Giao thức";
    OpenAiCompatible => "OpenAI-compatible", "Tương thích OpenAI";
    BaseUrl => "Base URL", "Base URL";
    ApiKey => "API key", "API key";
    ApiKeyPlaceholder => "Paste the API key", "Dán API key";
    ApiKeyRequired => "API key required", "Cần API key";
    ApiKeyStored => "Saved key {0}; type to replace", "Đã lưu key {0}; gõ để thay";
    ApiKeyCleaned => "Removed spaces and hidden characters from the pasted key.", "Đã bỏ khoảng trắng và ký tự ẩn khỏi key vừa dán.";
    ApiKeyShape => "This key does not look like one for this provider.", "Key này có vẻ không phải của provider này.";
    ShowKey => "Show key", "Hiện key";
    HideKey => "Hide key", "Ẩn key";
    FetchModels => "Fetch models", "Lấy danh sách model";
    ApiVersion => "API version", "Phiên bản API";
    AzureDeployment => "Deployment", "Deployment";
    FetchedModels => "Fetched {0} models.", "Đã lấy {0} model.";
    SaveProvider => "Save and use", "Lưu và dùng";
    Notifications => "Notifications", "Thông báo";
    NotificationsHint => "Hear when a run ends, and get a desktop notification while the window is in the background.", "Nghe tiếng khi run xong, có thông báo desktop khi cửa sổ đang ở nền.";
    CompletionSound => "Completion sound", "Âm báo khi xong";
    SuccessSound => "Success", "Thành công";
    FailureSound => "Failure", "Lỗi";
    DesktopNotification => "Desktop notification", "Thông báo desktop";
    NotificationsBlocked => "Notifications are blocked for this app in the system or browser settings.", "Thông báo đang bị chặn trong cài đặt hệ thống hoặc trình duyệt.";
    SendTest => "Send test", "Gửi thử";
    NotifyDone => "Task completed", "Đã xong việc";
    NotifyDoneBody => "A turn has finished.", "Một lượt vừa xong.";
    NotifyFailed => "Task failed", "Việc bị lỗi";
    NotifyFailedBody => "The task ended with an error.", "Việc kết thúc với lỗi.";
    NotifyTestBody => "Notifications work.", "Thông báo đã hoạt động.";
    ProjectLocations => "Project locations", "Nơi lưu project";
    ProjectLocationsHint => "Work bases that hold project folders. Each new project gets its own folder inside the default base.", "Các thư mục gốc chứa project. Project mới được lưu thành một thư mục bên trong thư mục mặc định.";
    BuiltInLocation => "Contour projects", "Project của Contour";
    DefaultLocation => "Default", "Mặc định";
    MakeDefault => "Make default", "Đặt làm mặc định";
    AddFolder => "Add folder", "Thêm thư mục";
    ScanLocations => "Scan for projects", "Quét tìm project";
    ScanDone => "Scan complete: {0} imported, {1} already registered.", "Quét xong: thêm {0}, {1} đã có.";
    InstructionsRules => "Instructions & rules", "Chỉ dẫn và luật";
    InstructionsRulesHint => "Rules the agent follows in every project. Project instructions win when both cover the same topic.", "Luật agent theo ở mọi project. Khi cùng một chủ đề, chỉ dẫn của project thắng.";
    GlobalRules => "Global rules", "Luật chung";
    GlobalRulesPlaceholder => "For example: Always use TypeScript. Prefer CSS grid for layouts.", "Ví dụ: Luôn dùng TypeScript. Ưu tiên CSS grid cho bố cục.";
    GlobalMemory => "Memory", "Bộ nhớ";
    GlobalMemoryHint => "Facts every project's agent should know. Each project also keeps its own memory in the Studio.", "Những điều agent ở mọi project cần biết. Mỗi project còn có bộ nhớ riêng trong Studio.";
    GlobalMemoryPlaceholder => "Add a fact, for example: The brand color is teal", "Thêm một điều, ví dụ: Màu thương hiệu là xanh teal";
    NoGlobalMemory => "Nothing remembered yet.", "Chưa ghi nhớ gì.";
    MemoryKind => "Memory type", "Loại ghi nhớ";
    MemoryUser => "User", "Người dùng";
    MemoryFeedback => "Feedback", "Góp ý";
    MemoryProject => "Project", "Project";
    MemoryReference => "Reference", "Tham khảo";
    MemoryProfile => "Profile", "Hồ sơ";
    MemoryRule => "Rule", "Luật";
    Add => "Add", "Thêm";
    MediaProviders => "Media providers", "Provider media";
    MediaProvidersHint => "Keys for image, video and audio generation. Stored on this machine.", "Key để tạo ảnh, video và âm thanh. Lưu trên máy này.";
    Configured => "Configured", "Đã cấu hình";
    Unset => "Not set", "Chưa đặt";
    ClearConfiguration => "Clear", "Xoá cấu hình";
    PasteApiKey => "Paste API key", "Dán API key";
    OverrideBaseUrl => "Override the default base URL", "Thay base URL mặc định";
    ProviderDefault => "Provider default", "Mặc định của provider";
    MediaSaveHint => "Changes apply after Save.", "Thay đổi có hiệu lực sau khi Lưu.";
    About => "About", "Giới thiệu";
    AboutHint => "Version, updates, diagnostics and first-run setup.", "Phiên bản, bản cập nhật, chẩn đoán và thiết lập lần đầu.";
    Version => "Version", "Phiên bản";
    Runtime => "Runtime", "Môi trường chạy";
    RuntimePackaged => "Desktop app", "App desktop";
    RuntimeBrowser => "Browser", "Trình duyệt";
    Platform => "Platform", "Nền tảng";
    ExportDiagnostics => "Export diagnostics", "Xuất chẩn đoán";
    DiagnosticsHint => "A zip with versions, settings without keys, detected agents and recent run logs.", "File zip gồm phiên bản, cài đặt không kèm key, agent tìm thấy và log run gần đây.";
    DiagnosticsSaved => "Saved diagnostics to {0}", "Đã lưu chẩn đoán vào {0}";
    CheckSetup => "Check setup", "Kiểm tra cài đặt";
    CheckSetupFailed => "Could not check the setup: {0}", "Không kiểm tra được cài đặt: {0}";
    ResetOnboarding => "Reset onboarding", "Chạy lại thiết lập ban đầu";
    YourUsage => "Your usage", "Số liệu sử dụng";
    YourUsageHint => "Copy the summary and paste it into the “Share your usage” discussion on GitHub.", "Chép bản tóm tắt rồi dán vào discussion “Share your usage” trên GitHub.";
    UsageFirstPreview => "Time to first preview", "Thời gian tới preview đầu tiên";
    UsageFirstPreviewValue => "{0} median · {1} projects", "Trung vị {0} · {1} project";
    UsageEngaged => "Projects exported or with 3+ chat turns", "Project đã export hoặc có từ 3 lượt chat";
    UsageEngagedValue => "{0}% · {1} of {2} projects", "{0}% · {1}/{2} project";
    UsageFailedRuns => "Runs that failed", "Run bị lỗi";
    UsageFailedRunsValue => "{0}% · {1} of {2} runs", "{0}% · {1}/{2} run";
    UsageNotEnoughProjects => "Needs {1} projects to measure (you have {0})", "Cần {1} project để tính (hiện có {0})";
    UsageNotEnoughRuns => "Needs {1} runs to measure (you have {0})", "Cần {1} run để tính (hiện có {0})";
    UsageSince => "Since {0}", "Từ bản {0}";
    UsageCopy => "Copy summary", "Chép tóm tắt";
    UsageCopied => "Summary copied. Paste it into the “Share your usage” discussion on GitHub.", "Đã chép tóm tắt. Dán vào discussion “Share your usage” trên GitHub.";
    UsageCopyFailed => "Couldn't copy. Select the summary below and copy it yourself.", "Không chép được. Chọn đoạn tóm tắt bên dưới rồi tự chép.";
    UsagePreview => "What Copy puts on the clipboard", "Nội dung sẽ được chép";
    CauseSpawnFailed => "Agent missing or didn't start", "Thiếu agent hoặc agent không chạy được";
    CauseAgentError => "Agent exited with an error", "Agent thoát vì lỗi";
    CauseTimeout => "Timed out", "Hết giờ";
    UsageStopped => "Stopped by you: {0} (not counted)", "Dừng tay: {0} run (không tính)";
    UsageSetup => "First-run setup", "Cài đặt lần đầu";
    UsageSetupReached => "Reached step {0} of {1}", "Đã tới bước {0}/{1}";
    UsageSetupTook => "{0} from first open to first preview", "{0} từ lần mở đầu tới preview đầu tiên";
    UsageSetupNext => "Next step: {0}", "Bước tiếp theo: {0}";
    UsageSetupNotRecorded => "Not recorded: this data folder is older than {0}", "Không có số liệu: thư mục dữ liệu có từ trước bản {0}";
    SetupStepOpened => "opening the app", "mở app";
    SetupStepAgent => "agent", "agent";
    SetupStepAgentTest => "agent test", "test agent";
    SetupStepProject => "first project", "project đầu tiên";
    SetupStepPreview => "first preview", "preview đầu tiên";
    CauseRateLimit => "Rate limited", "Bị giới hạn lượt gọi";
    CauseTransient => "Temporary provider error", "Lỗi tạm thời từ provider";
    CauseToolLoop => "Stuck repeating a tool", "Lặp mãi một tool";
    CauseDaemonRestart => "App restarted mid-run", "App khởi động lại giữa chừng";
    CauseOther => "Other", "Khác";
    CheckForUpdates => "Check for updates", "Kiểm tra bản cập nhật";
    CheckingForUpdates => "Checking for updates…", "Đang kiểm tra bản cập nhật…";
    UpdateAvailable => "Version {0} is available", "Đã có phiên bản {0}";
    UpdateYouHave => "You have version {0}.", "Bản đang dùng: {0}.";
    ViewRelease => "View release", "Xem bản phát hành";
    UpToDate => "You're up to date", "Đã là bản mới nhất";
    UpToDateHint => "Version {0} is the newest.", "Phiên bản {0} là bản mới nhất.";
    UpdateCheckFailed => "Couldn't check for updates. Try again in a few minutes.", "Chưa kiểm tra được bản cập nhật. Thử lại sau ít phút.";
    UpdateRateLimited => "Too many update checks. Try again in an hour.", "Đã kiểm tra quá nhiều lần. Thử lại sau một giờ.";
    TryAgain => "Try again", "Thử lại";
    UpdateNow => "Update now", "Cập nhật ngay";
    UpdatingTo => "Updating to version {0}", "Đang cập nhật lên phiên bản {0}";
    UpdateDownloading => "Downloading…", "Đang tải về…";
    UpdateDownloadingPercent => "Downloading… {0}%", "Đang tải về… {0}%";
    UpdateInstalling => "Installing…", "Đang cài đặt…";
    UpdateInstalled => "Version {0} is installed", "Đã cài phiên bản {0}";
    UpdateRestartHint => "Restart Contour to start using it.", "Khởi động lại Contour để dùng bản mới.";
    RestartApp => "Restart", "Khởi động lại";
    Later => "Later", "Để sau";
    UpdateNotInstalled => "Update not installed", "Chưa cập nhật được";
    UpdateNetworkFailed => "The download failed. Check the connection and try again.", "Tải về không thành công. Kiểm tra kết nối mạng rồi thử lại.";
    UpdateSignatureFailed => "The download isn't signed by Contour, so nothing was installed.", "Bản tải về không có chữ ký hợp lệ của Contour nên chưa cài gì.";
    UpdateNoBuild => "This release can't be installed from the app. Download it from the release page.", "Bản này không cài được từ trong app. Tải về từ trang phát hành.";
    UpdateInstallFailed => "Couldn't install the update. Download it from the release page.", "Không cài được bản cập nhật. Tải về từ trang phát hành.";
    UpdateDevBuild => "This is a development build. Update it from source.", "Đây là bản build dev. Cập nhật từ mã nguồn.";
    UpdatePackage => "This copy can't update itself. Install the new version from the release page.", "Bản cài này không tự cập nhật được. Cài bản mới từ trang phát hành.";
    Licenses => "Licenses", "Giấy phép";
    LicensesHint => "Contour is licensed under the Apache License 2.0.", "Contour dùng giấy phép Apache License 2.0.";
    Credits => "Credits", "Ghi công";
    // Automations
    MetricActive => "Active", "Đang bật";
    MetricPaused => "Paused", "Tạm dừng";
    MetricTemplates => "Templates", "Template";
    RoutinesCounts => "{0} active · {1} paused", "{0} đang bật · {1} tạm dừng";
    EditRoutine => "Edit automation", "Sửa automation";
    UseTemplate => "Use template", "Dùng template";
    RoutineNamePlaceholder => "Morning briefing", "Tóm tắt buổi sáng";
    RoutinePromptPlaceholder => "Pull yesterday's activity and summarize what changed.", "Lấy hoạt động hôm qua và tóm tắt những gì đã đổi.";
    RoutineNeedsName => "Add a title for this automation.", "Cần đặt tên cho automation.";
    RoutineNeedsPrompt => "Add a prompt for the scheduled conversation.", "Cần nhập prompt cho cuộc trò chuyện theo lịch.";
    TargetCreateEachRun => "New project each run", "Project mới mỗi lần chạy";
    TargetCreateEachRunHint => "A fresh, separate project for every run.", "Mỗi lần chạy có một project mới, riêng.";
    TargetReuse => "Reuse an existing project", "Dùng lại một project";
    TargetReuseHint => "Each run lives as a new conversation inside the project.", "Mỗi lần chạy là một cuộc trò chuyện mới trong project.";
    KindHourly => "Hourly", "Hằng giờ";
    KindDaily => "Daily", "Hằng ngày";
    KindWeekdays => "Weekdays", "Ngày làm việc";
    KindWeekly => "Weekly", "Hằng tuần";
    KindCustom => "Custom", "Tự nhập";
    FieldMinute => "Minute of every hour", "Phút của mỗi giờ";
    FieldTime => "Time", "Giờ";
    FieldTimezone => "Time zone", "Múi giờ";
    FieldWeekday => "Day of the week", "Ngày trong tuần";
    CronLine => "Cron line", "Dòng cron";
    DescribeHourly => "Runs every hour at :{0}", "Chạy mỗi giờ vào phút {0}";
    DescribeDaily => "Runs daily at {0} {1}", "Chạy hằng ngày lúc {0} {1}";
    DescribeWeekdays => "Runs Mon–Fri at {0} {1}", "Chạy thứ Hai đến thứ Sáu lúc {0} {1}";
    DescribeWeekly => "Runs every {0} at {1} {2}", "Chạy mỗi {0} lúc {1} {2}";
    Sunday => "Sunday", "Chủ nhật";
    Monday => "Monday", "Thứ Hai";
    Tuesday => "Tuesday", "Thứ Ba";
    Wednesday => "Wednesday", "Thứ Tư";
    Thursday => "Thursday", "Thứ Năm";
    Friday => "Friday", "Thứ Sáu";
    Saturday => "Saturday", "Thứ Bảy";
    RoutinePaused => "Paused", "Đang tạm dừng";
    ConfirmDeleteRoutine => "Delete this automation? Past runs and their projects are kept.", "Xoá automation này? Các lần chạy cũ và project của chúng vẫn giữ.";
    LastRunAt => "Last run {0}", "Lần chạy gần nhất {0}";
    ShowHistory => "History", "Lịch sử";
    HideHistory => "Hide history", "Ẩn lịch sử";
    InProgress => "In progress", "Đang chạy";
    TplMemoryRefresh => "Memory refresh", "Làm mới bộ nhớ";
    TplMemoryRefreshDesc => "Turn recent feedback into durable memory.", "Biến góp ý gần đây thành ghi nhớ lâu dài.";
    TplDesignSystem => "Design system maintainer", "Bảo trì design system";
    TplDesignSystemDesc => "Fold accepted patterns back into DESIGN.md.", "Đưa các mẫu đã duyệt vào DESIGN.md.";
    TplStatusBoard => "Live status board", "Bảng trạng thái live";
    TplStatusBoardDesc => "Keep a live status artifact fresh.", "Giữ một artifact trạng thái luôn mới.";
    TplActivity => "Connector activity dashboard", "Dashboard hoạt động connector";
    TplActivityDesc => "A refreshable dashboard of recent activity.", "Dashboard hoạt động gần đây, làm mới được.";
    TplDigest => "Daily connector digest", "Tóm tắt connector hằng ngày";
    TplDigestDesc => "What changed in the last 24 hours.", "Những gì đã đổi trong 24 giờ qua.";
    TplReleaseNotes => "Weekly release notes", "Release notes hằng tuần";
    TplReleaseNotesDesc => "User-facing notes from the last 7 days.", "Ghi chú cho người dùng từ 7 ngày qua.";
    TplRegression => "Regression watch", "Theo dõi lỗi lùi";
    TplRegressionDesc => "Flag regressions against accepted work.", "Báo lỗi lùi so với bản đã duyệt.";
    // Integrations
    NavIntegrations => "Integrations", "Tích hợp";
    IntegrationsIntro => "External tools for the agent, and Contour inside other coding agents.", "Công cụ ngoài cho agent, và dùng Contour trong các agent khác.";
    ExternalTools => "External tools", "Công cụ ngoài";
    ConnectAgents => "Connect Contour to your coding agent", "Kết nối Contour với agent";
    ConnectAgentTab => "Connect an agent", "Kết nối agent";
    ConnectAgentsHint => "Register the Contour MCP server in another agent so it can read and edit your designs.", "Đăng ký MCP server của Contour trong agent khác để agent đó đọc và sửa design.";
    UseEverywhere => "Use everywhere", "Dùng ở mọi nơi";
    UseEverywhereShort => "CLI, HTTP, MCP", "CLI, HTTP, MCP";
    UseEverywhereHint => "Drive Contour from a terminal, a script or another agent.", "Điều khiển Contour từ terminal, script hoặc agent khác.";
    EverywhereCli => "CLI · od", "CLI · od";
    EverywhereCliBody => "Start the daemon, list projects, run an agent turn and export from a terminal.", "Chạy daemon, xem project, chạy một lượt agent và export từ terminal.";
    EverywhereMcp => "MCP server", "MCP server";
    EverywhereMcpBody => "Any MCP client can read projects and files through od mcp.", "Mọi MCP client đọc được project và file qua od mcp.";
    EverywhereHttp => "HTTP API", "HTTP API";
    EverywhereHttpBody => "Scripts can use the same API as the app.", "Script dùng được cùng API với app.";
    EverywhereSkills => "Skills & headless", "Skill và chạy không giao diện";
    EverywhereSkillsBody => "Apply plugins without the UI.", "Áp plugin không cần giao diện.";
    CopyAgentGuide => "Copy guide for an agent", "Copy hướng dẫn cho agent";
    Copy => "Copy", "Sao chép";
    Copied => "Copied", "Đã sao chép";
    Client => "Client", "Client";
    MethodCommand => "Setup command", "Lệnh cài đặt";
    MethodToml => "TOML config", "Cấu hình TOML";
    MethodJson => "JSON config", "Cấu hình JSON";
    InstallInCursor => "Install in Cursor", "Cài vào Cursor";
    InstallNow => "Install", "Cài";
    Uninstall => "Remove", "Gỡ";
    McpLaunchNote => "Agents start the server with", "Agent khởi động server bằng";
    McpInstalling => "Updating the agent's settings…", "Đang cập nhật cài đặt của agent…";
    McpInstalledIn => "Contour is now available in {0}. Restart it to load the server.", "Đã thêm Contour vào {0}. Khởi động lại {0} để nạp server.";
    McpUninstalledIn => "Contour was removed from {0}. Restart it to unload the server.", "Đã gỡ Contour khỏi {0}. Khởi động lại {0} để gỡ server.";
    ForwardedTo => "Forwarded to:", "Được chuyển tới:";
    NotForwardedTo => "Not forwarded to:", "Không chuyển tới:";
    ForwardedAcpNote => "Agents marked “stdio only” do not get the HTTP servers in this list.", "Agent ghi “stdio only” không nhận các server HTTP trong danh sách này.";
    NotForwardedNote => "For those agents, configure MCP servers in the agent's own config file (for example ~/.codex/config.toml); the servers below are unused there.", "Với các agent này, cấu hình MCP server trong file cấu hình riêng của agent (ví dụ ~/.codex/config.toml); các server bên dưới không được dùng ở đó.";
    StdioOnly => "{0} (stdio only)", "{0} (stdio only)";
    ForwardedDetails => "Details", "Chi tiết";
    NoAgents => "no installed agent", "không có agent nào đã cài";
    McpCatalog => "Server templates", "Mẫu server";
    McpCatalogHint => "Ready-made servers. Adding one saves it to the list above; fill in keys or paths where a template asks.", "Server có sẵn. Thêm thì lưu vào danh sách trên; điền key hoặc đường dẫn nếu mẫu cần.";
    McpAdded => "Added {0}.", "Đã thêm {0}.";
    McpAlreadyAdded => "{0} is already in the list.", "{0} đã có trong danh sách.";
    GroupImageGeneration => "Image generation", "Tạo ảnh";
    GroupImageEditing => "Image editing", "Sửa ảnh";
    GroupWebCapture => "Web capture", "Chụp web";
    GroupDesignSystems => "Design systems", "Design system";
    GroupUiComponents => "UI components", "Component UI";
    GroupDataViz => "Data viz", "Biểu đồ dữ liệu";
    GroupPublishing => "Publishing", "Xuất bản";
    GroupUtilities => "Utilities", "Tiện ích";
    // Rail, library
    NavDesignSystems => "Design systems", "Design system";
    NavPlugins => "Plugins", "Plugin";
    OpenProject => "Open", "Mở";
    DesignSystemsIntro => "Installed design systems. Pick one when creating a project.", "Các design system đã cài. Chọn khi tạo project.";
    PluginsIntro => "Installed plugins. Apply one from the CLI or a project.", "Các plugin đã cài. Áp dụng từ CLI hoặc trong project.";
    PluginInputs => "{0} inputs", "{0} trường nhập";
    Search => "Search", "Tìm";
    SearchLibrary => "Filter by name or description", "Lọc theo tên hoặc mô tả";
    // Onboarding
    LocalAgent => "Coding agent", "Agent CLI";
    UseApiKey => "API key", "API key";
    LocalAgentIntro => "Use Claude Code, Codex, Cursor, OpenCode, Kimi, Qwen, Devin, Kiro and more.", "Dùng Claude Code, Codex, Cursor, OpenCode, Kimi, Qwen, Devin, Kiro…";
    ByokIntro => "Connect a model provider with your own key. Test it, then save.", "Kết nối provider model bằng key riêng. Kiểm tra rồi lưu.";
    AgentsNoneHint => "No coding agent found yet. Paste an install command into Terminal, then choose Check again.", "Chưa có coding agent nào. Dán lệnh cài vào Terminal rồi bấm Kiểm tra lại.";
    InstallGuide => "Install guide", "Hướng dẫn cài";
    CopyCommand => "Copy command", "Sao chép lệnh";
    SignInAfterInstall => "Then open a new Terminal window and run {0} to sign in.", "Sau đó mở cửa sổ Terminal mới và chạy {0} để đăng nhập.";
    StillNoAgent => "Still no agent found. Open a new Terminal window and run {0} or {1}.", "Vẫn chưa thấy agent nào. Mở cửa sổ Terminal mới và chạy {0} hoặc {1}.";
    AgentTestFailedLead => "{0} did not pass its test. Update it, or install one of these instead.", "{0} chưa qua bài test. Cập nhật nó, hoặc cài một agent dưới đây.";
    AgentTestTimeoutLeadMac => "Allow Contour in the macOS dialog, then Check again. Or install one of these instead.", "Cho phép Contour trong hộp thoại của macOS, rồi bấm Kiểm tra lại. Hoặc cài một agent dưới đây.";
    AgentsNoneHintWindows => "No coding agent found yet. Install one from its guide below, or use an API key.", "Chưa có coding agent nào. Cài theo hướng dẫn bên dưới, hoặc dùng API key.";
    ClaudeAccount => "Needs a Claude Pro, Max, Team or Enterprise plan, or a Console account.", "Cần gói Claude Pro, Max, Team hoặc Enterprise, hoặc tài khoản Console.";
    CodexAccount => "Needs a ChatGPT plan or an OpenAI API key.", "Cần gói ChatGPT hoặc API key của OpenAI.";
    CheckAgain => "Check again", "Kiểm tra lại";
    CheckingAgents => "Checking…", "Đang kiểm tra…";
    ByokLimits => "API key only: makes a single HTML file, no tools.", "Chỉ API key: tạo một file HTML, không dùng tool.";
    UseApiKeyInstead => "Use an API key instead", "Dùng API key thay thế";
    ChromeNeeded => "PDF, PPTX and image export need Chrome.", "Xuất PDF, PPTX và ảnh cần Chrome.";
    GetChrome => "Get Chrome", "Tải Chrome";
    GateAgent => "Continue once the agent answered the test.", "Tiếp tục được khi agent đã trả lời bài thử.";
    GateByok => "Save a provider that passed the test to continue.", "Lưu một provider đã qua bài thử để tiếp tục.";
    // ---- end of management screens ----
    // Onboarding
    OnboardingTitle => "Choose your coding agent", "Chọn coding agent";
    OnboardingIntro => "Contour works with a coding agent that you install.", "Contour làm việc cùng một coding agent đã cài.";
    DetectingAgents => "Detecting agents…", "Đang tìm agent…";
    AgentDetectionUnavailable => "Agent detection unavailable: {0}", "Không dò được agent: {0}";
    NoAgentsFound => "No agents found. Install Claude Code or Codex, then refresh.", "Không tìm thấy agent nào. Cài Claude Code hoặc Codex rồi làm mới.";
    SkipForNow => "Skip for now", "Để sau";
    Continue => "Continue", "Tiếp tục";
    Installed => "Installed", "Đã cài";
    InstalledVersion => "Installed · {0}", "Đã cài · {0}";
    NotInstalled => "Not installed", "Chưa cài";

    // Settings
    SettingsTitle => "Settings", "Cài đặt";
    Agent => "Agent", "Agent";
    AgentId => "Agent id", "Agent id";
    Model => "Model", "Model";
    ModelPlaceholder => "Agent default", "Mặc định của agent";
    ModelHint => "Leave empty to use the agent's own default model.", "Để trống thì agent dùng model mặc định của nó.";
    Permissions => "Permissions", "Quyền";
    PermAuto => "Automatic", "Tự động";
    PermAutoDetail => "The agent edits files and runs commands in the project folder without asking.", "Agent tự sửa file và chạy lệnh trong thư mục project, không hỏi lại.";
    PermAsk => "Ask first", "Hỏi trước";
    PermAskDetail => "Claude can only edit files. Other agents do not approve their own actions.", "Claude chỉ được sửa file. Agent khác không tự duyệt việc của mình.";
    Appearance => "Appearance", "Giao diện";
    ThemeSystem => "System", "Theo hệ thống";
    ThemeLight => "Light", "Sáng";
    ThemeDark => "Dark", "Tối";
    Language => "Language", "Ngôn ngữ";

    // Studio: files and tabs
    ProjectFiles => "Project files", "File của project";
    RefreshFiles => "Refresh files", "Làm mới danh sách file";
    NoFilesYet => "No files yet", "Chưa có file";
    CloseTab => "Close tab", "Đóng tab";
    QuickOpen => "Go to file", "Mở file";
    SwitcherPlaceholder => "Type a file name…", "Gõ tên file…";
    SwitcherEmpty => "No matching files", "Không có file khớp";
    SwitcherResults => "Matching files", "File khớp";
    RecentBadge => "recent", "gần đây";
    FindInProject => "Find in project", "Tìm trong project";
    FindPlaceholder => "Find text in every file…", "Tìm chữ trong mọi file…";
    FindOptions => "Search options", "Tuỳ chọn tìm";
    FindMatchCase => "Match case and accents", "Phân biệt hoa thường và dấu";
    FindWholeWord => "Whole word", "Nguyên từ";
    FindRegex => "Regular expression (accents not folded)", "Biểu thức chính quy (không bỏ dấu)";
    FindResults => "Search results", "Kết quả tìm";
    FindNone => "No matches", "Không tìm thấy";
    FindSummary => "Matches: {0} · Files: {1}", "Kết quả: {0} · File: {1}";
    FindTruncated => "Only the first {0} matches are shown. Narrow the search.", "Chỉ hiện {0} kết quả đầu. Hãy thu hẹp từ khoá.";
    FindShowInPreview => "Show in preview", "Xem trong preview";
    FindSearching => "Searching…", "Đang tìm…";

    // Studio: preview
    Preview => "Preview", "Preview";
    ReloadPreview => "Reload preview", "Tải lại preview";
    PreviewStoppedTitle => "Preview stopped", "Đã dừng preview";
    PreviewStopped => "This design kept opening dialogs, so its preview was stopped.", "Design này cứ mở hộp thoại liên tục nên preview đã bị dừng.";
    PreviewStoppedHung => "This design stopped responding, so its preview was stopped.", "Design này không phản hồi nên preview đã bị dừng.";
    PreviewStoppedCrashed => "This design crashed the page twice in a row, so its preview was stopped.", "Design này làm trang bị crash hai lần liên tiếp nên preview đã bị dừng.";
    RunPreviewAgain => "Run again", "Chạy lại";
    PreviewEmpty => "The preview appears when the agent writes an HTML file.", "Preview sẽ hiện khi agent ghi một file HTML.";
    DeviceDesktop => "Desktop", "Desktop";
    DeviceTablet => "Tablet", "Tablet";
    DevicePhone => "Phone", "Điện thoại";
    FirstSlide => "First slide", "Slide đầu";
    PrevSlide => "Previous slide", "Slide trước";
    NextSlide => "Next slide", "Slide sau";
    LastSlide => "Last slide", "Slide cuối";
    SlideOf => "{0} / {1}", "{0} / {1}";
    Present => "Present", "Trình chiếu";
    ExitPresent => "Exit (Esc)", "Thoát (Esc)";
    SpeakerNotes => "Notes", "Ghi chú";
    NoSpeakerNotes => "No speaker notes for this slide.", "Slide này chưa có ghi chú cho người trình bày.";
    Slides => "Slides", "Danh sách slide";
    SlideN => "Slide {0}", "Slide {0}";
    MoveSlideUp => "Move up", "Chuyển lên";
    MoveSlideDown => "Move down", "Chuyển xuống";
    MoveSlideLabel => "Move slide {0} → {1}", "Chuyển slide {0} → {1}";
    MoveSlideFailed => "Could not move the slide: {0}", "Không chuyển được slide: {0}";
    SlidesChangedSince => "The deck changed since it was shown and has been reloaded. Move the slide again.", "Deck đã đổi sau khi hiện nên đã được tải lại. Hãy chuyển slide lần nữa.";
    SlideNumbersStale => "Page numbers inside the slides may now be wrong.", "Số trang trong slide có thể đã sai.";
    VersionImage => "Image → {0}", "Ảnh → {0}";
    VersionText => "Text", "Chữ";
    VersionOnSlide => "{0} · slide {1}", "{0} · slide {1}";
    RestoreOf => "Restore v{0}", "Khôi phục v{0}";

    // Studio: comments
    CommentMode => "Add comment", "Thêm bình luận";
    CommentModeOn => "Click an element to comment", "Bấm vào một phần tử để bình luận";
    CommentPlaceholder => "What should change here?", "Cần sửa gì ở đây?";
    CommentReselect => "This element is no longer on the page. Pick one to comment on.", "Phần tử này không còn trên trang. Chọn lại phần tử để bình luận.";
    DraftsDroppedFileGone => "Work not saved on {0} was discarded: the file is no longer there.", "Đã bỏ phần chưa lưu trên {0}: tệp không còn nữa.";
    AddComment => "Add comment", "Thêm bình luận";
    CommentUploading => "Uploading the image… Add waits for it.", "Đang tải ảnh lên… Chờ tải xong mới thêm được.";
    CommentDraftElsewhere => "A comment on slide {0} is not sent yet.", "Bình luận ở slide {0} chưa gửi.";
    CommentGoToDraft => "Go to slide {0}", "Về slide {0}";
    CommentDiscardDraft => "Discard it", "Bỏ bình luận đó";
    RemoveComment => "Remove", "Gỡ";
    Detach => "Don't send", "Không gửi";
    AttachToNext => "Send with next message", "Gửi kèm tin nhắn sau";
    CommentsAttached => "Comments sent with the next message", "Bình luận gửi kèm tin nhắn sau";
    ElementFallback => "element", "phần tử";
    CommentFailed => "Could not save the comment: {0}", "Không lưu được bình luận: {0}";

    // Studio: preview tools
    ToolDraw => "Draw", "Vẽ";
    ToolTweaks => "Tweaks", "Tweaks";
    DrawHint => "Draw on the preview, then attach it to the next message", "Vẽ lên preview rồi gửi kèm tin nhắn sau";
    ResetProp => "Reset", "Đặt lại";
    ResetAll => "Reset all", "Đặt lại hết";
    ExtractCss => "Extract CSS", "Trích CSS";
    UnsavedOverrides => "{0} unsaved style changes", "{0} thay đổi style chưa ghi";
    SavedVersion => "Saved to {0} as v{1}", "Đã ghi vào {0}, thành v{1}";
    SaveFailed => "Could not write to the source: {0}", "Không ghi được vào source: {0}";
    OverridesDropped => "{0} unsaved style change(s) dropped: the element no longer reads as it did.", "Đã bỏ {0} thay đổi style chưa lưu: phần tử không còn như lúc chỉnh.";
    PaletteLabel => "Palette", "Bảng màu";
    PaletteOriginal => "Original colors", "Màu gốc";
    PaletteCoral => "Coral", "Coral";
    PaletteElectric => "Electric", "Electric";
    PaletteAcidForest => "Acid forest", "Acid forest";
    PaletteRisograph => "Risograph", "Risograph";
    PaletteMonoNoir => "Mono noir", "Mono noir";
    TweaksEmpty => "This artifact declares no tweaks.", "Artifact này không khai báo tweak nào.";
    TweaksReset => "Reset tweaks", "Đặt lại tweak";
    LintBadge => "Lint · {0}", "Lint · {0}";
    LintClean => "Lint", "Lint";
    LintTitle => "Lint of {0}", "Lint của {0}";
    LintNone => "No design issues found.", "Không thấy lỗi thiết kế nào.";
    LintFix => "Fix: {0}", "Cách sửa: {0}";
    LintSend => "Ask the agent to fix", "Nhờ agent sửa";
    LintFailed => "Lint failed: {0}", "Không lint được: {0}";
    A11yTitle => "Accessibility", "Khả năng tiếp cận";
    A11yScope => "Checked on the page as it shows now (WCAG 2.2 AA). In a deck, a hidden slide is checked once shown.", "Kiểm trên trang như đang hiện (WCAG 2.2 AA). Với deck, slide đang ẩn được kiểm khi hiện ra.";
    A11yChecking => "Checking the page…", "Đang kiểm trang…";
    A11yNone => "No accessibility problems found.", "Không thấy lỗi tiếp cận nào.";
    A11yFailed => "The accessibility check did not run: {0}", "Không chạy được kiểm tra tiếp cận: {0}";
    A11yNoAnswer => "the preview did not answer", "bản xem trước không trả lời";
    A11ySlide => "Slide {0}", "Slide {0}";
    A11yRuleContrast => "Low text contrast", "Chữ tương phản thấp";
    A11yRuleImageAlt => "Image without alt text", "Ảnh thiếu alt";
    A11yRuleButtonName => "Button without a name", "Nút không có tên";
    A11yRuleLinkName => "Link without a name", "Link không có tên";
    A11yRuleLabel => "Form field without a label", "Ô nhập thiếu nhãn";
    A11yRuleLang => "Page language not set", "Trang chưa khai báo ngôn ngữ";
    A11yRuleHeading => "Heading level skipped", "Tiêu đề nhảy cấp";
    A11yRuleTarget => "Tap target under 24×24 px", "Vùng bấm nhỏ hơn 24×24 px";
    A11yMore => "{0}+ found: the first {0} are listed.", "Tìm thấy {0}+: chỉ liệt kê {0} cái đầu.";
    DrawPen => "Pen", "Bút";
    DrawBox => "Box", "Khung";
    DrawClear => "Clear", "Xoá nét";
    DrawAttach => "Attach to next message", "Gửi kèm tin nhắn sau";
    DrawAttached => "Annotation attached to the next message", "Đã đính kèm chú thích vào tin nhắn sau";
    DrawAttachedNoSnapshot => "Annotation attached (without a page snapshot)", "Đã đính kèm chú thích (không kèm ảnh chụp trang)";
    DrawFailed => "Could not attach the annotation: {0}", "Không đính kèm được chú thích: {0}";
    FilesAttached => "Files sent with the next message", "File gửi kèm tin nhắn sau";
    DeliverableNoArtifact => "The run ended without writing any file.", "Run đã xong nhưng không ghi file nào.";
    DeliverableNotTouched => "The run did not update the entry file {0}.", "Run không cập nhật file chính {0}.";
    DeliverableEntryMissing => "Open the file to preview from Files.", "Mở file cần xem trong khung File.";
    DeliverableTypeMismatch => "The entry file {0} is not the kind this project delivers.", "File chính {0} không đúng loại mà project cần.";
    DeliverableUnreadable => "The entry file {0} cannot be read.", "Không đọc được file chính {0}.";
    DeliverableProjectMissing => "The project folder is missing.", "Không thấy thư mục project.";

    // Studio: versions
    History => "History", "Lịch sử";
    VersionsTitle => "Versions of {0}", "Các phiên bản của {0}";
    VersionsOnlyHtml => "History is kept for HTML files only.", "Chỉ file HTML mới có lịch sử phiên bản.";
    NoVersions => "No versions yet.", "Chưa có phiên bản nào.";
    VersionLabel => "v{0}", "v{0}";
    SourceAi => "AI", "AI";
    SourceManual => "Manual", "Sửa tay";
    SourceRestore => "Restore", "Khôi phục";
    SourceSync => "Sync", "Đồng bộ";
    Current => "current", "hiện tại";
    View => "View", "Xem";
    Restore => "Restore", "Khôi phục";
    BackToLive => "Back to live preview", "Về preview hiện tại";
    ViewingVersion => "Viewing v{0}", "Đang xem v{0}";
    RestoreFailed => "Restore failed: {0}", "Không khôi phục được: {0}";
    Compare => "Compare", "So sánh";
    CompareWithCurrent => "Compare with current", "So với bản hiện tại";
    CompareVersions => "Compare v{0} and v{1}", "So sánh v{0} và v{1}";
    CompareAs => "Compare as", "Kiểu so sánh";
    SideBySide => "Side by side", "Cạnh nhau";
    Overlay => "Overlay", "Chồng lên";
    SourceDiff => "Source", "Mã nguồn";
    OverlayMode => "Overlay mode", "Kiểu chồng";
    CompareSplit => "Split", "Chia đôi";
    CompareFade => "Opacity", "Độ trong";
    SplitAt => "Split at", "Vị trí chia";
    OpacityOfB => "Opacity of B", "Độ đậm của B";
    PrevChange => "Previous change", "Thay đổi trước";
    NextChange => "Next change", "Thay đổi sau";
    CompareUnlinked => "Linked scrolling is off: the page is too large", "Không cuộn cùng nhau: trang quá lớn";
    UnchangedLines => "{0} unchanged lines", "{0} dòng không đổi";
    NoChanges => "No changes", "Không có thay đổi";
    LinesAddedRemoved => "{0} lines added, {1} removed", "thêm {0} dòng, bớt {1} dòng";
    ChangedSlides => "Slides changed: {0}", "Slide đã đổi: {0}";
    DiffTruncated => "Showing the first {0} rows", "Chỉ hiện {0} hàng đầu";
    DiffApproximate => "A large change: a few lines may show as changed that are not", "Thay đổi lớn: vài dòng không đổi có thể hiện là đã đổi";

    // Studio: export and handoff
    Export => "Export", "Xuất";
    ExportHtml => "HTML (single file)", "HTML (một file)";
    ExportZip => "ZIP (whole project)", "ZIP (cả project)";
    ExportPdf => "PDF", "PDF";
    ExportPng => "PNG image", "Ảnh PNG";
    ExportPptx => "PowerPoint (PPTX)", "PowerPoint (PPTX)";
    Exporting => "Exporting {0}…", "Đang xuất {0}…";
    Exported => "Exported {0}", "Đã xuất {0}";
    ExportNoAudio => "no audio", "không có tiếng";
    ExportAudioTrack => "1 audio track", "1 track âm thanh";
    ExportAudioTracks => "{0} audio tracks", "{0} track âm thanh";
    ExportImageScaled => "page is {0} px tall: image scaled to {1}% to fit", "trang cao {0} px: ảnh thu nhỏ còn {1}% cho vừa";
    ExportImageCut => "image cut at {0} px (page is {1} px): export PDF for the whole page", "ảnh bị cắt ở {0} px (trang cao {1} px): xuất PDF để có cả trang";
    ExportAbsentFiles => "the page uses files that are not in the project: {0}", "trang dùng các file không có trong project: {0}";
    ExportHtmlMissing => "the page uses files that are not in this HTML file: {0}. Export ZIP to keep them", "trang dùng các file không nằm trong file HTML này: {0}. Xuất ZIP để giữ đủ file";
    ExportLate => "the page was still adding content: some of it may be missing", "trang vẫn đang thêm nội dung: file có thể thiếu một phần";
    NotInZip => "Not in the ZIP: {0}", "Không có trong ZIP: {0}";
    NotInCopy => "Not in the copy: {0}", "Không có trong bản sao: {0}";
    ExportFailed => "Export failed: {0}", "Xuất không thành công: {0}";
    ErrorRef => "Ref: {0}", "Mã tra cứu: {0}";
    Handoff => "Handoff", "Bàn giao";
    HandoffOpenFolder => "Open project folder", "Mở thư mục project";
    HandoffCopyPrompt => "Copy prompt for a coding agent", "Chép prompt cho coding agent";
    PromptCopied => "Prompt copied", "Đã chép prompt";
    FolderOpened => "Folder opened", "Đã mở thư mục";
    HandoffFailed => "Handoff failed: {0}", "Bàn giao không thành công: {0}";

    // Studio: chat
    Chat => "Chat", "Chat";
    Conversation => "Conversation", "Cuộc trò chuyện";
    ConversationN => "Conversation {0}", "Cuộc trò chuyện {0}";
    NewConversation => "New conversation", "Cuộc trò chuyện mới";
    Fork => "Fork from here", "Rẽ nhánh từ đây";
    ForkTitle => "Fork of {0}", "Nhánh của {0}";
    DescribeChange => "Describe what to build or change.", "Mô tả thứ cần làm hoặc cần sửa.";
    ComposerPlaceholder => "Ask for a change…  (Enter to send, Shift+Enter for a new line)", "Nhập yêu cầu sửa…  (Enter để gửi, Shift+Enter để xuống dòng)";
    Send => "Send", "Gửi";
    SendAttachedOnly => "Apply the attached comments and drawings.", "Áp dụng các bình luận và hình vẽ đính kèm.";
    Queue => "Queue", "Xếp hàng";
    Stop => "Stop", "Dừng";
    Stopped => "Stopped", "Đã dừng";
    JumpToLatest => "Jump to latest", "Xuống tin mới nhất";
    Working => "Working", "Đang làm";
    Thinking => "Thinking", "Suy nghĩ";
    Answers => "Answers", "Câu trả lời";
    PreparingQuestions => "Preparing questions…", "Đang chuẩn bị câu hỏi…";
    PleaseAnswer => "Please answer: {0}", "Cần trả lời: {0}";
    SendAnswers => "Send answers", "Gửi câu trả lời";
    Sent => "Sent", "Đã gửi";
    Choose => "Choose…", "Chọn…";
    NoAgentSelected => "No coding agent selected. Choose one in Settings.", "Chưa chọn coding agent. Vào Cài đặt để chọn.";
    LostRunStream => "Lost the connection to the run stream.", "Mất kết nối tới luồng của run.";
    CannotOpenRunStream => "Could not open the run stream.", "Không mở được luồng của run.";
    StopFailed => "Stop failed: {0}", "Không dừng được: {0}";
    ToolLoopStopped => "Stopped: {0} failed {1} times in a row", "Đã dừng: {0} lỗi {1} lần liên tiếp";
    Queued => "Queued", "Đang chờ";
    QueuedHint => "Sent when the current turn ends", "Sẽ gửi khi lượt hiện tại xong";
    QueueWaitingOne => "1 message waiting", "1 tin đang chờ";
    QueueWaitingMany => "{0} messages waiting", "{0} tin đang chờ";
    QueueHeldHint => "Not sent, since the turn before was stopped", "Chưa gửi vì lượt trước đã dừng";
    QueueHeldLinkHint => "Not sent, since the connection to Contour was lost", "Chưa gửi vì mất kết nối tới Contour";
    Discard => "Discard", "Bỏ";
    Steer => "Steer", "Chen vào";
    SteerHint => "Send into the running turn now", "Gửi ngay vào lượt đang chạy";
    Steered => "Steered: {0}", "Đã chen vào: {0}";
    SteerFailed => "Steer failed: {0}", "Không chen vào được: {0}";
    MoveUp => "Move up", "Lên";
    MoveDown => "Move down", "Xuống";
    Edit => "Edit", "Sửa";
    StepOf => "Step {0}/{1}", "Bước {0}/{1}";
    Plan => "Plan", "Kế hoạch";

    // W3-agent: session mode, side chat, memory, Design Jury, transcript
    SessionMode => "Session mode", "Chế độ phiên";
    ModeDesign => "Design", "Thiết kế";
    ModeChat => "Ask", "Hỏi đáp";
    ModePlan => "Plan", "Lập kế hoạch";
    ModeDesignHint => "Build and edit the design", "Dựng và sửa thiết kế";
    ModeChatHint => "Talk it through; no file changes", "Trao đổi, không sửa file";
    ModePlanHint => "Write a plan first, then build", "Viết kế hoạch trước rồi mới dựng";
    SideChat => "Side chat", "Chat phụ";
    SideChatHint => "Ask the same agent on the side; the main chat keeps its place.", "Hỏi cùng agent ở một luồng riêng, chat chính vẫn giữ nguyên.";
    SideChatPlaceholder => "Ask a quick question…  (Enter to send)", "Hỏi nhanh một câu…  (Enter để gửi)";
    Memory => "Memory", "Ghi nhớ";
    MemoryHint => "The agent reads these facts on every turn of this project. Start a message with “Remember that…” to add one from the chat.", "Agent đọc các ghi nhớ này ở mọi lượt của project. Mở đầu tin nhắn bằng “Ghi nhớ:” để thêm ngay từ chat.";
    MemoryEmpty => "Nothing remembered yet.", "Chưa có ghi nhớ nào.";
    MemoryPlaceholder => "Add a fact, e.g. Brand color is teal", "Thêm ghi nhớ, ví dụ: màu thương hiệu là xanh ngọc";
    MemoryAdd => "Add", "Thêm";
    MemoryClear => "Forget all", "Xoá hết";
    MemoryFromChat => "from chat", "từ chat";
    DesignJury => "Design Jury", "Hội đồng thiết kế";
    JuryHint => "Five reviewers score each draft; the agent revises until the composite clears 8.0.", "Năm giám khảo chấm từng bản nháp; agent sửa tới khi điểm tổng đạt 8.0.";
    JuryRound => "Round {0}", "Vòng {0}";
    JuryReviewing => "The jury is reviewing…", "Hội đồng đang chấm…";
    JuryShipped => "Shipped at round {0}, composite {1}", "Chốt ở vòng {0}, điểm tổng {1}";
    JuryBelow => "Below the threshold at round {0}, composite {1}", "Chưa đạt ngưỡng ở vòng {0}, điểm tổng {1}";
    JuryInterrupted => "Interrupted, best composite {0}", "Bị ngắt, điểm tổng cao nhất {0}";
    JuryDegraded => "The jury could not score this run ({0})", "Hội đồng không chấm được lượt này ({0})";
    JuryMustFix => "{0} to fix", "{0} chỗ phải sửa";
    JuryOpenArtifact => "Open the shipped file", "Mở file đã chốt";
    RoleDesigner => "Designer", "Thiết kế";
    RoleCritic => "Critic", "Phê bình";
    RoleBrand => "Brand", "Thương hiệu";
    RoleA11y => "Accessibility", "Trợ năng";
    RoleCopy => "Copy", "Nội dung";
    AskModeWarning => "{0} in “Ask first” mode can wait for an approval nobody can give and hang until the idle timeout. If a run stalls, switch Permissions to Automatic in Settings.", "{0} ở chế độ “Hỏi trước” có thể chờ một lần duyệt không ai duyệt được và treo tới hết idle timeout. Nếu run bị treo, đổi Quyền sang Tự động trong Cài đặt.";
    ExportConversation => "Export conversation", "Xuất cuộc trò chuyện";
    ExportMarkdown => "Markdown (.md)", "Markdown (.md)";
    ExportJson => "JSON (.json)", "JSON (.json)";
    // W3 platform: terminal tabs, automations, MCP servers
    NewTerminal => "New terminal", "Terminal mới";
    TerminalTab => "Terminal {0}", "Terminal {0}";
    TerminalExited => "[process exited with code {0}]", "[tiến trình đã thoát, mã {0}]";
    TerminalFailed => "Could not open a terminal: {0}", "Không mở được terminal: {0}";
    TerminalHint => "Click here and type. The shell runs in the project folder.", "Bấm vào đây rồi gõ. Shell chạy trong thư mục project.";
    CloseTerminal => "Close terminal", "Đóng terminal";
    NavAutomations => "Automations", "Tự động hoá";
    AutomationsIntro => "Run a prompt on a schedule, in one project or in a fresh project each time.", "Chạy một prompt theo lịch, trong một project hoặc trong project mới mỗi lần.";
    RoutineName => "Name", "Tên";
    RoutineProject => "Project", "Project";
    RoutinePrompt => "Prompt", "Prompt";
    RoutineSchedule => "Schedule", "Lịch chạy";
    RoutineScheduleHint => "minute hour day month weekday, e.g. 0 9 * * 1-5, or @daily", "phút giờ ngày tháng thứ, ví dụ 0 9 * * 1-5, hoặc @daily";
    RoutineAdd => "Add routine", "Thêm routine";
    RoutineEnabled => "On", "Bật";
    RoutineRunNow => "Run now", "Chạy ngay";
    RoutineNextRun => "Next run: {0}", "Lần chạy tới: {0}";
    RoutineNotScheduled => "Not scheduled", "Chưa lên lịch";
    RoutineNoRuns => "No runs yet.", "Chưa chạy lần nào.";
    NoRoutines => "No routines yet.", "Chưa có routine nào.";
    RunStateRunning => "running", "đang chạy";
    RunStateSucceeded => "succeeded", "thành công";
    RunStateFailed => "failed", "lỗi";
    RunStateCanceled => "canceled", "đã huỷ";
    RunStateSkipped => "skipped: the previous run was still going", "bỏ qua: lần trước chưa xong";
    TriggerManual => "manual", "chạy tay";
    TriggerSchedule => "scheduled", "theo lịch";
    // Track B1-library: Design systems, Plugins/Skills, Media, Templates.
    NavMedia => "Media", "Media";
    NavTemplates => "Templates", "Template";
    AllFilter => "All", "Tất cả";
    AllCategories => "All categories", "Mọi nhóm";
    AllIndustries => "All industries", "Mọi ngành";
    AllProjectsFilter => "All projects", "Mọi project";
    Category => "Category", "Nhóm";
    PluginKindWorkflows => "Workflows", "Quy trình";
    PluginKindBlocks => "Building blocks", "Khối dựng";
    Surface => "Surface", "Bề mặt";
    SurfaceWeb => "Web", "Web";
    Source => "Source", "Nguồn";
    SourceLabel => "Source", "Nguồn";
    Accept => "Accept", "Nhận";
    Reject => "Reject", "Bỏ";
    CopyPrompt => "Copy prompt", "Chép prompt";
    Download => "Download", "Tải về";
    Upload => "Upload", "Tải lên";
    Uploaded => "Uploaded", "Đã tải lên";
    GeneratedAsset => "Generated", "Do AI tạo";
    Browse => "Browse…", "Chọn…";
    Install => "Install", "Cài";
    Use => "Use", "Dùng";
    TryIt => "Try it", "Dùng thử";
    Previous => "Previous", "Trước";
    Next => "Next", "Sau";
    Failed => "Failed", "Thất bại";
    Description => "Description", "Mô tả";
    Prompt => "Prompt", "Prompt";
    Generate => "Generate", "Sinh";
    Fullscreen => "Fullscreen", "Toàn màn hình";
    OpenInNewTab => "Open in new tab", "Mở trong tab mới";
    ProjectLabel => "Project", "Project";
    ChooseProject => "Choose a project", "Chọn project";
    NoMatches => "Nothing matches the filters.", "Không có mục nào khớp bộ lọc.";
    ClearFilters => "Clear filters", "Xoá bộ lọc";
    SelectPlaceholder => "Select…", "Chọn…";
    SelectItem => "Select", "Chọn";
    ClearSelection => "Clear selection", "Bỏ chọn";
    ClearSearch => "Clear search", "Xoá tìm kiếm";
    DeleteNamed => "Delete {0}", "Xoá {0}";
    Kind => "Kind", "Loại";
    Desktop => "Desktop", "Desktop";
    Mobile => "Mobile", "Mobile";
    Industry => "Industry", "Ngành";
    Filters => "Filters", "Bộ lọc";
    AllDevices => "All devices", "Mọi thiết bị";
    DsPageSub => "Brand kits the agent designs with.", "Bộ nhận diện agent dùng khi thiết kế.";
    DsSearch => "Search design systems", "Tìm design system";
    DsEmptyMine => "No design systems yet. Create one from a brief, a website or a copy of a preset.", "Chưa có design system nào. Tạo từ mô tả, website hoặc bản sao của một preset.";
    DsNoMatch => "No design systems match the search.", "Không có design system nào khớp.";
    ChatDefault => "Chat default", "Mặc định";
    Published => "Published", "Đã xuất bản";
    Draft => "Draft", "Bản nháp";
    Publish => "Publish", "Xuất bản";
    MarkDraft => "Back to draft", "Chuyển về nháp";
    UseInNewProject => "Use in a new project", "Dùng cho project mới";
    EditWithAgent => "Edit with agent", "Sửa bằng agent";
    CopyToYourSystems => "Copy to your systems", "Chép về của tôi";
    DefaultForNewChats => "Default for new projects", "Mặc định cho project mới";
    DefaultNeedsPublished => "Publish this system first", "Cần xuất bản trước";
    DefaultSet => "New chats now start with this design system.", "Chat mới sẽ dùng design system này.";
    DefaultCleared => "No default design system now.", "Đã bỏ design system mặc định.";
    MoreActions => "More actions", "Thêm thao tác";
    DownloadZip => "Download ZIP", "Tải ZIP";
    DuplicateAction => "Duplicate", "Nhân bản";
    DsBrandNote => "Inspired by {0}'s public design language. Not affiliated with or endorsed by {0}. Trademarks belong to their owners.", "Lấy cảm hứng từ ngôn ngữ thiết kế công khai của {0}. Không liên kết với {0} và không được {0} bảo trợ. Nhãn hiệu thuộc về chủ sở hữu.";
    DsDeleteConfirm => "Delete the design system \"{0}\"? Its files are removed.", "Xoá design system \"{0}\"? Các file của nó sẽ bị xoá.";
    DsReviewTitle => "Review this design system", "Duyệt design system này";
    DsReviewBody => "Approve it to publish, or say what needs work and an agent revises it for you to accept.", "Duyệt để xuất bản, hoặc ghi chỗ cần sửa để agent sửa rồi chờ duyệt.";
    LooksGood => "Looks good", "Ổn rồi";
    NeedsWork => "Needs work…", "Cần sửa…";
    DsApproved => "Published.", "Đã xuất bản.";
    Section => "Section", "Mục";
    WholeSystem => "Whole system", "Toàn bộ";
    WhatNeedsWork => "What needs work", "Cần sửa gì";
    FeedbackPlaceholder => "Warmer greens, less contrast in buttons…", "Xanh lá ấm hơn, nút bớt tương phản…";
    ReviseWithAgent => "Revise with agent", "Nhờ agent sửa";
    RevisionStarted => "The agent is revising a copy. Review it when it is ready.", "Agent đang sửa một bản sao. Duyệt khi xong.";
    RevisionAccepted => "Revision applied.", "Đã áp dụng bản sửa.";
    RevisionRejected => "Revision discarded.", "Đã bỏ bản sửa.";
    RevisionFor => "Revision: {0}", "Bản sửa: {0}";
    TokenRebuildRevision => "Token contract rebuild", "Dựng lại token";
    AgentRevising => "Agent revising…", "Agent đang sửa…";
    AwaitingReview => "Awaiting review", "Chờ duyệt";
    ShowProposedChanges => "Show the proposed files", "Xem file đề xuất";
    KitTab => "Kit", "Kit";
    Showcase => "Showcase", "Showcase";
    Tokens => "Tokens", "Token";
    ExportTokensMenu => "Export tokens", "Xuất token";
    TokenFormatDtcg => "Design Tokens (tokens.json)", "Design Tokens (tokens.json)";
    TokenFormatTailwindV4 => "Tailwind v4 theme", "Theme Tailwind v4";
    TokenFormatTailwindV3 => "Tailwind v3 preset", "Preset Tailwind v3";
    TokenFormatFigma => "Figma variables", "Biến Figma";
    TokensCopied => "Copied {0}", "Đã chép {0}";
    TokensCopyFailed => "Could not copy the tokens: {0}", "Không chép được token: {0}";
    ErrNoTokens => "This design system has no tokens to export.", "Design system này không có token để xuất.";
    ErrTokensUnreadable => "The file holds no design tokens Contour can read (DTCG or Figma variables JSON).", "File không có design token mà Contour đọc được (JSON DTCG hoặc biến Figma).";
    ErrTokensUnreadableNamed => "{0}: this token's name or value cannot be used in CSS.", "{0}: tên hoặc giá trị token này không dùng được trong CSS.";
    ErrTooManyTokens => "The file has more than {0} tokens.", "File có hơn {0} token.";
    ErrTokensMissingColours => "The tokens define no background, foreground and primary colours.", "Bộ token không có màu nền, màu chữ và màu chính.";
    TokensJsonHint => "You can also paste a DTCG tokens.json or a Figma variables JSON file.", "Cũng dán được file tokens.json DTCG hoặc JSON biến Figma.";
    DesignMd => "DESIGN.md", "DESIGN.md";
    CopiedDesignMd => "DESIGN.md copied", "Đã chép DESIGN.md";
    TokensUpToDate => "Every token is bound; nothing to rebuild.", "Đủ token, không cần dựng lại.";
    RebuildProposed => "A rebuilt tokens.css is waiting for review.", "Bản tokens.css dựng lại đang chờ duyệt.";
    AssetsUploaded => "Uploaded.", "Đã tải lên.";
    AssetDeleted => "Asset deleted.", "Đã xoá asset.";
    LargePreview => "Large preview", "Xem lớn";
    Palette => "Palette", "Bảng màu";
    Typography => "Typography", "Kiểu chữ";
    TypeSample => "The quick brown fox jumps over the lazy dog.", "Chữ mẫu cho phần nội dung, đủ dấu tiếng Việt.";
    TokenContract => "Token contract", "Token contract";
    GradeExcellent => "Excellent", "Rất tốt";
    GradeUsable => "Usable", "Dùng được";
    GradeNeedsReview => "Needs review", "Cần xem lại";
    GradeNeedsRebuild => "Needs rebuild", "Cần dựng lại";
    MissingTokens => "{0} tokens fall back to defaults", "{0} token đang dùng giá trị mặc định";
    RebuildTokens => "Rebuild tokens", "Dựng lại token";
    BrandAssets => "Brand assets", "Asset thương hiệu";
    UploadLogoOrFont => "Upload logo or font", "Tải logo hoặc font";
    NoAssets => "This system ships no logos or fonts.", "Design system này không kèm logo hay font.";
    NoAssetsMine => "Add logos, images and fonts (U).", "Thêm logo, ảnh và font (U).";
    PreviewPages => "Preview pages", "Trang xem trước";
    DsCreateSub => "From a brief, a website, a repository, Figma, files, a pasted DESIGN.md or CSS, or a copy.", "Từ mô tả, website, repo, Figma, file, DESIGN.md hoặc CSS dán vào, hoặc bản sao.";
    SourceDescribe => "Describe", "Mô tả";
    SourceWebsite => "Website", "Website";
    SourceGithub => "GitHub", "GitHub";
    SourceFigma => "Figma", "Figma";
    SourceFiles => "Files", "File";
    SourcePaste => "Paste DESIGN.md", "Dán DESIGN.md";
    SourceCss => "CSS variables", "Biến CSS";
    SourceCopy => "Copy existing", "Chép bộ có sẵn";
    WebsiteUrls => "Website URLs, one per line", "URL website, mỗi dòng một URL";
    WebsiteUrlsPlaceholder => "https://example.com", "https://example.com";
    StartFromBrand => "Start from a brand", "Bắt đầu từ thương hiệu";
    BrandPickerSub => "The agent studies the brand's website.", "Agent sẽ đọc website của thương hiệu.";
    SearchBrands => "Search brands", "Tìm thương hiệu";
    GithubRepo => "GitHub repository", "Repo GitHub";
    GithubRepoPlaceholder => "owner/repo or https://github.com/owner/repo", "owner/repo hoặc https://github.com/owner/repo";
    FigmaUrl => "Figma file URL", "URL file Figma";
    FigmaUrlPlaceholder => "https://www.figma.com/file/…", "https://www.figma.com/file/…";
    FigmaHint => "The agent reads Figma through a Figma tool when it has one; add a website or files too for best results.", "Agent đọc Figma qua công cụ Figma nếu có; nên thêm website hoặc file để kết quả tốt hơn.";
    SourceFilesHint => "Screenshots, logos, CSS or theme files, up to 20 MB in all.", "Ảnh chụp, logo, file CSS hoặc theme, tổng tối đa 20 MB.";
    PasteDesignMdPlaceholder => "# Brand\n\n- **Primary** `#2f6b3a`\n…", "# Thương hiệu\n\n- **Chính** `#2f6b3a`\n…";
    PasteCssPlaceholder => ":root { --background: 0 0% 100%; --foreground: …; --primary: …; }", ":root { --background: 0 0% 100%; --foreground: …; --primary: …; }";
    CssHint => "A shadcn theme, a Tailwind @theme block or plain :root variables. Background, foreground and primary are required.", "Theme shadcn, khối @theme của Tailwind hoặc biến :root. Bắt buộc có background, foreground và primary.";
    CopyFrom => "Copy from", "Chép từ";
    ChooseDesignSystem => "Choose a design system", "Chọn design system";
    CopyOfName => "{0} copy", "Bản sao {0}";
    NotesOptional => "Notes (optional)", "Ghi chú (không bắt buộc)";
    NotesPlaceholder => "What to keep, what to change…", "Giữ gì, đổi gì…";
    PhaseSources => "Reading the sources", "Đọc nguồn";
    PhaseDesign => "Writing DESIGN.md", "Viết DESIGN.md";
    PhaseTokens => "Writing tokens.css", "Viết tokens.css";
    PhaseChecking => "Checking and installing", "Kiểm tra và cài";
    PluginsPageSub => "Expert workflows the agent can run. Use one or make your own.", "Quy trình agent chạy được. Dùng sẵn hoặc tự tạo.";
    SkillsPageSub => "Instructions the agent follows for one kind of work. Use, edit or add your own.", "Hướng dẫn agent làm theo cho từng loại việc. Dùng, sửa hoặc tự thêm.";
    SkillGroupPrototypes => "Prototypes", "Prototype";
    SkillGroupSlides => "Slides", "Slide";
    SkillGroupImages => "Images", "Ảnh";
    SkillGroupVideo => "Video & audio", "Video và âm thanh";
    SkillGroupDesignSystems => "Design systems", "Design system";
    SkillGroupDocuments => "Documents", "Tài liệu";
    SkillGroupCreative => "Creative", "Sáng tạo";
    SkillGroupOther => "Other", "Khác";
    ShowLess => "Show less", "Thu gọn";
    NavSkills => "Skills", "Skill";
    ScopeOfficial => "Official", "Chính thức";
    ScopePersonal => "Personal", "Cá nhân";
    SearchPlugins => "Search", "Tìm";
    PluginsEmptyPersonal => "Nothing here yet. Create a plugin or a skill.", "Chưa có gì. Hãy tạo plugin hoặc skill.";
    BackToList => "Back", "Quay lại";
    ByAuthor => "by {0}", "của {0}";
    UsePlugin => "Use plugin", "Dùng plugin";
    ExampleBrief => "Example brief", "Brief mẫu";
    Workflow => "Workflow", "Quy trình";
    ContextSkills => "Skills", "Skill";
    Craft => "Craft", "Craft";
    Atoms => "Atoms", "Atom";
    Capabilities => "Capabilities", "Quyền cần có";
    SourceBundled => "Bundled with the app.", "Đi kèm app.";
    SourceUserFolder => "Installed in your data folder.", "Cài trong thư mục dữ liệu.";
    DeveloperDetails => "Developer details", "Chi tiết cho nhà phát triển";
    UninstallConfirm => "Uninstall the plugin {0}?", "Gỡ plugin {0}?";
    VerbatimNotice => "Taken verbatim from this skill's SKILL.md.", "Lấy nguyên văn từ SKILL.md của skill.";
    OverrideNotice => "Editing a built-in skill saves a personal override; delete it to get the built-in back.", "Sửa skill có sẵn sẽ lưu một bản riêng; xoá bản riêng để dùng lại bản gốc.";
    DeleteOrReset => "Delete", "Xoá";
    SkillName => "Name", "Tên";
    Triggers => "Triggers", "Từ khoá kích hoạt";
    TriggersPlaceholder => "Comma separated: brand, voice", "Cách nhau bằng dấu phẩy: brand, voice";
    SkillBody => "Instructions (SKILL.md body)", "Hướng dẫn (thân SKILL.md)";
    CreateTitle => "Create", "Tạo mới";
    CreateWithAgent => "Plugin with agent", "Plugin bằng agent";
    InstallFromFolder => "Install from folder", "Cài từ thư mục";
    AddFromLink => "From link", "Từ link";
    AddFromLinkHint => "A GitHub repository or an archive link. The agent installs it in a new project.", "Repo GitHub hoặc link file nén. Agent sẽ cài nó trong một project mới.";
    PluginLink => "Plugin link", "Link plugin";
    PluginLinkPlaceholder => "github:owner/repo/path or https://…/plugin.zip", "github:owner/repo/path hoặc https://…/plugin.zip";
    FetchWithAgent => "Fetch with agent", "Nhờ agent tải";
    NewSkill => "New skill", "Skill mới";
    CreateWithAgentHint => "Describe the plugin. A new project asks the agent to write it and install it.", "Mô tả plugin. Một project mới sẽ nhờ agent viết và cài nó.";
    PluginBrief => "What should the plugin do?", "Plugin cần làm gì?";
    PluginBriefPlaceholder => "Turn a recipe into a printable card with a photo and steps", "Biến công thức nấu ăn thành thẻ in được có ảnh và các bước";
    StartWithAgent => "Start with agent", "Bắt đầu với agent";
    InstallFromFolderHint => "A folder with SKILL.md or open-design.json. A folder with only SKILL.md is copied into your skills, others into your plugins.", "Thư mục có SKILL.md hoặc open-design.json. Thư mục chỉ có SKILL.md được chép vào skill của tôi, còn lại vào plugin của tôi.";
    PluginPathPlaceholder => "/Users/me/plugins/recipe-cards", "/Users/me/plugins/recipe-cards";
    UsingSkill => "Skill: {0}", "Skill: {0}";
    FromAgentCli => "From agent CLI", "Từ agent CLI";
    ImportCount => "Import ({0})", "Nhập ({0})";
    Imported => "Imported", "Đã nhập";
    NoAgentSkills => "No skills found", "Không thấy skill nào";
    FolderPathNotFull => "Enter the folder's full path, starting with / or ~", "Nhập đường dẫn đầy đủ của thư mục, bắt đầu bằng / hoặc ~";
    FolderNotFound => "No folder at this path. Check the spelling.", "Không có thư mục nào ở đường dẫn này. Kiểm tra lại chính tả.";
    FolderNothingToInstall => "This folder has no SKILL.md or open-design.json.", "Thư mục này không có SKILL.md hay open-design.json.";
    FolderNameTaken => "A skill or plugin with this name is already installed.", "Đã cài một skill hoặc plugin cùng tên.";
    AgentSkillsFoundOne => "1 skill is in your agent CLI folders.", "Có 1 skill trong thư mục agent CLI.";
    AgentSkillsFoundMany => "{0} skills are in your agent CLI folders.", "Có {0} skill trong thư mục agent CLI.";
    ImportSkills => "Import skills", "Nhập skill";
    AgentSkillsWhere => "Put a skill folder with a SKILL.md in one of these folders, then refresh:", "Đặt một thư mục skill có SKILL.md vào một trong các thư mục sau, rồi làm mới:";
    AgentSkillsNoMatch => "No skills match the search.", "Không có skill nào khớp tìm kiếm.";
    SkillNameTaken => "A skill named {0} already exists", "Đã có skill tên {0}";
    AgentSkillsFailed => "Could not read the agent skills: {0}", "Không đọc được skill của agent: {0}";
    CopyToClaudeCode => "Copy to Claude Code", "Chép sang Claude Code";
    CopiedToClaudeCode => "Copied to {0}", "Đã chép vào {0}";
    ClaudeCodeHasSkill => "Claude Code already has a skill named {0} at {1}. Remove that folder to copy again.", "Claude Code đã có skill tên {0} tại {1}. Xoá thư mục đó để chép lại.";
    ClaudeCodeFolderInTheWay => "Something named {0} is in the way at {1} (not a skill). Remove it to copy again.", "Có thứ tên {0} chắn ở {1} (không phải skill). Xoá nó để chép lại.";
    UseInClaudeCode => "Use in Claude Code", "Dùng trong Claude Code";
    ShowCommandAnyway => "Show the command anyway", "Vẫn hiện lệnh";
    RunToCopySkill => "Run this in a terminal to copy the skill into Claude Code (the app copies it in one click):", "Chạy lệnh này trong terminal để chép skill sang Claude Code (bản app chép bằng một cú bấm):";
    SkillHasNoDescription => "This skill has no description: Claude Code shows its model the first line of the text instead.", "Skill này chưa có mô tả: Claude Code lấy dòng đầu của nội dung làm mô tả cho model.";
    SkillHasHiddenCharacters => "This skill has hidden characters. Claude Code reads them; below each is marked by its code, such as ⟨U+200B⟩.", "Skill này có ký tự ẩn. Claude Code vẫn đọc các ký tự này; bên dưới, mỗi ký tự hiện bằng mã của nó, ví dụ ⟨U+200B⟩.";
    SkillChangedReview => "Skill changed since you opened this. Review it again.", "Skill đã đổi từ lúc mở màn này. Xem lại trước khi chép.";
    SkillCopyReview => "SKILL.md to copy", "SKILL.md sẽ chép";
    DiffersFromContour => "Differs from Contour", "Khác bản trong Contour";
    ReviewAndReplace => "Review and replace", "Xem và thay";
    SourceFilesDiffer => "Files that differ", "Các file khác nhau";
    FileAdded => "added", "thêm";
    FileRemoved => "removed", "bớt";
    FileChanged => "changed", "đổi";
    SourceSkillMd => "SKILL.md at the source", "SKILL.md ở nguồn";
    ContourSkillMd => "SKILL.md in Contour now", "SKILL.md đang có trong Contour";
    ContourCopyKept => "Contour's current copy is kept; you can restore it once.", "Bản đang có trong Contour được giữ lại và khôi phục được một lần.";
    ReplaceWithSource => "Replace", "Thay";
    SourceHasHiddenCharacters => "This skill has hidden characters. Agents read them; below each is marked by its code, such as ⟨U+200B⟩.", "Skill này có ký tự ẩn. Agent vẫn đọc các ký tự này; bên dưới, mỗi ký tự hiện bằng mã của nó, ví dụ ⟨U+200B⟩.";
    SourceChangedReview => "Source changed since you opened this. Review it again.", "Nguồn đã đổi từ lúc mở màn này. Xem lại trước khi thay.";
    ReplaceFailed => "Could not replace: {0}", "Không thay được: {0}";
    ReplacedFromSource => "Replaced with the source.", "Đã thay bằng bản nguồn.";
    RestorePreviousVersion => "Restore previous version", "Khôi phục bản trước";
    RestoredPreviousVersion => "Previous version restored.", "Đã khôi phục bản trước.";
    SourceReviewFailed => "Could not load the source: {0}", "Không tải được bản nguồn: {0}";
    UndoRestore => "Undo restore", "Hoàn tác khôi phục";
    RestoreUndone => "Restore undone.", "Đã hoàn tác khôi phục.";
    ChangedElsewhere => "Changed elsewhere since you opened it. Reload shows the new copy and drops what you typed; Save anyway writes over it.", "Đã bị sửa ở nơi khác từ lúc mở. Tải lại để xem bản mới, phần đang gõ sẽ mất; Vẫn lưu sẽ ghi đè bản đó.";
    ReloadNewCopy => "Reload", "Tải lại";
    KeptUnsavedCopy => "{0} changed elsewhere before your edits were saved. They are kept in {1}.", "{0} đã bị sửa ở nơi khác trước khi phần đang gõ được lưu. Phần đó được giữ trong {1}.";
    NotesChangedElsewhere => "The deck changed elsewhere while the note was saved. The note is still here: save it again.", "Bản trình chiếu vừa bị sửa ở nơi khác trong lúc lưu ghi chú. Ghi chú vẫn còn ở đây, hãy lưu lại.";
    // Reload failed: what is typed stays, and so do Reload and Save anyway.
    ReloadFailed => "Could not load the new copy: {0}", "Không tải được bản mới: {0}";
    // A Save of a bundled skill refused: a user skill whose folder name differs only in case is in the way (409).
    // Reload of a skill form found the skill deleted on disk (404).
    SkillDeletedElsewhere => "This skill was deleted elsewhere. Save anyway puts it back with what you typed.", "Skill này đã bị xoá ở nơi khác. Vẫn lưu sẽ tạo lại skill với nội dung đang gõ.";
    SkillNamedAlike => "Not saved: your skill {0} has nearly the same name (only upper or lower case differs) and would be written over. Rename or remove it, then save.", "Chưa lưu: skill {0} có tên gần trùng (chỉ khác chữ hoa, chữ thường) và sẽ bị ghi đè. Đổi tên hoặc xoá skill đó rồi lưu lại.";
    SaveAnyway => "Save anyway", "Vẫn lưu";
    FilesToCopy => "Files to copy", "Các file sẽ chép";
    ShowCommand => "Show the command", "Hiện lệnh";
    SkillCallsContour => "This skill calls Contour tools; it may not work outside Contour.", "Skill này gọi công cụ của Contour; ngoài Contour có thể không chạy.";
    CopyAnyway => "Copy anyway", "Vẫn chép";
    CopyToClaudeFailed => "Could not copy: {0}", "Không chép được: {0}";
    MediaPageSub => "Every image, video and audio file across your projects.", "Mọi ảnh, video và âm thanh trong các project.";
    GenerateMedia => "Generate", "Sinh media";
    Library => "Library", "Thư viện";
    MediaQueue => "Queue", "Hàng đợi";
    Providers => "Providers", "Provider";
    HyperframesMp4 => "Video to MP4", "Video ra MP4";
    SetUpProviders => "Set up providers", "Thiết lập nhà cung cấp";
    MediaProviderError => "{0} returned an error: {1}", "{0} báo lỗi: {1}";
    Images => "Images", "Ảnh";
    Videos => "Videos", "Video";
    Image => "Image", "Ảnh";
    Video => "Video", "Video";
    SearchMedia => "Search files", "Tìm file";
    ChatToDesign => "Chat to design", "Thiết kế từ đây";
    ChatToDesignPlaceholder => "What to design with them (optional)", "Thiết kế gì từ các file này (không bắt buộc)";
    DeleteAssetsConfirm => "Delete {0} files from their projects?", "Xoá {0} file khỏi project của chúng?";
    MediaEmptyTitle => "No media yet", "Chưa có media";
    MediaEmptyBody => "Upload files or generate an image, video or audio clip.", "Tải file lên hoặc sinh ảnh, video, âm thanh.";
    MediaPromptPlaceholder => "A ceramic teapot on linen, soft morning light", "Ấm trà gốm trên vải lanh, nắng sớm dịu";
    Ratio => "Ratio", "Tỉ lệ";
    Voice => "Voice", "Giọng";
    VoicePlaceholder => "ElevenLabs voice id (optional)", "Voice id ElevenLabs (không bắt buộc)";
    SaveTo => "Save to", "Lưu vào";
    MediaLibraryProject => "Media library", "Thư viện media";
    NoKey => "no key", "chưa có key";
    ProviderNeedsKey => "This model's provider has no API key yet.", "Provider của model này chưa có API key.";
    AddToQueue => "Add to queue", "Thêm vào hàng đợi";
    QueueEmpty => "Nothing queued.", "Hàng đợi trống.";
    TaskQueued => "queued", "đang chờ";
    TaskDone => "done", "xong";
    TaskInterrupted => "interrupted", "bị ngắt";
    ProvidersHint => "Leave a key empty to keep the saved one. If you change the base URL, enter the key again.", "Để trống key thì giữ key cũ. Đổi base URL thì nhập lại key.";
    KeyDroppedNewUrl => "New base URL: the saved key was removed. Enter the API key again.", "Base URL mới nên key đã lưu bị bỏ. Hãy nhập lại API key.";
    SavedKeyDropped => "Saved, but {0} needs its API key again.", "Đã lưu, nhưng {0} cần nhập lại API key.";
    KeySaved => "Key saved ···{0}", "Đã lưu key ···{0}";
    KeyFromEnv => "Key from environment", "Key từ biến môi trường";
    Mp4Hint => "Renders a motion project to an MP4 saved in the project. Needs Chrome and ffmpeg.", "Render project chuyển động ra MP4 lưu trong project. Cần Chrome và ffmpeg.";
    Mp4ProjectsFailed => "Could not load the motion projects: {0}", "Không tải được danh sách project chuyển động: {0}";
    Mp4NoMotionProjects => "No motion project yet. On Home, pick Motion and describe your video: the project shows up here.", "Chưa có project chuyển động. Ở Trang chủ, chọn Motion rồi mô tả video: project sẽ hiện ở đây.";
    FramesPerSecond => "Frames per second", "Khung hình mỗi giây";
    RenderMp4 => "Render MP4", "Render MP4";
    Mp4Saved => "Saved {0}.", "Đã lưu {0}.";
    TemplatesPageSub => "Start from a design template, a media prompt, or a project you saved.", "Bắt đầu từ design template, prompt media hoặc project đã lưu.";
    DesignTemplates => "Design templates", "Design template";
    ImagePrompts => "Image prompts", "Prompt ảnh";
    VideoPrompts => "Video prompts", "Prompt video";
    MyTemplates => "My templates", "Template của tôi";
    TemplateType => "Type", "Loại";
    SearchTemplates => "Search templates", "Tìm template";
    SearchPrompts => "Search prompts", "Tìm prompt";
    TemplatesCount => "{0} templates", "{0} template";
    NoExample => "This template has no rendered example.", "Template này chưa có bản mẫu.";
    DownloadHtml => "Download HTML", "Tải HTML";
    Remix => "Remix", "Remix";
    SaveProjectAsTemplate => "Save a project as a template", "Lưu project thành template";
    TemplateName => "Template name", "Tên template";
    SaveAsTemplate => "Save as template", "Lưu thành template";
    NoSavedTemplates => "No saved templates yet.", "Chưa có template nào được lưu.";
    FilesCount => "{0} files", "{0} file";
    OpenConversation => "Open", "Mở";
    McpTitle => "MCP servers", "MCP server";
    McpIntro => "External MCP servers the agent can use.", "MCP server ngoài mà agent dùng được.";
    McpAdd => "Add server", "Thêm server";
    McpId => "Id", "Id";
    McpCommand => "Command", "Lệnh";
    McpArgs => "Arguments, one per line", "Tham số, mỗi dòng một tham số";
    McpUrl => "URL", "URL";
    McpUseOauth => "Sign in with OAuth", "Đăng nhập bằng OAuth";
    McpTest => "Test", "Kiểm tra";
    McpTestOk => "Connected, {0} tools", "Đã kết nối, {0} tool";
    McpNeedsAuth => "Sign-in required", "Cần đăng nhập";
    McpConnect => "Sign in", "Đăng nhập";
    McpSignedIn => "Signed in", "Đã đăng nhập";
    McpSignOut => "Sign out", "Đăng xuất";
    McpSignOutFailed => "Could not sign out: {0}", "Không đăng xuất được: {0}";
    McpFinishInBrowser => "Finish signing in in the browser, then test again.", "Đăng nhập xong trong trình duyệt rồi bấm Kiểm tra lại.";
    McpNoServers => "No MCP servers yet.", "Chưa có MCP server nào.";
    McpNotSavedYet => "Not saved yet: {0} needs a command or URL.", "Chưa lưu: {0} cần command hoặc URL.";
    McpUsedBy => "Agents that use these servers:", "Agent dùng các server này:";
    Remove => "Remove", "Gỡ";

    // Redesign: shell, home gallery, empty states, section hints
    MainNavigation => "Main navigation", "Điều hướng chính";
    CollapseSidebar => "Collapse sidebar", "Thu gọn thanh bên";
    ExpandSidebar => "Expand sidebar", "Mở rộng thanh bên";
    HomeSubtitle => "Describe it in a sentence. The agent builds a live prototype or deck you keep refining.", "Mô tả bằng một câu. Agent dựng prototype hoặc deck chạy được để chỉnh tiếp.";
    TemplatesShowFewer => "Show fewer", "Thu gọn";
    PurposePitch => "Pitch", "Gọi vốn";
    PurposeReport => "Report", "Báo cáo";
    PurposeTraining => "Training", "Đào tạo";
    PurposeSales => "Sales & marketing", "Bán hàng";
    PurposeEvent => "Event & talk", "Sự kiện";
    PurposeStory => "Story & portfolio", "Câu chuyện";
    TemplatesSuggested => "Fits your brief", "Hợp với brief";
    CommentsGoNextOne => "1 comment goes with your next message", "1 bình luận sẽ gửi kèm tin nhắn tiếp theo";
    CommentsGoNextMany => "{0} comments go with your next message", "{0} bình luận sẽ gửi kèm tin nhắn tiếp theo";
    TemplateSelected => "Selected", "Đang chọn";
    ProjectsEmptyTitle => "No projects yet", "Chưa có project nào";
    ProjectsEmptyBody => "Write a brief on Home, or open a folder you already have.", "Viết brief ở Trang chủ, hoặc mở một thư mục có sẵn.";
    OtherAgentsCount => "Other agents ({0})", "Agent khác ({0})";
    AgentSectionHint => "The coding agent that runs briefs on this machine.", "Coding agent chạy brief trên máy này.";
    PermissionsHint => "What the agent may do without asking.", "Những việc agent được làm mà không cần hỏi.";
    AppearanceHint => "Follows the system unless you pin a theme.", "Theo hệ thống, trừ khi chọn cố định một chế độ.";
    LanguageHint => "Applies to the whole app.", "Áp dụng cho cả app.";
    NewRoutine => "New routine", "Routine mới";
    RoutinesTitle => "Routines", "Routine";
    NoRoutinesBody => "Add one above to run a prompt on a schedule.", "Thêm một routine ở trên để chạy prompt theo lịch.";
    PreviewEmptyTitle => "Nothing to preview yet", "Chưa có gì để preview";
    DescribeChangeTitle => "Start the conversation", "Bắt đầu trò chuyện";
    Files => "Files", "File";
    TurnOk => "done", "xong";
    TurnFailed => "failed", "lỗi";
    DsDialogTitle => "New design system", "Design system mới";
    DsDialogBody => "The agent writes DESIGN.md and tokens.css from this brief. The new system is selected when it is ready.", "Agent viết DESIGN.md và tokens.css theo mô tả này. Xong thì design system mới được chọn sẵn.";
    DsName => "Name", "Tên";
    DsBrief => "Brand brief", "Mô tả thương hiệu";

    // Brand
    Tagline => "Design with your agent", "Thiết kế cùng agent";

    // Studio layout and preview toolbar
    HideFiles => "Hide files", "Ẩn danh sách file";
    ShowFiles => "Show files", "Hiện danh sách file";

    // Studio files, viewers, screenshots (B4)
    NewFileMenu => "New or upload", "Tạo mới hoặc tải lên";
    UploadFiles => "Upload files", "Tải file lên";
    PasteAsFile => "Paste as text file", "Dán thành file văn bản";
    CreateNew => "Create", "Tạo mới";
    NewDocument => "New document", "Tài liệu mới";
    NewDocumentHere => "New document here", "Tài liệu mới ở đây";
    NewPage => "New page", "Trang mới";
    NewSketch => "New sketch", "Sketch mới";
    NewFolder => "New folder", "Thư mục mới";
    NewFolderHere => "New folder here", "Thư mục mới ở đây";
    NewTab => "New tab", "Tab mới";
    OpenFileEllipsis => "Open file…", "Mở file…";
    SearchFiles => "Search files…", "Tìm file…";
    FilesViewAs => "Show files", "Cách hiện file";
    FilesViewTree => "Folders", "Theo thư mục";
    FilesViewKind => "By kind", "Theo loại";
    FilterByKind => "Filter by kind", "Lọc theo loại";
    FolderPath => "Folder path", "Đường dẫn thư mục";
    FolderUp => "Up one folder", "Lên thư mục cha";
    ProjectRoot => "Project", "Project";
    NoMatchingFiles => "No matching files", "Không có file khớp";
    SelectFile => "Select", "Chọn";
    RowMenu => "More actions", "Thao tác khác";
    OpenInTab => "Open in tab", "Mở trong tab";
    OpenThisFolder => "Open folder", "Mở thư mục";
    NotSaved => "Not saved", "Chưa lưu được";
    DownloadFile => "Download", "Tải xuống";
    CopyPath => "Copy path", "Chép đường dẫn";
    CopyFullPath => "Copy full path", "Chép đường dẫn đầy đủ";
    PathCopied => "Copied {0}", "Đã chép {0}";
    MoveTo => "Move to folder…", "Chuyển vào thư mục…";
    Move => "Move", "Chuyển";
    MoveItems => "{0} item(s) will move.", "Sẽ chuyển {0} mục.";
    DestinationFolder => "Destination folder", "Thư mục đích";
    FilesMoved => "Moved {0} file(s) to {1}", "Đã chuyển {0} file vào {1}";
    RenameFile => "Rename file", "Đổi tên file";
    Name => "Name", "Tên";
    FileName => "File name", "Tên file";
    PastedText => "Text", "Nội dung";
    DeleteFiles => "Delete files", "Xoá file";
    ConfirmDeleteFiles => "Move {0} file(s) to the Trash?", "Chuyển {0} file vào Thùng rác?";
    MoveToTrash => "Move to Trash", "Chuyển vào Thùng rác";
    DeleteForGood => "Delete permanently", "Xoá vĩnh viễn";
    ConfirmDeleteForGood => "The Trash is not available here. Delete {0} item(s) permanently? This cannot be undone.", "Không có Thùng rác ở đây. Xoá vĩnh viễn {0} mục? Không hoàn tác được.";
    DeleteFolder => "Delete folder", "Xoá thư mục";
    ConfirmDeleteFolder => "Move the folder {0} and everything in it to the Trash?", "Chuyển thư mục {0} và mọi thứ bên trong vào Thùng rác?";
    FilesDeleted => "Deleted {0} item(s)", "Đã xoá {0} mục";
    FilesTrashed => "Moved {0} item(s) to the Trash", "Đã chuyển {0} mục vào Thùng rác";
    FolderCreated => "Created folder {0}", "Đã tạo thư mục {0}";
    FolderDeleted => "Deleted folder {0}", "Đã xoá thư mục {0}";
    FolderTrashed => "Moved folder {0} to the Trash", "Đã chuyển thư mục {0} vào Thùng rác";
    FilesUploaded => "Uploaded {0} file(s)", "Đã tải lên {0} file";
    UploadFailed => "Upload failed: {0}", "Tải lên không thành công: {0}";
    NSelected => "{0} selected", "Đã chọn {0}";
    ShowMore => "Show {0} more", "Hiện thêm {0}";
    DropFilesTitle => "Drop files here", "Thả file vào đây";
    DropFilesHint => "Images, documents, references: the agent uses them as context.", "Ảnh, tài liệu, tham chiếu: agent dùng làm ngữ cảnh.";
    UntitledDocument => "Untitled document", "Tài liệu chưa đặt tên";
    UntitledPage => "Untitled page", "Trang chưa đặt tên";
    GroupPages => "Pages", "Trang";
    GroupDocuments => "Documents", "Tài liệu";
    GroupImages => "Images", "Ảnh";
    GroupSketches => "Sketches", "Sketch";
    GroupStylesheets => "Stylesheets", "Stylesheet";
    GroupScripts => "Scripts", "Script";
    GroupMedia => "Video and audio", "Video và âm thanh";
    GroupOther => "Other", "Khác";
    DocGoalHeading => "Goal", "Mục tiêu";
    DocGoalBody => "Describe what the agent should make, change or decide from this document.", "Mô tả agent cần tạo, sửa hay quyết định gì từ tài liệu này.";
    DocUseHeading => "How to use this document", "Cách dùng tài liệu này";
    DocUseMarkdown => "Write in Markdown: headings, lists, tables, checklists, links, quotes, code and images.", "Viết bằng Markdown: tiêu đề, danh sách, bảng, checklist, link, trích dẫn, code và ảnh.";
    DocUseAgent => "The agent can read and edit this file and uses it as project context.", "Agent đọc, sửa được file này và dùng làm ngữ cảnh của project.";
    DocUseMention => "Paste or drop images into the editor: they are uploaded and linked at the cursor.", "Dán hoặc thả ảnh vào trình soạn: ảnh được tải lên và chèn link tại con trỏ.";
    DocNextHeading => "Next step", "Bước tiếp theo";
    DocNextBody => "Edit this document, then ask the agent to build, revise or plan from it.", "Sửa tài liệu này rồi nhờ agent dựng, chỉnh hay lập kế hoạch từ nó.";
    MdViewMode => "Markdown view", "Chế độ xem Markdown";
    MdEditor => "Editor", "Soạn";
    MdSplit => "Split", "Chia đôi";
    MdPreview => "Preview", "Xem trước";
    MdPlaceholder => "Notes, requirements or instructions for this document…", "Ghi chú, yêu cầu hay hướng dẫn cho tài liệu này…";
    MdAutoSaveOn => "Auto-save on", "Đang bật tự lưu";
    MdAutoSaved => "Auto-saved at {0}", "Đã tự lưu lúc {0}";
    MdSaveFailed => "Save failed: {0}", "Lưu không thành công: {0}";
    MdReadFailed => "Could not read this document. Nothing was saved over it.", "Không đọc được tài liệu này. Chưa có gì bị ghi đè.";
    Saving => "Saving…", "Đang lưu…";
    PreviewUnavailable => "No preview for this file", "File này không xem trước được";
    PreviewUnavailableHint => "Download it or open it in a new tab to look inside.", "Tải xuống hoặc mở trong tab mới để xem.";
    KindPdf => "PDF", "PDF";
    KindVideo => "Video", "Video";
    KindAudio => "Audio", "Âm thanh";
    KindWordDoc => "Document", "Tài liệu";
    KindSlidesDoc => "Presentation", "Bài trình chiếu";
    KindSheet => "Spreadsheet", "Bảng tính";
    KindBinary => "File", "File";
    DrawText => "Text", "Chữ";
    DrawTextPlaceholder => "Type, then Enter", "Gõ chữ rồi Enter";
    Undo => "Undo", "Hoàn tác";
    Redo => "Redo", "Làm lại";
    SketchToChat => "Send to chat", "Gửi vào chat";
    SketchAttached => "{0} goes with the next message", "{0} sẽ gửi kèm tin nhắn sau";
    SketchReadFailed => "Could not read this sketch. Nothing was saved over it.", "Không đọc được sketch này. Chưa có gì bị ghi đè.";
    Screenshot => "Screenshot", "Chụp màn hình";
    ScreenshotCopy => "Copy to clipboard", "Chép vào clipboard";
    ScreenshotToChat => "Send to chat", "Gửi vào chat";
    ScreenshotSave => "Save as PNG", "Lưu thành PNG";
    ScreenshotCopied => "Screenshot copied", "Đã chép ảnh chụp";
    ScreenshotCopyFailed => "Could not copy the screenshot: {0}", "Không chép được ảnh chụp: {0}";
    ScreenshotAttached => "Screenshot goes with the next message", "Ảnh chụp sẽ gửi kèm tin nhắn sau";
    ScreenshotFailed => "The preview did not answer the screenshot request. Reload the preview and try again.", "Preview không phản hồi lệnh chụp. Tải lại preview rồi thử lại.";
    FocusWorkspace => "Focus workspace (hide chat)", "Tập trung vùng làm việc (ẩn chat)";
    ShowChat => "Show chat", "Hiện chat";
    PresentOptions => "More ways to present", "Cách trình chiếu khác";
    PresentInTab => "In this tab", "Trong tab này";
    PresentFullscreen => "Fullscreen", "Toàn màn hình";
    PresentNewTab => "New tab", "Tab mới";
    PresenterView => "Presenter view", "Màn hình người trình bày";
    PresenterTitle => "Presenter: {0}", "Người trình bày: {0}";
    PresenterReset => "Reset", "Đặt lại";
    Elapsed => "Elapsed time", "Thời gian đã trình bày";
    CurrentSlide => "Current slide", "Slide hiện tại";
    EndOfDeck => "End of the deck", "Hết deck";
    EditNotes => "Edit", "Sửa";
    SaveNotes => "Save notes", "Lưu ghi chú";
    NotesSaveFailed => "Could not save the notes: {0}", "Không lưu được ghi chú: {0}";
    ExportJpeg => "JPEG image", "Ảnh JPEG";
    ExportWebp => "WebP image", "Ảnh WebP";
    ExportMp4 => "MP4 video", "Video MP4";
    ExportPowerPoint => "PowerPoint", "PowerPoint";
    ExportPptxSlides => "Slides as images", "Slide dạng ảnh";
    ExportPptxEditableShort => "Editable text", "Chữ chỉnh sửa được";
    FileSection => "This file", "File này";
    SaveTemplateBody => "The page, bundled into one file, joins the templates on Home.", "Trang này, gói thành một file, sẽ có trong danh sách template ở Trang chủ.";
    TemplateDescription => "Description", "Mô tả";
    TemplateDescriptionHint => "What makes this template useful (optional)", "Template này hợp cho việc gì (không bắt buộc)";
    TemplateSaved => "Saved as the template {0}", "Đã lưu thành template {0}";
    HandoffChoose => "Hand off with options…", "Bàn giao có tuỳ chọn…";
    HandoffBody => "Pick the stack and where the work continues; the prompt is copied.", "Chọn stack và nơi làm tiếp; prompt sẽ được chép.";
    HandoffFramework => "Build with", "Dựng bằng";
    HandoffExistingStack => "The codebase's own stack", "Stack sẵn có của codebase";
    HandoffTarget => "Continue in", "Làm tiếp trong";
    HandoffPrompt => "Prompt", "Prompt";
    HandoffCopyOpenTerminal => "Copy prompt, open terminal", "Chép prompt, mở terminal";
    HandoffCopyOpenEditor => "Copy prompt, open {0}", "Chép prompt, mở {0}";
    HandoffCliReady => "Prompt copied: start {0} in the new terminal and paste it", "Đã chép prompt: chạy {0} trong terminal mới rồi dán vào";
    HandoffEditorOpened => "Prompt copied; opening {0}", "Đã chép prompt, đang mở {0}";
    ShortcutToggleSidebar => "Collapse or expand the sidebar (outside the Studio)", "Thu gọn/mở sidebar (ngoài Studio)";
    ShortcutPrevTab => "Previous tab", "Tab trước";
    ShortcutTabArrows => "Previous or next tab", "Tab trước hoặc sau";
    ShortcutContinueCli => "Continue in CLI (copy the hand-off prompt)", "Làm tiếp trong CLI (chép prompt bàn giao)";
    ShortcutSendComment => "Send the comment", "Gửi bình luận";
    ShortcutUndoDraw => "Undo, redo a drawing", "Hoàn tác, làm lại nét vẽ";
    ShortcutDeckReset => "Back to the first slide (and reset the presenter timer)", "Về slide đầu (đặt lại đồng hồ người trình bày)";
    ProjectActions => "Project actions", "Thao tác với project";
    DsFromProject => "Create design system from this project", "Tạo design system từ project này";
    DuplicateProject => "Duplicate project", "Nhân bản project";
    Duplicating => "Duplicating…", "Đang nhân bản…";
    DsFromProjectRunning => "Creating the {0} design system…", "Đang tạo design system {0}…";
    DsFromProjectHint => "The agent reads this project's pages and styles. This takes a minute or two.", "Agent đọc các trang và style của project. Mất khoảng 1–2 phút.";
    DsFromProjectFailed => "Could not create the design system", "Không tạo được design system";
    DsReadyTitle => "{0} design system is ready", "Design system {0} đã sẵn sàng";
    DsReadyHint => "Automatic extraction can miss details: check it before using it widely. It is in the design system picker on Home.", "Trích tự động có thể sót chi tiết: xem lại trước khi dùng rộng. Design system có trong bộ chọn ở Trang chủ.";
    DsUseHere => "Use for this project", "Dùng cho project này";
    DsInUse => "This project now uses the new design system", "Project này đã dùng design system mới";
    Dismiss => "Dismiss", "Bỏ qua";
    SheetN => "Sheet {0}", "Trang tính {0}";
    OfficeNoText => "This file has no text to show.", "File này không có chữ để hiện.";
    ExportPptxEditable => "PowerPoint, editable (PPTX)", "PowerPoint chỉnh sửa được (PPTX)";
    Finalize => "Finalize design package (DESIGN.md)", "Chốt gói thiết kế (DESIGN.md)";
    Refinalize => "Re-finalize DESIGN.md", "Chốt lại DESIGN.md";
    RefinalizeStale => "Re-finalize DESIGN.md (older than the pages)", "Chốt lại DESIGN.md (cũ hơn các trang)";
    FinalizePrompt => "Finalize the design package: write DESIGN.md at the project root for a coding agent who will build this design. Cover the screens and their purpose, layout and grid, colors and type (exact values), spacing, components and their states, motion, copy and voice, and the assets used. Base it on the current pages and this conversation; keep it accurate and concise.", "Chốt gói thiết kế: viết DESIGN.md ở gốc project cho coding agent sẽ dựng thiết kế này. Gồm các màn hình và mục đích, bố cục và lưới, màu và chữ (giá trị chính xác), khoảng cách, component và các trạng thái, chuyển động, câu chữ và giọng văn, asset đang dùng. Dựa trên các trang hiện có và cuộc trò chuyện này; chính xác và ngắn gọn.";
    ContinueInCliCopied => "Prompt copied: paste it into a coding agent in the terminal", "Đã chép prompt: dán vào coding agent trong terminal";
    ToggleFilesPanel => "Show or hide files", "Hiện/ẩn danh sách file";
    NoFilesYetHint => "Files the agent writes show up here.", "File agent ghi ra sẽ hiện ở đây.";
    ViewAs => "View as", "Xem dạng";
    Code => "Code", "Code";
    TogglePreviewCode => "Switch preview and code", "Chuyển preview và code";
    CodeCut => "Showing the first {0} of {1} lines.", "Đang hiện {0} trên {1} dòng đầu.";
    CodeLines => "Showing lines {0}–{1} of {2}.", "Đang hiện dòng {0}–{1} trên {2} dòng.";
    Device => "Device", "Thiết bị";
    Zoom => "Zoom", "Thu phóng";
    ZoomIn => "Zoom in", "Phóng to";
    ZoomLargest => "Largest zoom", "Đã phóng to nhất";
    ZoomOut => "Zoom out", "Thu nhỏ";
    ZoomReset => "Reset zoom to 100%", "Về 100%";
    Annotate => "Annotate and inspect", "Chú thích và soi phần tử";
    PreviewWaitingTitle => "The agent is working", "Agent đang làm";
    PreviewWaiting => "The page shows here as soon as the first HTML file is written.", "Trang sẽ hiện ở đây ngay khi file HTML đầu tiên được ghi.";
    PreviewStep1 => "Describe what you want in the chat on the left.", "Mô tả thứ cần làm ở khung chat bên trái.";
    PreviewStep2 => "The agent writes the files; this preview reloads by itself.", "Agent ghi file; preview tự tải lại.";
    PreviewStep3 => "Comment on the page to ask for changes, then export.", "Bình luận lên trang để yêu cầu sửa, rồi xuất file.";

    // Run status and next steps
    ProjectLoadFailed => "This project could not be opened.", "Không mở được project này.";
    ProjectGone => "This project was deleted or the link is wrong.", "Project này đã bị xoá hoặc link bị sai.";
    RunStarting => "Starting the agent…", "Đang khởi động agent…";
    RunWorking => "Working", "Đang chạy";
    RunStep => "Step {0} of {1}", "Bước {0}/{1}";
    ProcessWorkedFor => "Worked for {0}", "Đã chạy {0}";
    ProcessWorked => "Worked", "Đã chạy xong";
    ProcessSteps => "{0} steps", "{0} bước";
    ProcessOneStep => "1 step", "1 bước";
    ActWaiting => "Waiting for the agent", "Đang chờ agent";
    ActThinking => "Thinking", "Đang suy nghĩ";
    ActReplying => "Writing the reply", "Đang viết câu trả lời";
    ActCompacting => "Compacting the conversation", "Đang thu gọn cuộc trò chuyện";
    ActWriting => "Writing {0}", "Đang viết {0}";
    ActEditing => "Editing {0}", "Đang sửa {0}";
    ActWritingSize => "Writing {0} · {1}", "Đang viết {0} · {1}";
    ActEditingSize => "Editing {0} · {1}", "Đang sửa {0} · {1}";
    ActReading => "Reading {0}", "Đang đọc {0}";
    ActCommand => "Running a command", "Đang chạy lệnh";
    ActTool => "Using {0}", "Đang dùng {0}";
    ActLastFile => "last: {0}", "gần nhất: {0}";
    RunDone => "Done", "Xong";
    RunFileWritten => "1 file written", "Đã ghi 1 file";
    RunFilesWritten => "{0} files written", "Đã ghi {0} file";
    UndoTurn => "Undo this turn", "Hoàn tác lượt này";
    RedoTurn => "Redo this turn", "Làm lại lượt này";
    UndoTurnBody => "These files go back to how they were before this turn. Files it added go to the Trash.", "Các file này trở về như trước lượt. File lượt này tạo ra sẽ vào Thùng rác.";
    RedoTurnBody => "These files go back to how this turn left them.", "Các file này trở về như khi lượt vừa xong.";
    TurnAdded => "Added", "Đã thêm";
    TurnModified => "Modified", "Đã sửa";
    TurnDeleted => "Deleted", "Đã xoá";
    TurnUndone => "Turn undone", "Đã hoàn tác lượt";
    TurnRedone => "Turn redone", "Đã làm lại lượt";
    TurnFilesLeft => "Left as they are:", "Giữ nguyên:";
    SkipChangedSince => "changed after this turn", "đã đổi sau lượt này";
    SkipWrittenByApp => "changed in Contour during this turn", "đã sửa trong Contour khi lượt chạy";
    SkipFailed => "could not be restored", "không khôi phục được";
    SkipTooLarge => "cannot undo this file (over 25 MB)", "không hoàn tác được file này (quá 25 MB)";
    UndoTurnFailed => "Could not undo the turn: {0}", "Không hoàn tác được lượt: {0}";
    RedoTurnFailed => "Could not redo the turn: {0}", "Không làm lại được lượt: {0}";
    ErrTurnRunning => "A turn is running in this project. Try again when it ends.", "Dự án đang có lượt chạy. Thử lại khi lượt đó xong.";
    ErrTurnOverlapped => "Another turn ran at the same time, so this one cannot be undone alone.", "Có lượt khác chạy cùng lúc nên không hoàn tác riêng lượt này được.";
    ErrTurnNotUndoable => "This turn can no longer be undone.", "Lượt này không còn hoàn tác được.";
    ErrTurnNotRedoable => "This turn can no longer be redone.", "Lượt này không còn làm lại được.";
    ErrTurnChangedSince => "These files changed after this turn, so nothing was put back.", "Các file đã đổi sau lượt này nên không có gì được đưa về.";
    CompareTurn => "Compare", "So sánh";
    CompareTurnTitle => "Compare before and after this turn", "So sánh trước và sau lượt này";
    TurnBefore => "Before", "Trước";
    TurnAfter => "After", "Sau";
    KeepThisOne => "Keep this one", "Giữ bản này";
    TurnPage => "Page", "Trang";
    TurnNoPage => "This turn changed no page. Its files are listed below.", "Lượt này không đổi trang nào. Các file của lượt ở bên dưới.";
    TurnPageAdded => "This page did not exist before this turn.", "Trang này chưa có trước lượt này.";
    TurnPageDeleted => "This turn deleted this page.", "Lượt này đã xoá trang này.";
    SideUnavailable => "This version is not available.", "Không xem được bản này.";
    ChangedSinceTurn => "Changed since this turn", "Đã đổi sau lượt này";
    WaitForAgent => "Wait for the agent to finish.", "Chờ agent chạy xong.";
    KeepLeaveTitle => "These files changed after this turn. They stay as they are:", "Các file này đã đổi sau lượt. Chúng được giữ nguyên:";
    KeepLeaveFiles => "Keep, leave these files", "Giữ, để nguyên các file này";
    TurnFilesChanged => "Files this turn changed", "File lượt này đã đổi";
    ShowSide => "Show version", "Hiện bản";
    PointBeforeThis => "Before this turn", "Trước lượt này";
    PointAfterThis => "After this turn", "Sau lượt này";
    PointBeforeTurn => "Before turn {0}", "Trước lượt {0}";
    PointAfterTurn => "After turn {0}", "Sau lượt {0}";
    PointBeforeOther => "Before a turn of another chat ({0})", "Trước một lượt ở cuộc chat khác ({0})";
    PointAfterOther => "After a turn of another chat ({0})", "Sau một lượt ở cuộc chat khác ({0})";
    PointRunning => "Not saved yet: this turn is still running.", "Chưa lưu: lượt này vẫn đang chạy.";
    PointSlow => "Not saved: reading the project took longer than 5 s.", "Không lưu: đọc dự án mất hơn 5 giây.";
    PointTooLarge => "Not saved: the project is over 512 MB.", "Không lưu: dự án lớn hơn 512 MB.";
    PointTooMany => "Not saved: the project has over 20,000 files.", "Không lưu: dự án có hơn 20.000 file.";
    PointInterrupted => "Not saved: Contour stopped during this turn.", "Không lưu: Contour dừng khi lượt này chạy.";
    PointError => "Not saved: an error.", "Không lưu: có lỗi.";
    PointNoManifest => "Saved by an older Contour: only this turn's own changes.", "Lưu bởi Contour bản cũ: chỉ có thay đổi của chính lượt này.";
    PointGone => "Not available: Contour no longer has this version.", "Không xem được: Contour không còn giữ bản này.";
    PointOverlapped => "Another turn ran at the same time. This is the project when this turn ended.", "Có lượt khác chạy cùng lúc. Đây là dự án lúc lượt này xong.";
    PointsKept => "Contour keeps the last 20 turns.", "Contour giữ 20 lượt gần nhất.";
    PointKeptLeft => "Kept this version as a new turn.", "Đã giữ bản này thành lượt mới.";
    KeepPointFailed => "Could not keep this version: {0}", "Không giữ được bản này: {0}";
    ErrKeepUnreadable => "Contour could not read the whole project.", "Contour không đọc được toàn bộ dự án.";
    ErrKeepAllLeft => "All the files it would change are left as they are.", "Mọi file cần đổi đều được giữ nguyên.";
    ErrKeepNotPossible => "This version can no longer be kept.", "Không còn giữ được bản này.";
    PointsFiles => "Files that differ", "File khác nhau";
    PointsNoPage => "No page differs between these versions. The files are listed below.", "Hai bản này không khác nhau ở trang nào. Các file ở bên dưới.";
    KeptAfterTurn => "Kept the project as it was after turn {0}", "Đã giữ dự án như sau lượt {0}";
    KeptBeforeTurn => "Kept the project as it was before turn {0}", "Đã giữ dự án như trước lượt {0}";
    KeptAfterOther => "Kept the project as it was after a turn of another chat", "Đã giữ dự án như sau một lượt ở cuộc chat khác";
    KeptBeforeOther => "Kept the project as it was before a turn of another chat", "Đã giữ dự án như trước một lượt ở cuộc chat khác";
    KeptCounts => "Files written: {0}. Left as they were: {1}.", "Đã ghi {0} file. Để nguyên {1} file.";
    TurnNumber => "Turn {0}", "Lượt {0}";
    MarkTurn => "Pick this turn to compare", "Chọn lượt này để so sánh";
    CompareMarked => "Compare turn {0} with turn {1}", "So sánh Lượt {0} với Lượt {1}";
    ClearMarks => "Clear", "Bỏ chọn";
    RunFailed => "Failed", "Lỗi";
    RunFailedHint => "See the message above, then retry or check the agent in Settings.", "Xem thông báo ở trên, rồi thử lại hoặc kiểm tra agent trong Cài đặt.";
    RunOutputLimit => "The answer was cut at the model's output limit, so no file was written. Ask for a shorter page, or choose a model with a higher limit.", "Câu trả lời bị cắt vì chạm giới hạn output của model nên không có file nào được ghi. Yêu cầu trang ngắn hơn, hoặc chọn model có giới hạn cao hơn.";
    RunReplyCut => "The provider ended the answer before it was complete, so no file was written.", "Provider ngắt câu trả lời khi chưa xong nên không có file nào được ghi.";
    RunEmptyReply => "The model sent an empty answer, so no file was written. Retry, or choose another model.", "Model trả lời rỗng nên không có file nào được ghi. Bấm Thử lại, hoặc chọn model khác.";
    RunReplyRefused => "The provider refused the request, so no file was written. Change the request, or choose another model.", "Provider từ chối yêu cầu nên không có file nào được ghi. Sửa yêu cầu, hoặc chọn model khác.";
    RunProviderUnreachable => "Contour cannot reach the provider. Check the network, and the address in Settings.", "Contour không kết nối được với provider. Kiểm tra mạng và địa chỉ trong Cài đặt.";
    RunProviderLost => "The connection to the provider stopped before the answer was complete, so no file was written. Check the network, then retry.", "Mất kết nối với provider khi câu trả lời chưa xong nên không có file nào được ghi. Kiểm tra mạng rồi bấm Thử lại.";
    RunProviderKey => "The provider rejected the API key. Check the key in Settings.", "Provider từ chối API key. Kiểm tra key trong Cài đặt.";
    RunProviderDenied => "The provider does not let this API key do this. Choose another model, or check what the key may use.", "Provider không cho API key này dùng tính năng vừa gọi. Chọn model khác, hoặc kiểm tra quyền của key.";
    RunProviderCredit => "The account of this API key has no credit left. Add credit with the provider, or choose another provider in Settings.", "Tài khoản của API key này đã hết tiền. Nạp thêm với provider, hoặc chọn provider khác trong Cài đặt.";
    RunProviderLimit => "The provider takes no more requests from this API key now. Wait a few minutes and retry, or check your quota with the provider.", "Provider tạm thời không nhận thêm yêu cầu từ API key này. Chờ vài phút rồi bấm Thử lại, hoặc kiểm tra hạn mức với provider.";
    RunProviderDown => "The provider has an error on its side. Retry in a few minutes, or choose another model.", "Provider đang gặp lỗi. Bấm Thử lại sau vài phút, hoặc chọn model khác.";
    RunProviderRequest => "The provider did not accept the request. Check the model and the address in Settings.", "Provider không chấp nhận yêu cầu. Kiểm tra model và địa chỉ trong Cài đặt.";
    RunProviderNoAddress => "Azure OpenAI needs the address of your resource. Enter it in Settings.", "Azure OpenAI cần địa chỉ resource của bạn. Nhập địa chỉ trong Cài đặt.";
    RunProviderNoKey => "No API key is saved. Add one in Settings.", "Chưa lưu API key nào. Thêm key trong Cài đặt.";
    RunProviderSilent => "The provider sent nothing for {0} seconds, so Contour stopped the request. Retry, or choose another model.", "Provider không gửi gì trong {0} giây nên Contour đã dừng yêu cầu. Bấm Thử lại, hoặc chọn model khác.";
    RunErrorDetail => "Details: {0}", "Chi tiết: {0}";
    RunPageTooLarge => "{0} is too large to send to the model, so Contour did not replace it. Split the page, or use a coding agent for it. If you asked for a new page, give it another name with its extension, such as contact.html.", "{0} quá lớn để gửi cho model nên Contour không thay trang này. Tách nhỏ trang, hoặc dùng coding agent. Nếu muốn tạo trang mới, đặt tên khác có đuôi file cho trang đó, ví dụ contact.html.";
    RunPagesTooLarge => "{0} did not fit in the request beside the other pages, so Contour kept it. Ask for one page at a time, and name {0} in your message. If you asked for a new page, give it another name with its extension, such as contact.html.", "Không đủ chỗ gửi {0} cùng các trang khác nên Contour giữ nguyên trang này. Yêu cầu từng trang một và nêu tên {0} trong tin nhắn. Nếu muốn tạo trang mới, đặt tên khác có đuôi file cho trang đó, ví dụ contact.html.";
    RunPageNameShared => "Several pages are called {0}: {1}. The answer did not say which one it is, so Contour changed none. Name one by its path, or give a new page another name.", "Có nhiều trang tên {0}: {1}. Câu trả lời không nói rõ là trang nào nên Contour không thay trang nào. Nêu đường dẫn của một trang, hoặc đặt tên khác cho trang mới.";
    RunPageNameTaken => "The answer is called {0}, which can be a new version of {1} or a new page, so Contour saved nothing. Retry, or give a new page another name.", "Câu trả lời có tên {0}. Đó có thể là bản mới của {1} hoặc một trang mới, nên Contour không lưu gì. Bấm Thử lại, hoặc đặt tên khác cho trang mới.";
    RunPageHoldsTag => "{0} contains the text <artifact or </artifact, which marks files in an answer, so Contour cannot replace it safely. Use a coding agent for it. If you asked for a new page, give it another name with its extension, such as contact.html.", "{0} có chứa chữ <artifact hoặc </artifact, là dấu đánh dấu file trong câu trả lời, nên Contour không thể thay trang này an toàn. Dùng coding agent để sửa. Nếu muốn tạo trang mới, đặt tên khác có đuôi file cho trang đó, ví dụ contact.html.";
    RunPageUnreadable => "Contour cannot read {0} to send it to the model, so it did not replace the page.", "Contour không đọc được {0} để gửi cho model nên không thay trang này.";
    RunPageChanged => "{0} changed while the model answered, so Contour kept your version. Retry to send the model the new one.", "{0} đã thay đổi trong lúc model trả lời nên Contour giữ bản của bạn. Bấm Thử lại để gửi bản mới cho model.";
    RunPageNotSent => "The answer would replace {0}, which the model did not see, so Contour kept it. Name {0} in your message and send it again. If you asked for a new page, give it another name with its extension, such as contact.html.", "Câu trả lời sẽ thay {0}, trang mà model chưa được xem, nên Contour giữ nguyên trang. Nêu tên {0} trong tin nhắn rồi gửi lại. Nếu muốn tạo trang mới, đặt tên khác có đuôi file cho trang đó, ví dụ contact.html.";
    FilesNotText => "Not sent to the model: {0}. Contour sends only UTF-8 text to an API-key model.", "Chưa gửi cho model: {0}. Contour chỉ gửi file chữ UTF-8 cho model dùng API key.";
    FilesTooLarge => "Not sent to the model: {0}. A file can have 200 kB at most.", "Chưa gửi cho model: {0}. Mỗi file tối đa 200 kB.";
    FilesNoRoom => "Not sent to the model: {0}. No room was left beside the other files. Name the page to change, and name or attach fewer files.", "Chưa gửi cho model: {0}. Request không còn chỗ bên cạnh các file khác. Nêu tên trang cần sửa, và nêu tên hoặc đính kèm ít file hơn.";
    FilesNotReadable => "Not sent to the model: {0}. Contour found no file there that it can read.", "Chưa gửi cho model: {0}. Contour không thấy file nào đọc được ở đó.";
    FilesHoldTag => "Not sent to the model: {0}. It contains the text <artifact or </artifact, which marks files in an answer. To change it, use a coding agent.", "Chưa gửi cho model: {0}. File có chứa chữ <artifact hoặc </artifact, là dấu đánh dấu file trong câu trả lời. Dùng coding agent để sửa file này.";
    ArtifactInAnswer => "Code in the answer: {0}", "Mã trong câu trả lời: {0}";
    ArtifactNotSaved => "Not saved: {0}", "Chưa lưu: {0}";
    RunAppClosedHint => "Lost the connection to Contour, so this turn was cut off. Retry once it is back.", "Mất kết nối với Contour nên lượt này bị ngắt. Bấm Thử lại khi đã kết nối lại.";
    RunQuitHint => "Contour was quit while this turn ran, so it stopped here. Files it already wrote are kept.", "Contour đã thoát khi lượt này đang chạy nên lượt dừng tại đây. Các file đã ghi vẫn được giữ.";
    NextSteps => "Next", "Tiếp theo";
    NextOpen => "View {0}", "Xem {0}";
    NextComment => "Comment on the page", "Bình luận lên trang";
    NextMobile => "Mobile version", "Bản mobile";
    NextVariations => "Try variations", "Thử phương án khác";
    NextFixOne => "Fix 1 issue: {0}", "Sửa 1 lỗi: {0}";
    NextFixMany => "Fix {0} issues: {1}", "Sửa {0} lỗi: {1}";
    NextFixOneIn => "Fix 1 issue in {0}: {1}", "Sửa 1 lỗi trong {0}: {1}";
    NextFixManyIn => "Fix {0} issues in {1}: {2}", "Sửa {0} lỗi trong {1}: {2}";
    LintRulePurpleGradient => "purple gradient", "gradient tím";
    LintRuleTrustGradient => "blue-cyan gradient", "gradient xanh dương–cyan";
    LintRuleAiDefaultIndigo => "default indigo", "màu indigo mặc định";
    LintRuleEmojiIcon => "emoji icon", "icon emoji";
    LintRuleLeftAccentCard => "left accent card", "card viền nhấn bên trái";
    LintRuleSansDisplay => "sans-serif headline", "tiêu đề sans-serif";
    LintRuleInventedMetric => "invented metric", "số liệu bịa";
    LintRuleFillerCopy => "filler copy", "chữ độn";
    LintRuleScrollIntoView => "scrollIntoView", "scrollIntoView";
    LintRuleAllCapsNoTracking => "all caps without tracking", "chữ in hoa không giãn chữ";
    LintRuleExternalImage => "external image", "ảnh từ bên ngoài";
    LintRuleRawHex => "raw hex colour", "mã màu hex rời";
    LintRuleAccentOveruse => "accent overuse", "lạm dụng màu nhấn";
    LintRuleSlideThemeMissing => "slide theme missing", "thiếu theme cho slide";
    LintRuleSlideRhythm => "slide rhythm", "nhịp slide";
    NextRetry => "Retry", "Thử lại";
    NextSettings => "Open Settings", "Mở Cài đặt";
    AgentOutput => "Agent output", "Output của agent";
    AgentOutputEmpty => "The agent wrote nothing else before it stopped.", "Agent không ghi thêm gì trước khi dừng.";
    AgentOutputFailed => "Couldn't load the agent output.", "Không tải được output của agent.";
    FollowupMobile => "Make it work well on a 390px phone screen.", "Chỉnh cho hiển thị tốt trên màn hình điện thoại 390px.";
    FollowupVariations => "Show me 3 different directions for this design.", "Đề xuất 3 hướng thiết kế khác nhau cho trang này.";
    StarterLanding => "A landing page for a tea shop", "Landing page cho một tiệm trà";
    StarterDashboard => "A sales dashboard with charts", "Dashboard doanh số có biểu đồ";
    StarterDeck => "A 6-slide pitch deck", "Pitch deck 6 slide";

    // Command palette and shortcuts
    CommandPalette => "Command palette", "Bảng lệnh";
    PaletteTrigger => "Search or run a command", "Tìm hoặc chạy lệnh";
    PalettePlaceholder => "Type a command, a page, a project or a file…", "Gõ tên lệnh, trang, project hoặc file…";
    PaletteEmpty => "Nothing matches \"{0}\".", "Không có gì khớp với \"{0}\".";
    PaletteResults => "Matching commands", "Lệnh khớp";
    PaletteActions => "Command", "Lệnh";
    PaletteStudio => "Studio", "Studio";
    PaletteMove => "move", "chọn";
    PaletteRun => "run", "chạy";
    ThemeLightCommand => "Theme: light", "Giao diện: sáng";
    ThemeDarkCommand => "Theme: dark", "Giao diện: tối";
    ThemeSystemCommand => "Theme: follow the system", "Giao diện: theo hệ thống";
    KeyboardShortcuts => "Keyboard shortcuts", "Phím tắt";
    ShortcutsGeneral => "Everywhere", "Mọi nơi";
    ShortcutsStudio => "Studio", "Studio";
    ShortcutsChat => "Chat", "Chat";
    ShortcutsDeck => "Slide deck", "Slide deck";
    ShortcutEsc => "Close a dialog, leave a mode", "Đóng hộp thoại, thoát chế độ";
    ShortcutPickTab => "Go to tab 1 to 9", "Sang tab 1 đến 9";
    ShortcutCycleTabs => "Next tab", "Tab kế tiếp";
    ShortcutZoom => "Zoom in, out, 100%", "Phóng to, thu nhỏ, 100%";
    ShortcutNewLine => "New line", "Xuống dòng";
    KeySpace => "Space", "Phím cách";
    ShortcutNextSlide => "Next slide", "Slide sau";
    ShortcutPrevSlide => "Previous slide", "Slide trước";
    ShortcutFirstLast => "First or last slide", "Slide đầu hoặc cuối";
    // Track B3-chat: Home composer, chat composer, transcript actions.
    HomeTitleCreate => "Let’s create {0}", "Cùng tạo {0}";
    HomeTitleNouns => "a prototype,a website clone,a mobile app,a slide deck,an image,a video,an audio clip,a motion graphic", "prototype,bản clone website,app mobile,slide deck,ảnh,video,âm thanh,motion";
    HomeTemplates => "Start from a template", "Bắt đầu từ template";
    AllTemplates => "All templates", "Tất cả template";
    ChipWebClone => "Website clone", "Clone website";
    ChipWireframe => "Wireframe", "Wireframe";
    ChipMobileApp => "Mobile app", "App mobile";
    ChipDocument => "Document", "Tài liệu";
    ChipImage => "Image", "Ảnh";
    ChipVideo => "Video", "Video";
    ChipAudio => "Audio", "Âm thanh";
    ChipMotion => "Motion", "Motion";
    ChipWebGl => "WebGL", "WebGL";
    ChipMore => "More", "Thêm";
    MediaRatio => "Ratio", "Tỉ lệ";
    MediaResolution => "Resolution", "Độ phân giải";
    MediaDuration => "Duration", "Thời lượng";
    MediaAudioKind => "Audio type", "Loại âm thanh";
    SecondsN => "{0}s", "{0} giây";
    WorkingDir => "Working directory", "Thư mục làm việc";
    WorkingDirPick => "Let the agent read a folder", "Cho agent đọc một thư mục";
    WorkingDirReplace => "Change working directory", "Đổi thư mục làm việc";
    WorkingDirRecent => "Recent folders", "Thư mục gần đây";
    WorkingDirClear => "Remove working directory", "Bỏ thư mục làm việc";
    WorkingDirHint => "Let the agent read this folder. Its files are not copied into the project.", "Cho agent đọc thư mục này. File không bị chép vào project.";
    WorkingDirUse => "Use folder", "Dùng thư mục";
    AddContext => "Add context", "Thêm ngữ cảnh";
    AttachFiles => "Attach files", "Đính file";
    Uploading => "Uploading…", "Đang tải lên…";
    RemoveNamed => "Remove {0}", "Bỏ {0}";
    SkillSuggestions => "Suggested skills", "Skill gợi ý";
    UseSkillNamed => "Use skill: {0}", "Dùng skill: {0}";
    DismissNamed => "Dismiss {0}", "Bỏ qua {0}";
    PreviewNamed => "Preview {0}", "Xem {0}";
    FolderNotAttachable => "Folders can't be attached here. Attach the files inside instead.", "Không đính được cả thư mục. Hãy đính các file bên trong.";
    TooManyFiles => "Attach up to {0} files at a time.", "Mỗi lần đính tối đa {0} file.";
    FileTooLarge => "{0} is larger than 200 MB.", "{0} lớn hơn 200 MB.";
    MenuPlugins => "Plugins", "Plugin";
    MenuSkills => "Skills", "Skill";
    MenuMcp => "MCP", "MCP";
    NoPluginsYet => "No installed plugins", "Chưa có plugin";
    NoSkillsYet => "No skills", "Chưa có skill";
    NoMcpYet => "No MCP servers", "Chưa có MCP server";
    AddMcpServer => "Add MCP server", "Thêm MCP server";
    ReferenceProject => "Reference another project", "Tham chiếu project khác";
    ReferenceProjectText => "Use the project “{0}” as a reference. Its files are in `{1}`; read them, do not change them.", "Dùng project “{0}” làm tham chiếu. File của nó nằm ở `{1}`; chỉ đọc, không sửa.";
    LinkLocalCode => "Link a code folder", "Liên kết thư mục code";
    SaveAsSkill => "Save as skill", "Lưu thành skill";
    SaveAsSkillNeedsTurn => "Available once a turn has finished", "Dùng được khi có một lượt chạy xong";
    SaveAsSkillWaitRun => "Available when this turn ends", "Dùng được khi lượt đang chạy xong";
    SkillInstalledNamed => "Installed skill {0}", "Đã cài skill {0}";
    OpenSkill => "Open skill", "Mở skill";
    UseSkillMention => "Use @{0}", "Dùng @{0}";
    TurnSkills => "Skills", "Skill";
    TurnSkillFromProject => "(from project)", "(của project)";
    TurnSkillFromPlugin => "(from plugin)", "(của plugin)";
    TurnSkillNotFound => "@{0} was not found; the agent did not get it", "Không thấy @{0}; agent không nhận được skill này";
    TurnSkillProjectNotFound => "Project skill {0} was not found; the agent did not get it", "Không thấy skill {0} của project; agent không nhận được skill này";
    TurnSkillPluginNotFound => "Plugin skill {0} was not found; the agent did not get it", "Không thấy skill {0} của plugin; agent không nhận được skill này";
    UsageSkillTurnsSince => "Counted since {0}", "Tính từ bản {0}";
    UsageSkillTurns => "Turns with a skill you picked", "Lượt có skill tự chọn";
    UsageSkillTurnsValue => "{0} of {1}", "{0}/{1}";
    LinkedFolders => "Linked folders", "Thư mục đã liên kết";
    Unlink => "Unlink {0}", "Bỏ liên kết {0}";
    MentionEmpty => "Search files, plugins, skills and MCP servers.", "Tìm file, plugin, skill và MCP server.";
    MentionNoResults => "No results for “{0}”.", "Không có kết quả cho “{0}”.";
    MentionFiles => "Design files", "File thiết kế";
    MentionHint => "Up and down to move, Enter to pick, Esc to close", "Lên xuống để chọn, Enter để dùng, Esc để đóng";
    CommandsTitle => "Commands", "Lệnh";
    SlashMcp => "Open the MCP settings", "Mở cài đặt MCP";
    SlashMcpUse => "Use this server's tools", "Dùng tool của server này";
    SlashSearch => "Research a topic and save the notes", "Tìm hiểu một chủ đề và lưu ghi chú";
    SwitchModel => "Switch agent and model", "Đổi agent và model";
    DefaultChoice => "Default", "Mặc định";
    CustomModel => "Custom model", "Model khác";
    NoAgentOnPath => "No coding agent found", "Không tìm thấy agent nào";
    AgentRetired => "{0} is no longer supported. Pick another agent.", "{0} không còn được hỗ trợ. Hãy chọn agent khác.";
    ConversationActions => "Conversation actions", "Thao tác cuộc trò chuyện";
    RenameConversation => "Rename conversation", "Đổi tên cuộc trò chuyện";
    DeleteConversation => "Delete conversation", "Xoá cuộc trò chuyện";
    DeleteConversationConfirm => "Delete “{0}”? This removes its messages.", "Xoá “{0}”? Mọi tin nhắn trong đó sẽ mất.";
    CollapseChat => "Collapse the conversation pane", "Thu gọn khung chat";
    ResizeChat => "Resize chat panel", "Đổi độ rộng khung chat";
    FilesFromTurn => "Files from this turn", "File của lượt này";
    WriteCount => "{0} new", "{0} mới";
    EditCount => "{0} edited", "{0} đã sửa";
    ToolPlan => "Updated plan", "Cập nhật kế hoạch";
    ToolWrote => "Wrote", "Đã ghi";
    ToolEdited => "Edited", "Đã sửa";
    ToolRead => "Read", "Đã đọc";
    ToolRan => "Ran", "Đã chạy";
    ToolSearched => "Searched", "Đã tìm";
    OpenNamed => "Open {0}", "Mở {0}";
    OpenFile => "Open", "Mở";
    DownloadNamed => "Download {0}", "Tải {0}";
    MoreN => "+{0} more", "+{0} file nữa";
    FolderFiles => "{0} ({1} files)", "{0} ({1} file)";
    UnlistedFiles => "+{0} more files not listed", "+{0} file nữa không liệt kê";
    CopyMessage => "Copy", "Sao chép";
    CopiedMessage => "Copied", "Đã chép";
    ContinueRemaining => "Continue remaining tasks", "Làm tiếp phần còn lại";
    TaskNotFinished => "Task not finished yet: {0} item(s) left", "Việc chưa xong: còn {0} mục";
    Reconnect => "Reconnect", "Kết nối lại";
    SearchList => "Search", "Tìm";
    OpWrite => "New", "Mới";
    OpEdit => "Edited", "Đã sửa";
    DesignToolbox => "Design toolbox", "Hộp công cụ thiết kế";
    ToolMatch => "Match next step", "Gợi ý bước tiếp theo";
    ToolMatchPrompt => "Define the taste bar for this design first, then pick the skills, files and tools that fit the next step and do it.", "Xác định chuẩn thẩm mỹ cho bản thiết kế này trước, rồi chọn skill, file và công cụ hợp với bước tiếp theo và làm luôn.";
    ToolIcons => "Find or replace icons", "Tìm hoặc thay icon";
    ToolIconsPrompt => "Find, generate or swap the icons on this page with one consistent style (SVG, Lucide-like line icons).", "Tìm, tạo hoặc thay icon trên trang này theo một phong cách thống nhất (SVG, icon nét kiểu Lucide).";
    ToolMotion => "Add animation", "Thêm chuyển động";
    ToolMotionPrompt => "Add entrance, scroll, state-transition and micro-interaction motion to the current page. Respect prefers-reduced-motion.", "Thêm chuyển động khi xuất hiện, khi cuộn, khi đổi trạng thái và tương tác nhỏ cho trang hiện tại. Tôn trọng prefers-reduced-motion.";
    ToolTaste => "Remove AI feel", "Bỏ cảm giác AI";
    ToolTastePrompt => "Remove the template feel: AI gradients, cheap card stacks, generic icons and vague copy. Keep the content.", "Bỏ cảm giác template: gradient kiểu AI, chồng card rẻ tiền, icon chung chung và chữ mơ hồ. Giữ nguyên nội dung.";
    ToolPolish => "Polish for shipping", "Hoàn thiện để giao";
    ToolPolishPrompt => "Audit visual hierarchy, type, spacing, responsive behaviour and accessibility, then fix what falls short.", "Rà thứ bậc thị giác, chữ, khoảng cách, responsive và khả năng truy cập, rồi sửa chỗ chưa đạt.";
    ToolImages => "Generate images", "Tạo ảnh";
    ToolImagesPrompt => "Generate section images, references or a moodboard for the current page and place them in it.", "Tạo ảnh cho các phần, ảnh tham khảo hoặc moodboard cho trang hiện tại và đặt vào trang.";
    ToolCharts => "Generate charts", "Tạo biểu đồ";
    ToolChartsPrompt => "Add charts or diagrams that explain the data on this page, styled to match it.", "Thêm biểu đồ hoặc sơ đồ giải thích dữ liệu trên trang này, cùng phong cách với trang.";
    Tool3d => "3D scene", "Cảnh 3D";
    Tool3dPrompt => "Add an interactive Three.js scene (particles, depth or a product model) where it strengthens the page.", "Thêm một cảnh Three.js tương tác (hạt, chiều sâu hoặc mô hình sản phẩm) ở chỗ làm trang mạnh hơn.";
    QuoteSelection => "Quote", "Trích dẫn";
    MediaNotes => "Style notes", "Ghi chú phong cách";
    CreatePlugin => "Create plugin", "Tạo plugin";
    CreatePluginPrompt => "Create a plugin for:", "Tạo một plugin cho:";
    FromFolder => "Open a folder as a project", "Mở thư mục thành project";
    StartFrom => "Start", "Bắt đầu";
    ShortcutMention => "Mention a file, plugin, skill or MCP server", "Nhắc tới file, plugin, skill hoặc MCP server";
    ShortcutSlash => "Commands (at the start of a line)", "Lệnh (ở đầu dòng)";
    // Track C1-preview: manual edit, comments tab, code colors, hints.
    RetryWaitsForLink => "Waiting for the connection to Contour", "Đang chờ kết nối lại với Contour";
    WebFontsBlocked => "Web fonts don't load in Contour, so the preview, PDF and PNG use a substitute font; the HTML export loads the original. To make them match, ask the agent to use system fonts.", "Font web không tải được trong Contour nên preview, PDF và PNG dùng font thay thế; file HTML export vẫn tải font gốc. Để các bản giống nhau, nhờ agent chuyển sang font hệ thống.";
    WorkspaceRecovering => "Connection to Contour interrupted. Reconnecting automatically…", "Mất kết nối tới Contour. Đang tự kết nối lại…";
    CommentsTab => "All comments", "Mọi bình luận";
    CommentsFilterOpen => "Open", "Đang mở";
    CommentsFilterResolved => "Resolved", "Đã xong";
    CommentsNone => "No comments on this file yet. Turn on Comment and click an element.", "File này chưa có bình luận. Bấm Thêm bình luận rồi bấm vào một phần tử.";
    CommentsNoneResolved => "No resolved comments on this file.", "File này chưa có bình luận nào đã xong.";
    CommentStatusOpen => "Not sent", "Chưa gửi";
    CommentStatusAttached => "Goes with next message", "Gửi kèm tin sau";
    CommentStatusApplying => "Being applied", "Đang áp dụng";
    CommentStatusResolved => "Resolved", "Đã xong";
    CommentResolve => "Resolve", "Đánh dấu xong";
    CommentReopen => "Reopen", "Mở lại";
    AnchorStale => "Anchor may have moved", "Vị trí có thể đã đổi";
    AnchorLost => "Anchor lost", "Mất vị trí";
    CommentsRefreshFailed => "Could not refresh the comments. The list below may be out of date.", "Không tải lại được bình luận. Danh sách bên dưới có thể đã cũ.";
    CommentsLoadFailed => "Could not load the comments.", "Không tải được bình luận.";
    CommentsNew => "New comments", "Có bình luận mới";
    CommentTargetMissing => "The element of this comment is no longer on the page. The note is kept here.", "Phần tử của bình luận này không còn trên trang. Ghi chú vẫn được giữ ở đây.";
    CommentAttachImage => "Attach image", "Đính ảnh";
    CommentImageFailed => "Could not attach the image: {0}", "Không đính được ảnh: {0}";
    ManualLayers => "Layers", "Layer";
    ManualNoLayers => "No elements to edit on this page yet.", "Trang này chưa có phần tử nào để sửa.";
    ManualHidden => "Hidden", "Ẩn";
    ManualMissing => "This element is no longer on the page.", "Phần tử này không còn trên trang.";
    // An element the page's source does not have (#692), and what asks the AI for it.
    NotByHandText => "This text cannot be edited by hand.", "Chữ này không sửa tay được.";
    NotByHandElement => "This element cannot be edited by hand.", "Phần tử này không sửa tay được.";
    AskTheAi => "Ask the AI", "Nhờ AI sửa";
    AskAiText => "In {0}, change the text “{1}” to:", "Trong {0}, đổi chữ “{1}” thành:";
    AskAiTextTo => "In {0}, change the text “{1}” to “{2}”.", "Trong {0}, đổi chữ “{1}” thành “{2}”.";
    AskAiElement => "In {0}, change this element ({1}):", "Trong {0}, sửa phần tử này ({1}):";
    // Before the request, when others on the page read the same (#707): {0} of {1}, near the text {2}.
    AskAiWhich => "{1} elements on the page read the same. I mean number {0}.", "Trên trang có {1} phần tử giống nhau. Ý tôi là cái thứ {0}.";
    AskAiWhichNear => "{1} elements on the page read the same. I mean number {0}, near “{2}”.", "Trên trang có {1} phần tử giống nhau. Ý tôi là cái thứ {0}, gần “{2}”.";
    // The Edit strip (#696). The kinds of element start with `El`.
    EditHint => "Click a text, a picture or a box on the page.", "Bấm vào chữ, ảnh hoặc khung trên trang.";
    EditTyping => "Typing", "Đang gõ chữ";
    EditDone => "Done", "Xong";
    EditAllProperties => "All properties", "Tất cả thuộc tính";
    EditDiscard => "Discard", "Bỏ hết";
    EditSaveOne => "Save 1 change", "Lưu 1 thay đổi";
    EditSaveMany => "Save {0} changes", "Lưu {0} thay đổi";
    EditSaveShort => "Save {0}", "Lưu {0}";
    EditSaved => "Saved", "Đã lưu";
    EditNotSaved => "Not saved: this part of the page has just changed.", "Chưa lưu được: trang vừa đổi ở đúng chỗ này.";
    EditAiWorks => "The AI is changing the page. Your changes stay here.", "AI đang sửa trang. Các thay đổi vẫn giữ ở đây.";
    EditMixed => "Mixed", "Khác nhau";
    EditThisCard => "This card", "Thẻ này";
    EditAllCards => "All {0}", "Cả {0} thẻ";
    EditOneCard => "One", "Một";
    EditAllShort => "All {0}", "Cả {0}";
    EditAbove => "above", "trên";
    EditBelow => "below", "dưới";
    EditNotChanged => "Not changed", "Chưa đổi";
    EditChangeIt => "Change it", "Vẫn đổi";
    EditKeepsOld => "The page keeps the old value", "Trang đang giữ giá trị cũ";
    EditMobileToo => "Mobile too", "cả Mobile";
    EditMobileTip => "Also changes on Tablet and Mobile", "Cũng đổi trên Tablet và Mobile";
    EditFontHere => "On this page", "Trên trang này";
    EditFontOthers => "Others", "Kiểu khác";
    EditRegular => "Regular", "Thường";
    EditMedium => "Medium", "Vừa";
    EditBold => "Bold", "Đậm";
    EditIn => "in", "trong";
    EditOtherBoxes => "Other boxes around it", "Khung khác bao quanh";
    EditPictures => "Pictures in this project", "Ảnh trong dự án";
    EditOtherPicture => "Other", "Ảnh khác";
    EditDescription => "Description", "Mô tả ảnh";
    EditOpens => "Opens", "Mở tới";
    EditSpaceAbove => "Space above", "Khoảng trên";
    EditSpaceBelow => "Space below", "Khoảng dưới";
    EditColour => "Colour", "Màu";
    EditSize => "Size", "Cỡ";
    EditBefore => "before", "lúc đầu";
    EditBackTo => "Back to how it was", "Trả về lúc đầu";
    EditHardToRead => "Hard to read here", "Khó đọc trên nền này";
    EditHardShort => "Hard to read", "Khó đọc";
    EditNoColour => "None", "Không nền";
    EditBackgroundNow => "The present background", "Nền đang có";
    EditMoreColours => "Other colour", "Màu khác";
    EditColoursHere => "Other colours on this page", "Màu khác trên trang";
    EditNoMoreColours => "No more colours", "Không còn màu nào";
    EditColourCode => "Colour code", "Mã màu";
    EditLeft => "Left", "Trái";
    EditCentre => "Centre", "Giữa";
    EditRight => "Right", "Phải";
    ElHeading => "Heading", "Tiêu đề";
    ElParagraph => "Paragraph", "Đoạn chữ";
    ElText => "Text", "Chữ";
    ElLink => "Link", "Link";
    ElButton => "Button", "Nút";
    ElPicture => "Picture", "Ảnh";
    ElIcon => "Icon", "Icon";
    ElVideo => "Video", "Video";
    ElListItem => "List item", "Dòng";
    ElList => "List", "Danh sách";
    ElCell => "Table cell", "Ô bảng";
    ElRow => "Table row", "Dòng của bảng";
    ElTable => "Table", "Bảng";
    ElCard => "Card", "Thẻ";
    ElSection => "Section", "Phần";
    ElSlide => "Slide", "Trang chiếu";
    ElBox => "Box", "Khung";
    ElElement => "Element", "Phần tử";
    ElNavigation => "Navigation", "Thanh điều hướng";
    ElPageHeader => "Page header", "Đầu trang";
    ElPageFooter => "Page footer", "Chân trang";
    // The 14 style properties by their plain names (#696).
    PropColor => "Text colour", "Màu chữ";
    PropBackground => "Background", "Nền";
    PropOpacity => "Opacity", "Độ mờ";
    PropFont => "Font", "Kiểu chữ";
    PropFontSize => "Text size", "Cỡ chữ";
    PropWeight => "Weight", "Độ đậm";
    PropLineHeight => "Line spacing", "Giãn dòng";
    PropLetterSpacing => "Letter spacing", "Giãn chữ";
    PropAlign => "Align", "Canh lề";
    PropPadding => "Inner space", "Khoảng cách trong";
    PropMargin => "Outer space", "Khoảng cách ngoài";
    PropRadius => "Corners", "Bo góc";
    PropWidth => "Width", "Chiều rộng";
    PropHeight => "Height", "Chiều cao";
    ManualDoubt => "This is not the element you typed for, or its text changed. Nothing is written yet.", "Nháp này gõ cho phần tử khác, hoặc chữ ở đây đã đổi. Chưa ghi gì.";
    ManualDoubtKeep => "Use it here", "Dùng ở đây";
    ManualTabAttributes => "Attributes", "Thuộc tính";
    ManualUploadFailed => "Could not upload the image: {0}", "Không tải được ảnh lên: {0}";
    ManualAttributesJson => "Attributes (JSON)", "Thuộc tính (JSON)";
    ManualSelectedHtml => "Element HTML (as in the source)", "HTML của phần tử (như trong source)";
    ManualInvalidAttributes => "Invalid attributes JSON: {0}", "JSON thuộc tính không hợp lệ: {0}";
    ManualApplyContent => "Content", "Nội dung";
    ManualLeaveTitle => "Leave this page?", "Rời trang này?";
    ManualLeave => "Leave", "Rời trang";
    LeaveDraftsConfirm => "These files have a comment not sent or an edit not applied. Leave and lose them?", "Các file này có bình luận chưa gửi hoặc chỉnh sửa chưa áp dụng. Rời trang và bỏ chúng?";
    QuitAgentsTitle => "Quit Contour?", "Thoát Contour?";
    QuitAgentsOne => "1 agent is still running. Quitting stops it; files it already wrote are kept.", "Còn 1 agent đang chạy. Thoát sẽ dừng agent này; các file đã ghi vẫn được giữ.";
    QuitAgentsMany => "{0} agents are still running. Quitting stops them; files they already wrote are kept.", "Còn {0} agent đang chạy. Thoát sẽ dừng các agent này; các file đã ghi vẫn được giữ.";
    QuitStopAgents => "Quit and stop agents", "Thoát và dừng agent";
    QuitDraftsDrop => "These files have a comment not sent or an edit not applied. They are dropped.", "Các file này có bình luận chưa gửi hoặc chỉnh sửa chưa áp dụng. Chúng sẽ bị bỏ.";
    QuitStopAgentsDrafts => "Quit, stop agents and drop drafts", "Thoát, dừng agent và bỏ nháp";
    RestartAgentsTitle => "Restart Contour?", "Khởi động lại Contour?";
    RestartAgentsOne => "1 agent is still running. Restarting stops it; files it already wrote are kept.", "Còn 1 agent đang chạy. Khởi động lại sẽ dừng agent này; các file đã ghi vẫn được giữ.";
    RestartAgentsMany => "{0} agents are still running. Restarting stops them; files they already wrote are kept.", "Còn {0} agent đang chạy. Khởi động lại sẽ dừng các agent này; các file đã ghi vẫn được giữ.";
    RestartStopAgents => "Restart and stop agents", "Khởi động lại và dừng agent";
    RestartStopAgentsDrafts => "Restart, stop agents and drop drafts", "Khởi động lại, dừng agent và bỏ nháp";
    ManualApplyStyle => "Style", "Kiểu";
    ManualApplyAttributes => "Attributes", "Thuộc tính";
    ManualApplyHtml => "HTML", "HTML";
    ManualDelete => "Delete element", "Xoá phần tử";
    ManualUndo => "Undo", "Hoàn tác";
    ManualRedo => "Redo", "Làm lại";
    ManualHistoryFailed => "Could not undo or redo: {0}", "Không hoàn tác hoặc làm lại được: {0}";
    // ---- end of track C1-preview ----
    // Track C2-chat-home: Settings memory, memory toast, library import,
    // onboarding brand step, Design Jury, media rows, Home, quick menu, help.
    HookProfile => "Use my profile", "Dùng hồ sơ của tôi";
    HookProfileHint => "Inject your work profile into every task.", "Đưa hồ sơ công việc vào mọi tác vụ.";
    HookRewrite => "Rewrite short asks", "Viết lại yêu cầu ngắn";
    HookRewriteHint => "Before: expand a short request into a full task brief.", "Trước: mở rộng yêu cầu ngắn thành brief đầy đủ.";
    HookVerify => "Self-verify output", "Tự kiểm kết quả";
    HookVerifyHint => "After: check the result against your rules, then show a scorecard.", "Sau: đối chiếu kết quả với các quy tắc, rồi hiện bảng điểm.";
    HookLearn => "Learn from chats", "Học từ chat";
    HookLearnHint => "Capture useful facts and preferences from chat messages.", "Ghi lại sự thật và sở thích hữu ích từ tin nhắn chat.";
    MemoryEnable => "Enable memory injection", "Bật đưa bộ nhớ vào prompt";
    MemoryDisabled => "Memory is off.", "Bộ nhớ đang tắt.";
    MemoryDisabledBody => "Existing facts stay on disk but are not added to new chats, and new turns learn nothing.", "Các mục đã có vẫn nằm trên đĩa nhưng không được đưa vào chat mới, và lượt mới không học thêm gì.";
    MemoryHooks => "Memory hooks", "Memory hooks";
    MemoryHooksHint => "Choose which parts of memory run on their own. The switch above turns all of them off.", "Chọn phần nào của bộ nhớ tự chạy. Công tắc phía trên tắt tất cả.";
    MemoryImport => "Import", "Nhập";
    MemoryEditIndex => "Edit MEMORY.md", "Sửa MEMORY.md";
    MemoryImportHint => "Paste or pick a Markdown file (a MEMORY.md, CLAUDE.md or notes). Bullets become facts; headings such as Rules or Profile set their type.", "Dán hoặc chọn file Markdown (MEMORY.md, CLAUDE.md hay ghi chú). Mỗi gạch đầu dòng thành một mục; tiêu đề như Rules hay Profile quyết định loại.";
    MemoryImportPlaceholder => "- Prefers serif headings", "- Thích tiêu đề chữ có chân";
    MemoryImportFile => "Choose file", "Chọn file";
    MemoryImportScan => "Find facts", "Tìm mục";
    MemoryImportNone => "No facts found. Use one bullet per fact.", "Không tìm thấy mục nào. Mỗi mục là một gạch đầu dòng.";
    MemorySuggested => "Suggested memories", "Mục gợi ý";
    MemorySaveSelected => "Save selected", "Lưu mục đã chọn";
    MemoryImported => "Saved {0} memories.", "Đã lưu {0} mục.";
    MemoryImportPartial => "Saved {0}, {1} failed.", "Đã lưu {0}, {1} mục lỗi.";
    MemoryIndexTitle => "MEMORY.md (index)", "MEMORY.md (mục lục)";
    MemoryIndexHint => "Only facts linked here reach the prompt. Delete a line to turn a fact off; the entry stays in the list. Not saved until Save index.", "Chỉ mục có liên kết ở đây mới vào prompt. Xoá một dòng để tắt mục đó; mục vẫn còn trong danh sách. Chỉ lưu khi bấm Lưu mục lục.";
    MemoryIndexUnreadable => "MEMORY.md cannot be read, so no memory reaches a chat. Save index writes it again.", "Không đọc được MEMORY.md nên không mục nào vào chat. Bấm Lưu mục lục để ghi lại.";
    AppConfigUnreadable => "app-config.json in the data folder cannot be read, so settings show their defaults and nothing is saved over it. Fix or remove that file.", "Không đọc được app-config.json trong thư mục dữ liệu nên cài đặt đang ở mặc định và không gì được lưu đè lên file đó. Hãy sửa hoặc xoá file đó.";
    MediaConfigUnreadable => "media-config.json in the data folder cannot be read, so media providers show no key and nothing is saved over it. Fix or remove that file.", "Không đọc được media-config.json trong thư mục dữ liệu nên provider media không có key và không gì được lưu đè lên file đó. Hãy sửa hoặc xoá file đó.";
    AgentEnvUnreadable => "agent-cli-env.json in the data folder cannot be read, so agents run without these values and nothing is saved over it. Fix or remove that file.", "Không đọc được agent-cli-env.json trong thư mục dữ liệu nên agent chạy không có các giá trị này và không gì được lưu đè lên file đó. Hãy sửa hoặc xoá file đó.";
    ConfigFileWhere => "{0} opens that folder.", "{0} sẽ mở thư mục đó.";
    MemoryConfigUnreadable => "config.json cannot be read, so memory is off. Turning a switch writes it again.", "Không đọc được config.json nên memory đang tắt. Bật hoặc tắt một công tắc để ghi lại.";
    MemoryIndexSave => "Save index", "Lưu mục lục";
    MemoryIndexSaved => "Index saved", "Đã lưu mục lục";
    MemoryUnsaved => "Unsaved changes", "Chưa lưu";
    MemoryIndexReset => "Reset", "Đặt lại";
    MemoryDiscard => "Discard", "Bỏ";
    MemoryToastGlobal => "Memory updated ({0})", "Đã cập nhật bộ nhớ ({0})";
    MemoryToastProject => "Saved to project memory ({0})", "Đã lưu vào bộ nhớ project ({0})";
    MemoryToastView => "View", "Xem";
    ImportFromLibrary => "Import from library", "Nhập từ thư viện";
    LibrarySearch => "Search library", "Tìm trong thư viện";
    LibraryFilterKind => "Kind", "Loại";
    LibraryFilterAll => "All", "Tất cả";
    LibraryEmpty => "No assets in your library yet", "Thư viện chưa có gì";
    LibraryImportFailed => "Could not add from library ({0})", "Không thêm được từ thư viện ({0})";
    LibraryImport => "Import", "Nhập";
    LibraryImportCount => "Import ({0})", "Nhập ({0})";
    MentionLibrary => "Library", "Thư viện";
    JuryInterrupt => "Interrupt", "Ngắt";
    JuryInterrupting => "Interrupting…", "Đang ngắt…";
    JuryReplay => "Replay", "Xem lại";
    JuryReplayExit => "Exit replay", "Thoát xem lại";
    JuryReadOnly => "Read-only", "Chỉ xem";
    JuryReplaySpeed => "Replay speed", "Tốc độ xem lại";
    JuryPaused => "Paused", "Tạm dừng";
    JuryFast => "Fast", "Nhanh";
    JuryInstant => "Instant", "Tức thì";
    MediaBatchImage => "Generating illustrations", "Đang tạo hình minh hoạ";
    MediaBatchAudio => "Generating audio", "Đang tạo âm thanh";
    MediaBatchVideo => "Generating video", "Đang tạo video";
    MediaCountImage => "{0} images", "{0} ảnh";
    MediaCountAudio => "{0} clips", "{0} đoạn âm thanh";
    MediaCountVideo => "{0} videos", "{0} video";
    MediaOpenCell => "Open item {0}", "Mở mục {0}";
    MediaFailed => "Failed", "Lỗi";
    MediaRetryMessage => "{0} of the {1} failed to generate, please try those again ({2}).", "{0} trong {1} tạo không được, hãy tạo lại các mục đó ({2}).";
    BrandStepTitle => "Your brand", "Thương hiệu";
    BrandStepBody => "Give the website of your brand and the agent extracts a design system from it: palette, type, components. New projects then start with it.", "Nhập website thương hiệu, agent sẽ trích design system từ đó: bảng màu, kiểu chữ, component. Project mới sẽ dùng nó từ đầu.";
    BrandStepUrl => "Brand website", "Website thương hiệu";
    BrandStepExtract => "Extract design system", "Trích design system";
    BrandStepDone => "{0} is ready and set as the default design system.", "{0} đã sẵn sàng và được đặt làm design system mặc định.";
    BrandStepWait => "Wait until the design system is extracted", "Chờ trích xong design system";
    Optional => "Optional", "Tuỳ chọn";
    StartFromLabel => "Start from", "Bắt đầu từ";
    StartFromBlank => "Blank", "Trang trắng";
    KeyCreate => "create", "tạo";
    KeyNewLine => "new line", "xuống dòng";
    ContinueWhereLeftOff => "Continue where you left off", "Làm tiếp việc đang dở";
    HomeTabSystems => "Design systems", "Design system";
    HomeTabImage => "Image templates", "Template ảnh";
    HomeTabVideo => "Video templates", "Template video";
    HomeNoSystems => "No design systems yet.", "Chưa có design system nào.";
    QuickSettings => "Quick settings", "Cài đặt nhanh";
    Help => "Help", "Trợ giúp";
    Documentation => "Documentation", "Tài liệu hướng dẫn";
    // The desktop app's native menu bar (QA-049).
    MenuAbout => "About {0}", "Giới thiệu {0}";
    MenuServices => "Services", "Dịch vụ";
    MenuHide => "Hide {0}", "Ẩn {0}";
    MenuHideOthers => "Hide Others", "Ẩn ứng dụng khác";
    MenuShowAll => "Show All", "Hiện tất cả";
    MenuQuit => "Quit {0}", "Thoát {0}";
    MenuFile => "File", "File";
    MenuCloseWindow => "Close Window", "Đóng cửa sổ";
    MenuCut => "Cut", "Cắt";
    MenuPaste => "Paste", "Dán";
    MenuSelectAll => "Select All", "Chọn tất cả";
    MenuWindow => "Window", "Cửa sổ";
    MenuMinimize => "Minimize", "Thu nhỏ";
    MenuZoom => "Zoom", "Phóng to";
    MenuShowDataFolder => "Show Data Folder", "Mở thư mục dữ liệu";
    MenuReload => "Reload", "Tải lại";
    NewDesign => "New design", "Thiết kế mới";
    MenuBack => "Back", "Quay lại";
    MenuForward => "Forward", "Tiến tới";
    ShortcutBackForward => "Back or forward (history)", "Quay lại hoặc tiến tới (lịch sử)";
    ReportIssue => "Report issue", "Báo lỗi";
    ReportCopied => "Diagnostics copied to the clipboard.", "Đã chép thông tin chẩn đoán vào clipboard.";
    ReportCopiedDir => "Diagnostics copied to the clipboard. Logs: {0}", "Đã chép thông tin chẩn đoán vào clipboard. Log: {0}";
    ReportManual => "The clipboard is not available here. Select the text, copy it and paste it where you report the issue. The log folder is open.", "Không dùng được clipboard ở đây. Chọn đoạn chữ, chép và dán vào nơi báo lỗi. Thư mục log đã được mở.";
    // End of track C2-chat-home.

}

/// The current language's text for `key`.
#[must_use]
pub fn t(key: T) -> &'static str {
    key.text(locale())
}

/// Content text (template and skill descriptions, copied from the upstream
/// app) with the upstream product name swapped for Contour. The files keep
/// their original wording and attribution; only the UI shows the new name.
#[must_use]
pub fn rebrand(text: &str) -> std::borrow::Cow<'_, str> {
    if names_original_app(text) {
        text.replace("OpenDesign", "Contour")
            .replace("Open Design", "Contour")
            .replace("Open-Design", "Contour")
            .into()
    } else {
        text.into()
    }
}

/// Whether `text` names the original app (`docs/brand.md`: never in the
/// UI). The lowercase `open-design` profile and manifest names are
/// identifiers, not the name.
#[must_use]
pub fn names_original_app(text: &str) -> bool {
    ["OpenDesign", "Open Design", "Open-Design"]
        .iter()
        .any(|n| text.contains(n))
}

/// [`t`] with `{0}`, `{1}`… replaced by `args`.
#[must_use]
pub fn tf(key: T, args: &[&str]) -> String {
    fill(t(key), args)
}

fn fill(template: &str, args: &[&str]) -> String {
    let mut out = template.to_owned();
    for (i, a) in args.iter().enumerate() {
        out = out.replace(&format!("{{{i}}}"), a);
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn content_text_shows_the_new_name() {
        assert_eq!(
            rebrand("Create refreshable OpenDesign artifacts, made with Open Design."),
            "Create refreshable Contour artifacts, made with Contour."
        );
        assert!(matches!(
            rebrand("A tea shop"),
            std::borrow::Cow::Borrowed(_)
        ));
    }

    use super::*;

    /// A name the UI must not show: the upstream app's, or Contour's
    /// previous name "Nét" (composed or decomposed accent).
    fn retired_name(text: &str) -> bool {
        names_original_app(text) || ["N\u{e9}t", "Ne\u{301}t"].iter().any(|n| text.contains(n))
    }

    #[test]
    fn the_retired_names_are_caught() {
        for text in [
            "Open Design",
            "OpenDesign",
            "Open-Design",
            "Mở Nét…",
            "Ne\u{301}t projects",
        ] {
            assert!(retired_name(text), "{text}");
        }
        for text in ["Contour projects", "nét vẽ", "the open-design profile"] {
            assert!(!retired_name(text), "{text}");
        }
    }

    #[test]
    fn the_in_app_guide_uses_the_current_name() {
        for (tag, guide) in [
            ("en", include_str!("../../od-ui/docs/guide.en.md")),
            ("vi", include_str!("../../od-ui/docs/guide.vi.md")),
        ] {
            let hits: Vec<&str> = guide.lines().filter(|l| retired_name(l)).collect();
            assert!(
                hits.is_empty(),
                "guide.{tag}.md shows a retired name: {hits:?}"
            );
        }
    }

    fn placeholders(s: &str) -> Vec<usize> {
        let mut v: Vec<usize> = (0..10)
            .filter(|i| s.contains(&format!("{{{i}}}")))
            .collect();
        v.sort_unstable();
        v
    }

    #[test]
    fn every_key_is_translated_with_the_same_placeholders() {
        for key in T::ALL {
            let en = key.text(Locale::En);
            let vi = key.text(Locale::Vi);
            assert!(!en.trim().is_empty() && !vi.trim().is_empty(), "{key:?}");
            assert_eq!(placeholders(en), placeholders(vi), "{key:?}");
            assert_eq!(vi, vi.trim(), "{key:?} has stray whitespace");
            assert!(
                !retired_name(en) && !retired_name(vi),
                "{key:?} shows a retired name"
            );
        }
    }

    #[test]
    fn vietnamese_uses_new_style_tone_marks_and_no_ban() {
        // Kiểu mới (hoà, thuỷ, huỷ) throughout; impersonal UI, no "bạn".
        for key in T::ALL {
            let vi = key.text(Locale::Vi);
            for old in ["hóa", "hòa", "thủy", "hủy", "xóa", "khỏe", "lòa"] {
                assert!(!vi.to_lowercase().contains(old), "{key:?}: {vi}");
            }
            assert!(
                !vi.to_lowercase().split_whitespace().any(|w| w == "bạn"),
                "{key:?}: {vi}"
            );
        }
    }

    #[test]
    fn locale_parse_and_fill() {
        assert_eq!(Locale::parse("vi-VN"), Locale::Vi);
        assert_eq!(Locale::parse("VI"), Locale::Vi);
        assert_eq!(Locale::parse("en-US"), Locale::En);
        assert_eq!(Locale::parse(""), Locale::En);
        set_locale(Locale::Vi);
        assert_eq!(tf(T::StepOf, &["2", "5"]), "Bước 2/5");
        set_locale(Locale::En);
        assert_eq!(tf(T::StepOf, &["2", "5"]), "Step 2/5");
    }

    #[test]
    fn locale_parse_follows_the_original_resolver() {
        for (tag, want) in [
            ("de-AT", Locale::De),
            ("pt", Locale::PtBr),
            ("pt-PT", Locale::PtBr),
            ("es-MX", Locale::EsEs),
            ("zh", Locale::ZhCn),
            ("zh-Hans-CN", Locale::ZhCn),
            ("zh-Hant", Locale::ZhTw),
            ("zh-HK", Locale::ZhTw),
            ("zh_TW", Locale::ZhTw),
            ("ZH-cn", Locale::ZhCn),
            ("fa-IR", Locale::Fa),
            ("ja-JP", Locale::Ja),
            ("xx", Locale::En),
        ] {
            assert_eq!(Locale::parse(tag), want, "{tag}");
        }
        for l in Locale::ALL {
            assert_eq!(Locale::parse(l.tag()), *l, "round trip {l:?}");
        }
        assert_eq!(Locale::ALL.len(), 20, "en, vi and the original's 18 others");
        assert!(Locale::Ar.is_rtl() && Locale::Fa.is_rtl() && !Locale::De.is_rtl());
    }

    #[test]
    fn a_loaded_language_falls_back_to_english_per_key() {
        assert!(!has_dict(Locale::Hu));
        assert_eq!(T::NavHome.text(Locale::Hu), "Home", "not loaded yet");
        let unknown = install_dict(
            Locale::Hu,
            "# comment\n\nNavHome = Kezdőlap\nNoSuchKey = x\nnot a line\nPasteDesignMdPlaceholder = a\\nb\n".to_owned(),
        );
        assert!(has_dict(Locale::Hu));
        assert_eq!(unknown, ["NoSuchKey", "not a line"]);
        assert_eq!(T::NavHome.text(Locale::Hu), "Kezdőlap");
        assert_eq!(T::NavSettings.text(Locale::Hu), "Settings", "missing key");
        assert_eq!(T::PasteDesignMdPlaceholder.text(Locale::Hu), "a\nb");
        set_locale(Locale::Hu);
        assert_eq!(t(T::NavHome), "Kezdőlap");
        set_locale(Locale::En);
    }

    /// Display width: East Asian wide characters count twice.
    fn width(s: &str) -> usize {
        s.chars()
            .map(|c| match c as u32 {
                0x1100..=0x115F
                | 0x2E80..=0xA4CF
                | 0xAC00..=0xD7A3
                | 0xF900..=0xFAFF
                | 0xFE30..=0xFE4F
                | 0xFF00..=0xFF60
                | 0xFFE0..=0xFFE6 => 2,
                _ => 1,
            })
            .sum()
    }

    /// Every language file: present, every key translated once, same
    /// placeholders as English, no em dash, and no string so much longer
    /// than English that it breaks the layout built around it.
    #[test]
    fn every_language_file_is_complete_and_fits() {
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../od-ui/locales");
        let mut failures = Vec::new();
        for &locale in Locale::ALL.iter().filter(|l| l.is_loaded_on_demand()) {
            let path = dir.join(format!("{}.txt", locale.tag()));
            let Ok(text) = std::fs::read_to_string(&path) else {
                failures.push(format!("{}: missing", path.display()));
                continue;
            };
            let text: &'static str = Box::leak(text.into_boxed_str());
            let (slots, unknown) = parse_dict(text);
            let tag = locale.tag();
            for u in unknown {
                failures.push(format!("{tag}: unknown key or bad line {u:?}"));
            }
            let mut seen = std::collections::HashSet::new();
            for line in text
                .lines()
                .filter(|l| !l.trim().is_empty() && !l.starts_with('#'))
            {
                if let Some((k, _)) = line.split_once(" = ")
                    && !seen.insert(k.trim())
                {
                    failures.push(format!("{tag}: {k} twice"));
                }
            }
            for (key, slot) in T::ALL.iter().zip(&slots) {
                let en = key.text(Locale::En);
                let Some(text) = slot else {
                    failures.push(format!("{tag}: {} untranslated", key.name()));
                    continue;
                };
                if text.trim().is_empty() || placeholders(text) != placeholders(en) {
                    failures.push(format!("{tag}: {} placeholders: {text}", key.name()));
                }
                if text.contains('\u{2014}') {
                    failures.push(format!("{tag}: {} has an em dash", key.name()));
                }
                if retired_name(text) {
                    failures.push(format!("{tag}: {} shows a retired name", key.name()));
                }
                let (we, wt) = (width(en), width(text));
                if wt > (2 * we).max(we + 12) {
                    failures.push(format!(
                        "{tag}: {} too long ({wt} vs {we}): {text}",
                        key.name()
                    ));
                }
            }
        }
        assert!(
            failures.is_empty(),
            "{} problems:\n{}",
            failures.len(),
            failures.join("\n")
        );
    }

    /// Media ▸ Providers: a new base URL drops the saved key (QA-069), so
    /// the hint must not promise an empty field always keeps it; in every
    /// language it says the key has to be entered again.
    #[test]
    fn the_providers_hint_says_a_new_base_url_needs_the_key_again() {
        const AGAIN: &[(&str, &str)] = &[
            ("ar", "مجددًا"),
            ("de", "erneut"),
            ("es-ES", "de nuevo"),
            ("fa", "دوباره"),
            ("fr", "à nouveau"),
            ("hu", "újra"),
            ("id", "lagi"),
            ("it", "di nuovo"),
            ("ja", "もう一度"),
            ("ko", "다시"),
            ("pl", "ponownie"),
            ("pt-BR", "de novo"),
            ("ru", "заново"),
            ("th", "อีกครั้ง"),
            ("tr", "yeniden"),
            ("uk", "знову"),
            ("zh-CN", "重新"),
            ("zh-TW", "重新"),
        ];
        assert!(T::ProvidersHint.text(Locale::En).contains("again"));
        assert!(T::ProvidersHint.text(Locale::Vi).contains("nhập lại"));
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../od-ui/locales");
        let on_demand = Locale::ALL.iter().filter(|l| l.is_loaded_on_demand());
        assert_eq!(
            on_demand.count(),
            AGAIN.len(),
            "a language without a word here"
        );
        for (tag, word) in AGAIN {
            let text = std::fs::read_to_string(dir.join(format!("{tag}.txt"))).unwrap();
            for key in ["ProvidersHint", "KeyDroppedNewUrl", "SavedKeyDropped"] {
                let line = text
                    .lines()
                    .find_map(|l| l.strip_prefix(key)?.strip_prefix(" = "))
                    .unwrap_or_default();
                assert!(line.contains(word), "{tag} {key}: {line}");
            }
        }
    }

    /// A new page is known by its file name in the message: with no extension
    /// the turn is refused again, so the advice shows one in every language.
    #[test]
    fn the_advice_for_a_new_page_shows_a_name_with_its_extension() {
        const KEYS: [T; 4] = [
            T::RunPageTooLarge,
            T::RunPagesTooLarge,
            T::RunPageHoldsTag,
            T::RunPageNotSent,
        ];
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../od-ui/locales");
        for &locale in Locale::ALL {
            let dict = locale.is_loaded_on_demand().then(|| {
                std::fs::read_to_string(dir.join(format!("{}.txt", locale.tag()))).unwrap()
            });
            for key in KEYS {
                let text = dict.as_ref().map_or_else(
                    || key.text(locale).to_owned(),
                    |dict| {
                        let mut lines = dict.lines().filter_map(|l| l.split_once(" = "));
                        lines.find(|(k, _)| *k == key.name()).unwrap().1.to_owned()
                    },
                );
                let (tag, name) = (locale.tag(), key.name());
                assert!(text.contains("contact.html"), "{tag} {name}: {text}");
            }
        }
    }

    /// Settings ▸ About checks for updates, and its subtitle says so in
    /// every language, not only in English (beta.7).
    #[test]
    fn the_about_subtitle_mentions_updates_in_every_language() {
        const UPDATES: &[(&str, &str)] = &[
            ("ar", "التحديثات"),
            ("de", "Updates"),
            ("es-ES", "actualizaciones"),
            ("fa", "به‌روزرسانی"),
            ("fr", "mises à jour"),
            ("hu", "frissítések"),
            ("id", "pembaruan"),
            ("it", "aggiornamenti"),
            ("ja", "アップデート"),
            ("ko", "업데이트"),
            ("pl", "aktualizacje"),
            ("pt-BR", "atualizações"),
            ("ru", "обновления"),
            ("th", "การอัปเดต"),
            ("tr", "güncellemeler"),
            ("uk", "оновлення"),
            ("zh-CN", "更新"),
            ("zh-TW", "更新"),
        ];
        assert!(T::AboutHint.text(Locale::En).contains("updates"));
        assert!(T::AboutHint.text(Locale::Vi).contains("cập nhật"));
        let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../od-ui/locales");
        let on_demand = Locale::ALL.iter().filter(|l| l.is_loaded_on_demand());
        assert_eq!(
            on_demand.count(),
            UPDATES.len(),
            "a language without a word here"
        );
        for (tag, word) in UPDATES {
            let text = std::fs::read_to_string(dir.join(format!("{tag}.txt"))).unwrap();
            let hint = text
                .lines()
                .find_map(|l| l.strip_prefix("AboutHint = "))
                .unwrap_or_default();
            assert!(hint.contains(word), "{tag}: {hint}");
        }
    }
}
