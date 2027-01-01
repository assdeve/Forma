#![windows_subsystem = "windows"]
mod dialogs;
mod engine;
use engine::*;
use std::{
    cell::{Cell, RefCell},
    ffi::OsString,
    mem::zeroed,
    os::windows::ffi::{OsStrExt, OsStringExt},
    path::{Path, PathBuf},
    ptr::{null, null_mut},
    sync::{atomic::Ordering, Arc},
    thread,
    time::Instant,
};
use windows::Win32::System::Com::*;
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::LibraryLoader::*,
    UI::{Controls::*, Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
};
type Handle = HWND;
const BG: u32 = 0x201a17;
const PANEL: u32 = 0x2f2722;
const MINT: u32 = 0xc7db7f;
const WHITE: u32 = 0xf3ede8;
const GRAY: u32 = 0xc0b1a6;
const ERROR_COLOR: u32 = 0x8c97f9;
const READY: &str = "Готово к работе     ·     F10   Приложения по умолчанию";
fn wide(s: impl AsRef<std::ffi::OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain([0]).collect()
}
fn size(n: u64) -> String {
    let mut val = n as f64;
    let mut i = 0;
    while val >= 1024. && i < 4 {
        val /= 1024.;
        i += 1
    }
    if i == 0 {
        format!("{n} Б")
    } else {
        format!("{val:.1} {}", ["", "КБ", "МБ", "ГБ", "ТБ"][i])
    }
}
struct Task {
    mode: Mode,
    src: PathBuf,
    dst: PathBuf,
    p: Arc<Progress>,
    start: Instant,
    worker: thread::JoinHandle<std::io::Result<Vec<Row>>>,
}
#[derive(Default)]
struct Model {
    archive: PathBuf,
    rows: Vec<Row>,
    filter: Option<Vec<usize>>,
    status: String,
    heading: String,
    target: String,
    summary: String,
    percent: Option<u8>,
    secs: u64,
    failed: bool,
    task: Option<Task>,
    ticks: u32,
}
struct Ui {
    main: Handle,
    job: Handle,
    list: Handle,
    edit: Handle,
    log: Handle,
    buttons: [Handle; 7],
    done: Handle,
    fonts: [HFONT; 3],
    brushes: [HBRUSH; 2],
    icons: [HICON; 2],
}
thread_local! {
 static UI:Cell<Option<Ui>>=const{Cell::new(None)};
 static DATA:RefCell<Model>=RefCell::new(Model::default());
}
impl Copy for Ui {}
impl Clone for Ui {
    fn clone(&self) -> Self {
        *self
    }
}
fn ui() -> Ui {
    UI.get().unwrap()
}
fn read<T>(f: impl FnOnce(&Model) -> T) -> T {
    DATA.with_borrow(f)
}
fn change<T>(f: impl FnOnce(&mut Model) -> T) -> T {
    DATA.with_borrow_mut(f)
}
unsafe fn invalidate(h: Handle) {
    InvalidateRect(h, null(), 0);
}
unsafe fn text(h: Handle, t: &str) {
    SetWindowTextW(h, wide(t).as_ptr());
}
unsafe fn shell(p: &Path) {
    ShellExecuteW(
        ui().main,
        wide("open").as_ptr(),
        wide(p).as_ptr(),
        null(),
        null(),
        SW_SHOW,
    );
}
fn has_archive() -> bool {
    read(|m| !m.archive.as_os_str().is_empty())
}
fn busy() -> bool {
    read(|m| m.task.is_some())
}
unsafe fn controls() {
    let u = ui();
    let free = !busy();
    let loaded = has_archive();
    for (i, &h) in u.buttons[..6].iter().enumerate() {
        EnableWindow(h, (free && (loaded || !matches!(i, 1 | 4 | 5))) as i32);
        invalidate(h)
    }
    invalidate(u.main)
}
unsafe fn refresh() {
    let u = ui();
    let mut b = [0u16; 512];
    let n = GetWindowTextW(u.edit, b.as_mut_ptr(), 512);
    let q = String::from_utf16_lossy(&b[..n as usize]).to_lowercase();
    let total = change(|m| {
        m.filter = if q.is_empty() {
            None
        } else {
            Some(
                m.rows
                    .iter()
                    .enumerate()
                    .filter_map(|(i, r)| r.name.to_lowercase().contains(&q).then_some(i))
                    .collect(),
            )
        };
        m.filter.as_ref().map_or(m.rows.len(), Vec::len)
    });
    SendMessageW(u.list, LVM_SETITEMCOUNT, total, 0);
    invalidate(u.list);
    invalidate(u.main)
}
unsafe fn layout() {
    let u = ui();
    let mut r = zeroed();
    GetClientRect(u.main, &mut r);
    let w = r.right;
    let h = r.bottom;
    for (i, &b) in u.buttons.iter().enumerate() {
        let (x, y, width, height) = match i {
            5 => (w - 68, 84, 44, 44),
            6 => (w - 154, 22, 130, 38),
            _ => (24 + i as i32 * 151, 84, 143, 44),
        };
        MoveWindow(b, x, y, width, height, 1);
    }
    MoveWindow(u.edit, w - 195, 159, 153, 23, 1);
    MoveWindow(u.list, 24, 228, w - 48, h - 279, 1);
    for (i, n) in [w - 398, 125, 200].iter().enumerate() {
        SendMessageW(u.list, LVM_SETCOLUMNWIDTH, i, *n as isize);
    }
    for h in [u.list, u.edit] {
        ShowWindow(h, if has_archive() { SW_SHOW } else { SW_HIDE });
    }
    invalidate(u.main)
}
unsafe fn show_job() {
    let u = ui();
    EnableWindow(u.buttons[6], 1);
    ShowWindow(u.job, SW_SHOW);
    invalidate(u.job);
    invalidate(u.done);
    SetForegroundWindow(u.job);
}
unsafe fn begin(mode: Mode, src: PathBuf, files: Vec<PathBuf>) {
    if busy() {
        return;
    }
    let u = ui();
    let dst = if mode == Mode::Extract {
        match reserve(&src) {
            Ok(p) => p,
            Err(e) => {
                MessageBoxW(
                    u.main,
                    wide(e.to_string()).as_ptr(),
                    wide("Forma").as_ptr(),
                    MB_ICONERROR,
                );
                return;
            }
        }
    } else {
        src.clone()
    };
    let p = Arc::new(Progress::default());
    let (a, b, info) = (src.clone(), dst.clone(), p.clone());
    let worker = thread::spawn(move || run(mode, &a, &b, &files, info));
    change(|m| {
        m.status = format!("{}…", mode.title());
        if mode != Mode::List {
            m.heading = mode.title().into();
            m.target = dst.display().to_string();
            m.summary = "Выполняется".into();
            m.secs = 0;
            m.ticks = 0;
            m.failed = false;
            m.percent = None
        }
        m.task = Some(Task {
            mode,
            src,
            dst,
            p,
            start: Instant::now(),
            worker,
        });
    });
    controls();
    SetTimer(u.main, 1, 80, None);
    if mode != Mode::List {
        text(u.log, "");
        show_job()
    }
}
unsafe fn append(s: &str) {
    if s.is_empty() {
        return;
    }
    let h = ui().log;
    if GetWindowTextLengthW(h) as usize + s.len() > 160000 {
        text(h, "…\r\n")
    }
    SendMessageW(h, EM_SETSEL, usize::MAX, -1);
    let n = GetWindowTextLengthW(h);
    SendMessageW(h, EM_SETSEL, n as usize, n as isize);
    SendMessageW(h, EM_REPLACESEL, 0, wide(s).as_ptr() as isize);
    SendMessageW(h, EM_SCROLLCARET, 0, 0);
}
unsafe fn tick() {
    let u = ui();
    let (finished, lines) = change(|m| {
        let Some(t) = m.task.as_ref() else {
            return (false, String::new());
        };
        let mut s = t.p.stream.lock().unwrap();
        let finished = t.worker.is_finished();
        if t.mode != Mode::List {
            m.percent = s.pct;
            m.secs = t.start.elapsed().as_secs();
            m.ticks = m.ticks.wrapping_add(1);
            (finished, std::mem::take(&mut s.log))
        } else {
            (finished, String::new())
        }
    });
    append(&lines);
    if !finished {
        if IsWindowVisible(u.job) != 0 {
            invalidate(u.job)
        }
        return;
    }
    KillTimer(u.main, 1);
    let t = change(|m| m.task.take().unwrap());
    let result = t
        .worker
        .join()
        .unwrap_or_else(|_| Err(std::io::Error::other("Ошибка рабочего потока")));
    let failed = result.is_err();
    let msg = result
        .as_ref()
        .err()
        .map(|e| e.to_string())
        .unwrap_or_else(|| "Готово   ·   Без ошибок".into());
    if t.mode != Mode::List || failed {
        if t.mode == Mode::List {
            text(u.log, "");
            append(&t.p.stream.lock().unwrap().log)
        }
        change(|m| {
            m.heading = t.mode.title().into();
            m.target = t.dst.display().to_string();
            m.secs = t.start.elapsed().as_secs();
            m.failed = failed;
            m.summary = msg.clone();
            m.percent = if failed {
                t.p.stream.lock().unwrap().pct
            } else {
                Some(100)
            }
        });
        append(&format!("\r\n{msg}\r\n"));
        invalidate(u.done);
        invalidate(u.job);
        if failed {
            show_job()
        }
    }
    if failed {
        if t.mode == Mode::Extract {
            let _ = std::fs::remove_dir(&t.dst);
        }
        change(|m| m.status = msg);
    } else {
        match t.mode {
            Mode::List => {
                change(|m| {
                    m.archive = t.src;
                    m.rows = result.unwrap();
                    m.status = m.archive.display().to_string()
                });
                text(u.edit, "");
                refresh();
                layout();
            }
            Mode::Pack | Mode::Test if !has_archive() || t.mode == Mode::Pack => {
                begin(Mode::List, t.src, vec![]);
                return;
            }
            Mode::Extract => {
                change(|m| m.status = format!("Извлечено в {}", t.dst.display()));
                shell(&t.dst)
            }
            _ => change(|m| m.status = msg),
        }
    }
    controls()
}
unsafe fn pack(files: Vec<PathBuf>) {
    if !files.is_empty() {
        if let Ok(dst) = dialogs::save(windows::Win32::Foundation::HWND(ui().main)) {
            begin(Mode::Pack, dst, files)
        }
    }
}
unsafe fn action(i: usize) {
    let u = ui();
    if i == 6 {
        show_job();
        return;
    }
    if busy() {
        return;
    }
    match i {
        0 | 2 | 3 => {
            if let Ok(v) = dialogs::pick(windows::Win32::Foundation::HWND(u.main), i == 3, i != 0) {
                if i == 0 {
                    if let Some(p) = v.first() {
                        begin(Mode::List, p.clone(), vec![])
                    }
                } else {
                    pack(v)
                }
            }
        }
        1 | 4 if has_archive() => begin(
            if i == 1 { Mode::Extract } else { Mode::Test },
            read(|m| m.archive.clone()),
            vec![],
        ),
        5 => {
            change(|m| {
                m.archive.clear();
                m.rows = vec![];
                m.filter = None;
                m.status = READY.into()
            });
            text(u.edit, "");
            refresh();
            layout();
            controls()
        }
        _ => {}
    }
}

use windows_sys::Win32::Graphics::GdiPlus as gp;
unsafe fn rect(dc: HDC, x: i32, y: i32, w: i32, h: i32, color: u32) {
    if w <= 0 || h <= 0 {
        return;
    }
    let (mut g, mut p, mut b) = (null_mut(), null_mut(), null_mut());
    gp::GdipCreateFromHDC(dc, &mut g);
    gp::GdipSetSmoothingMode(g, 4);
    gp::GdipCreatePath(0, &mut p);
    gp::GdipCreateSolidFill(0xff000000 | color.swap_bytes() >> 8, &mut b);
    let d = 18.min(w).min(h);
    for (a, c, angle) in [
        (x, y, 180),
        (x + w - d, y, 270),
        (x + w - d, y + h - d, 0),
        (x, y + h - d, 90),
    ] {
        gp::GdipAddPathArc(p, a as _, c as _, d as _, d as _, angle as _, 90.);
    }
    gp::GdipClosePathFigure(p);
    gp::GdipFillPath(g, b.cast(), p);
    gp::GdipDeleteBrush(b.cast());
    gp::GdipDeletePath(p);
    gp::GdipDeleteGraphics(g);
}
unsafe fn label(dc: HDC, s: &str, mut r: RECT, font: usize, color: u32, flags: u32) {
    let prev = SelectObject(dc, ui().fonts[font]);
    SetBkMode(dc, TRANSPARENT as _);
    SetTextColor(dc, color);
    let mut w = wide(s);
    DrawTextW(
        dc,
        w.as_mut_ptr(),
        -1,
        &mut r,
        flags | DT_SINGLELINE | DT_VCENTER | DT_END_ELLIPSIS | DT_NOPREFIX,
    );
    SelectObject(dc, prev);
}
fn area(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
    RECT {
        left,
        top,
        right,
        bottom,
    }
}
unsafe fn button(d: &DRAWITEMSTRUCT) {
    let dc = d.hDC;
    let id = d.CtlID;
    let r = d.rcItem;
    let off = d.itemState & ODS_DISABLED != 0;
    let accent = !off && (id == 100 || id == 501 && !busy());
    let s = match id {
        100 => "Открыть",
        101 => "Извлечь",
        102 => "+  Файлы",
        103 => "+  Папки",
        104 => "Проверить",
        105 => "×",
        106 => "Журнал",
        _ if busy() => "Отменить",
        _ => "Закрыть",
    };
    FillRect(dc, &r, ui().brushes[0]);
    rect(
        dc,
        0,
        0,
        r.right,
        r.bottom,
        if d.itemState & ODS_SELECTED != 0 {
            0x756552
        } else if accent {
            MINT
        } else {
            PANEL
        },
    );
    label(
        dc,
        s,
        r,
        if id == 105 { 2 } else { 1 },
        if off {
            0xa19185
        } else if accent {
            BG
        } else {
            WHITE
        },
        DT_CENTER,
    );
    if d.itemState & (ODS_FOCUS | ODS_NOFOCUSRECT) == ODS_FOCUS {
        rect(
            dc,
            14,
            r.bottom - 6,
            r.right - 28,
            2,
            if accent { BG } else { MINT },
        )
    }
}
unsafe fn paint(h: Handle) {
    let u = ui();
    let mut ps = zeroed();
    let real = BeginPaint(h, &mut ps);
    let mut r = zeroed();
    GetClientRect(h, &mut r);
    let (w, b) = (r.right, r.bottom);
    let dc = CreateCompatibleDC(real);
    let bitmap = CreateCompatibleBitmap(real, w, b);
    let prev = SelectObject(dc, bitmap);
    FillRect(dc, &r, u.brushes[0]);
    read(|m| {
        if h == u.job {
            let accent = if m.failed { ERROR_COLOR } else { MINT };
            label(dc, &m.heading, area(26, 14, 500, 54), 2, WHITE, 0);
            label(
                dc,
                &m.percent.map_or("…".into(), |p| format!("{p}%")),
                area(500, 14, 630, 54),
                2,
                accent,
                DT_RIGHT,
            );
            label(
                dc,
                &m.target,
                area(26, 55, 630, 85),
                0,
                GRAY,
                DT_PATH_ELLIPSIS,
            );
            rect(dc, 26, 98, 604, 10, PANEL);
            if let Some(p) = m.percent {
                rect(dc, 26, 98, 604 * p as i32 / 100, 10, accent)
            } else if m.task.is_some() {
                rect(dc, 26 + ((m.ticks % 42) * 12) as i32, 98, 100, 10, accent)
            }
            label(dc, &m.summary, area(26, 115, 480, 150), 1, accent, 0);
            let t = m.secs;
            label(
                dc,
                &format!("{:02}:{:02}:{:02}", t / 3600, t / 60 % 60, t % 60),
                area(480, 115, 630, 150),
                0,
                GRAY,
                DT_RIGHT,
            );
            rect(dc, 26, 163, 604, 219, PANEL);
            label(dc, "Журнал операции", area(26, 397, 430, 434), 1, GRAY, 0);
        } else {
            DrawIconEx(dc, 24, 21, u.icons[0], 40, 40, 0, null_mut(), DI_NORMAL);
            label(dc, "Forma", area(82, 14, 240, 68), 2, WHITE, 0);
            if m.archive.as_os_str().is_empty() {
                rect(dc, 24, 151, w - 48, b - 202, PANEL);
                let cy = b / 2 + 45;
                DrawIconEx(
                    dc,
                    w / 2 - 32,
                    cy - 108,
                    u.icons[1],
                    64,
                    64,
                    0,
                    null_mut(),
                    DI_NORMAL,
                );
                label(
                    dc,
                    "Перетащите архив сюда",
                    area(0, cy - 28, w, cy + 22),
                    2,
                    WHITE,
                    DT_CENTER,
                );
                label(
                    dc,
                    "Или нажмите «Открыть», чтобы выбрать файл на компьютере",
                    area(0, cy + 26, w, cy + 64),
                    0,
                    GRAY,
                    DT_CENTER,
                );
                label(
                    dc,
                    "7Z     ·     RAR     ·     ZIP     ·     TAR     ·     GZ",
                    area(0, cy + 74, w, cy + 108),
                    1,
                    MINT,
                    DT_CENTER,
                );
            } else {
                label(
                    dc,
                    &m.archive.file_name().unwrap_or_default().to_string_lossy(),
                    area(24, 143, w - 310, 191),
                    2,
                    WHITE,
                    0,
                );
                rect(dc, w - 281, 149, 257, 40, PANEL);
                label(dc, "Поиск", area(w - 265, 149, w - 201, 189), 0, GRAY, 0);
                for (s, x, y) in [
                    ("ПУТЬ В АРХИВЕ", 30, w - 380),
                    ("РАЗМЕР", w - 369, w - 250),
                    ("ИЗМЕНЁН", w - 244, w - 24),
                ] {
                    label(dc, s, area(x, 194, y, 228), 1, GRAY, 0)
                }
                label(
                    dc,
                    &format!(
                        "{} из {}",
                        m.filter.as_ref().map_or(m.rows.len(), Vec::len),
                        m.rows.len()
                    ),
                    area(w - 230, b - 46, w - 25, b - 5),
                    0,
                    GRAY,
                    DT_RIGHT,
                );
            }
            label(dc, &m.status, area(25, b - 46, w - 235, b - 5), 0, GRAY, 0);
        }
    });
    BitBlt(real, 0, 0, w, b, dc, 0, 0, SRCCOPY);
    SelectObject(dc, prev);
    DeleteObject(bitmap);
    DeleteDC(dc);
    EndPaint(h, &ps);
}
unsafe fn display(info: &mut NMLVDISPINFOW) {
    let it = &mut info.item;
    if it.mask & LVIF_TEXT == 0 || it.pszText.is_null() || it.cchTextMax <= 0 {
        return;
    }
    read(|m| {
        let i = it.iItem as usize;
        let pos = if let Some(v) = &m.filter {
            v.get(i).copied()
        } else {
            Some(i)
        };
        if let Some(r) = pos.and_then(|j| m.rows.get(j)) {
            let bytes;
            let s = match it.iSubItem {
                0 => &r.name,
                1 if r.folder => "Папка",
                1 => {
                    bytes = size(r.bytes);
                    &bytes
                }
                _ => &r.date,
            };
            let mut n = 0;
            for c in s.encode_utf16().take(it.cchTextMax as usize - 1) {
                *it.pszText.add(n) = c;
                n += 1
            }
            *it.pszText.add(n) = 0;
        }
    })
}
unsafe extern "system" fn proc(h: Handle, msg: u32, w: usize, l: isize) -> isize {
    if msg == WM_GETMINMAXINFO {
        (*(l as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: 900, y: 550 };
        return 0;
    }
    let Some(u) = UI.get() else {
        return DefWindowProcW(h, msg, w, l);
    };
    match msg {
        WM_SIZE if h == u.main && w != SIZE_MINIMIZED as usize => layout(),
        WM_TIMER if h == u.main => tick(),
        WM_ERASEBKGND => return 1,
        WM_PAINT => paint(h),
        WM_CTLCOLORBTN => return u.brushes[0] as _,
        WM_CTLCOLORSTATIC | WM_CTLCOLOREDIT => {
            SetTextColor(w as _, WHITE);
            SetBkColor(w as _, PANEL);
            return u.brushes[1] as _;
        }
        WM_DRAWITEM => {
            button(&*(l as *const DRAWITEMSTRUCT));
            return 1;
        }
        WM_NOTIFY if l != 0 && (*(l as *const NMHDR)).code == LVN_GETDISPINFOW => {
            display(&mut *(l as *mut NMLVDISPINFOW))
        }
        WM_COMMAND => match w & 65535 {
            100..=106 => action((w & 65535) - 100),
            501 => {
                if !busy() {
                    ShowWindow(u.job, SW_HIDE);
                } else if MessageBoxW(
                    u.job,
                    wide("Остановить операцию? Незавершённые файлы могут остаться на диске.")
                        .as_ptr(),
                    wide("Forma").as_ptr(),
                    MB_YESNO | MB_ICONQUESTION,
                ) == IDYES
                {
                    read(|m| {
                        if let Some(t) = &m.task {
                            t.p.cancel.store(true, Ordering::Relaxed)
                        }
                    })
                }
            }
            _ if l as Handle == u.edit && w >> 16 == EN_CHANGE as usize => refresh(),
            _ => {}
        },
        WM_DROPFILES => {
            let drop = w as HDROP;
            let mut files = Vec::new();
            for i in 0..DragQueryFileW(drop, u32::MAX, null_mut(), 0) {
                let n = DragQueryFileW(drop, i, null_mut(), 0);
                let mut v = vec![0; n as usize + 1];
                DragQueryFileW(drop, i, v.as_mut_ptr(), n + 1);
                v.pop();
                files.push(PathBuf::from(OsString::from_wide(&v)))
            }
            DragFinish(drop);
            if !busy() {
                if files.len() == 1 && !files[0].is_dir() {
                    begin(Mode::List, files.remove(0), vec![])
                } else {
                    pack(files)
                }
            }
        }
        WM_CLOSE if h == u.job => {
            ShowWindow(h, SW_HIDE);
        }
        WM_CLOSE if busy() => {
            if read(|m| m.task.as_ref().unwrap().mode != Mode::List) {
                show_job()
            } else {
                read(|m| {
                    m.task
                        .as_ref()
                        .unwrap()
                        .p
                        .cancel
                        .store(true, Ordering::Relaxed)
                })
            }
        }
        WM_DESTROY if h == u.main => PostQuitMessage(0),
        _ => return DefWindowProcW(h, msg, w, l),
    }
    0
}

unsafe fn window(
    class: &str,
    name: &str,
    style: u32,
    parent: Handle,
    id: usize,
    r: RECT,
) -> Handle {
    CreateWindowExW(
        0,
        wide(class).as_ptr(),
        wide(name).as_ptr(),
        style,
        r.left,
        r.top,
        r.right - r.left,
        r.bottom - r.top,
        parent,
        id as _,
        GetModuleHandleW(null()),
        null(),
    )
}
unsafe fn setup() -> Ui {
    let instance = GetModuleHandleW(null());
    let icons = [48, 64].map(|n| LoadImageW(instance, 101usize as _, IMAGE_ICON, n, n, 0));
    let brushes = [BG, PANEL].map(|c| CreateSolidBrush(c));
    let fonts = [(16, 400), (16, 600), (25, 600)].map(|(s, w)| {
        CreateFontW(
            -s,
            0,
            0,
            0,
            w,
            0,
            0,
            0,
            DEFAULT_CHARSET as _,
            0,
            0,
            CLEARTYPE_QUALITY as _,
            0,
            wide("Segoe UI").as_ptr(),
        )
    });
    let class = wide("Forma");
    let mut wc: WNDCLASSW = zeroed();
    wc.hInstance = instance;
    wc.lpfnWndProc = Some(proc);
    wc.lpszClassName = class.as_ptr();
    wc.hIcon = icons[0];
    wc.hCursor = LoadCursorW(null_mut(), IDC_ARROW);
    wc.hbrBackground = brushes[0];
    RegisterClassW(&wc);
    let jc = wide("FormaJob");
    wc.lpszClassName = jc.as_ptr();
    RegisterClassW(&wc);
    let main = CreateWindowExW(
        0,
        class.as_ptr(),
        wide("Forma  ·  Архиватор").as_ptr(),
        WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN,
        CW_USEDEFAULT,
        CW_USEDEFAULT,
        1020,
        680,
        null_mut(),
        null_mut(),
        instance,
        null(),
    );
    let style = WS_CAPTION | WS_SYSMENU | WS_CLIPCHILDREN;
    let mut r = area(0, 0, 656, 456);
    AdjustWindowRect(&mut r, style, 0);
    let mut a = zeroed();
    GetWindowRect(main, &mut a);
    let x = (a.left + a.right - 656) / 2;
    let y = (a.top + a.bottom - 456) / 2;
    let job = window(
        "FormaJob",
        "Forma   /   Операции",
        style,
        main,
        0,
        area(x, y, x + r.right - r.left, y + r.bottom - r.top),
    );
    for h in [main, job] {
        DwmSetWindowAttribute(h, 20, &1i32 as *const _ as _, 4);
    }
    let bs = WS_CHILD | WS_VISIBLE | WS_TABSTOP | BS_OWNERDRAW as u32;
    let buttons = std::array::from_fn(|i| window("BUTTON", "", bs, main, 100 + i, zeroed()));
    EnableWindow(buttons[6], 0);
    let done = window("BUTTON", "", bs, job, 501, area(496, 397, 630, 437));
    let log = window(
        "EDIT",
        "",
        WS_CHILD | WS_VISIBLE | WS_VSCROLL | (ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32,
        job,
        502,
        area(40, 176, 616, 369),
    );
    SendMessageW(log, EM_SETLIMITTEXT, 300000, 0);
    let edit = window(
        "EDIT",
        "",
        WS_CHILD | WS_TABSTOP | ES_AUTOHSCROLL as u32,
        main,
        300,
        zeroed(),
    );
    let list = window(
        "SysListView32",
        "",
        WS_CHILD | WS_TABSTOP | LVS_REPORT | LVS_OWNERDATA | LVS_NOCOLUMNHEADER,
        main,
        301,
        zeroed(),
    );
    for h in [log, edit, list] {
        SetWindowTheme(h, wide("DarkMode_Explorer").as_ptr(), null());
        SendMessageW(h, WM_SETFONT, fonts[0] as _, 0);
    }
    SendMessageW(
        list,
        LVM_SETEXTENDEDLISTVIEWSTYLE,
        0,
        (LVS_EX_FULLROWSELECT | LVS_EX_DOUBLEBUFFER) as _,
    );
    for (id, c) in [
        (LVM_SETBKCOLOR, PANEL),
        (LVM_SETTEXTBKCOLOR, PANEL),
        (LVM_SETTEXTCOLOR, WHITE),
    ] {
        SendMessageW(list, id, 0, c as _);
    }
    let images = ImageList_Create(1, 33, ILC_COLOR32, 1, 1);
    SendMessageW(list, LVM_SETIMAGELIST, LVSIL_SMALL as _, images);
    let mut col: LVCOLUMNW = zeroed();
    col.mask = LVCF_WIDTH;
    col.cx = 120;
    for i in 0..3 {
        SendMessageW(list, LVM_INSERTCOLUMNW, i, &col as *const _ as isize);
    }
    Ui {
        main,
        job,
        list,
        edit,
        log,
        buttons,
        done,
        fonts,
        brushes,
        icons,
    }
}
unsafe fn defaults() {
    shell(Path::new("ms-settings:defaultapps?registeredAppUser=Forma"))
}
unsafe fn gui(args: Vec<PathBuf>) {
    let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
    InitCommonControls();
    let mut token = 0;
    let mut init: gp::GdiplusStartupInput = zeroed();
    init.GdiplusVersion = 1;
    gp::GdiplusStartup(&mut token, &init, null_mut());
    let u = setup();
    UI.set(Some(u));
    change(|m| m.status = READY.into());
    layout();
    controls();
    DragAcceptFiles(u.main, 1);
    ShowWindow(u.main, SW_SHOW);
    if let Some(first) = args.first() {
        let abs = |p: &Path| std::path::absolute(p).unwrap_or_else(|_| p.to_owned());
        match first.to_str().unwrap_or("") {
            "--pack" => pack(args.iter().skip(1).map(|p| abs(p)).collect()),
            "--test" | "--extract" if args.len() == 2 => begin(
                if first == Path::new("--test") {
                    Mode::Test
                } else {
                    Mode::Extract
                },
                abs(&args[1]),
                vec![],
            ),
            "--defaults" => defaults(),
            _ => begin(Mode::List, abs(first), vec![]),
        }
    }
    let mut msg = zeroed();
    while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
        if msg.message == WM_KEYDOWN {
            if msg.wParam == VK_F10 as usize {
                defaults();
                continue;
            }
            if GetKeyState(VK_CONTROL as i32) < 0 {
                match msg.wParam {
                    79 => {
                        action(0);
                        continue;
                    }
                    70 => {
                        SetFocus(u.edit);
                        continue;
                    }
                    _ => {}
                }
            }
        }
        let root = if GetAncestor(msg.hwnd, GA_ROOT) == u.job {
            u.job
        } else {
            u.main
        };
        if IsDialogMessageW(root, &msg) == 0 {
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
    UI.set(None);
    for c in ["Forma", "FormaJob"] {
        UnregisterClassW(wide(c).as_ptr(), GetModuleHandleW(null()));
    }
    for obj in u.brushes.into_iter().chain(u.fonts) {
        DeleteObject(obj);
    }
    for i in u.icons {
        DestroyIcon(i);
    }
    gp::GdiplusShutdown(token);
    CoUninitialize();
}
fn main() {
    let args: Vec<PathBuf> = std::env::args_os().skip(1).map(PathBuf::from).collect();
    if args.len() == 2 && args[0] == Path::new("--selftest") {
        if let Err(e) = selftest(&args[1]) {
            eprintln!("{e}");
            std::process::exit(1)
        }
        return;
    }
    unsafe { gui(args) }
}

#[cfg(test)]
mod memory;
