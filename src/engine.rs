use std::{
    fs,
    io::{self, BufRead, BufReader, Read},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Mutex,
    },
    thread,
    time::Duration,
};
use windows_sys::Win32::Globalization::*;
#[derive(Default)]
pub struct Row {
    pub name: String,
    pub bytes: u64,
    pub date: String,
    pub folder: bool,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    List,
    Pack,
    Test,
    Extract,
}
impl Mode {
    pub fn title(self) -> &'static str {
        match self {
            Self::List => "Открытие архива",
            Self::Pack => "Создание архива",
            Self::Test => "Проверка архива",
            Self::Extract => "Извлечение файлов",
        }
    }
}
#[derive(Default)]
pub struct Stream {
    pub log: String,
    pub pct: Option<u8>,
}
impl Stream {
    pub fn append(&mut self, s: &str) {
        self.log.push_str(s);
        self.log.push_str("\r\n");
        if self.log.len() > 98304 {
            let cut = self.log.len() - 65536;
            let n = self.log.as_bytes()[cut..]
                .iter()
                .position(|&b| b == 10)
                .unwrap_or(0);
            self.log.drain(..cut + n + 1);
        }
    }
    fn line(&mut self, line: &str, rar: bool) {
        let t = line.trim();
        if t.is_empty() {
            return;
        }
        if let Some((head, _)) = t.split_once('%') {
            let num = if rar {
                head.rsplit(|c: char| !c.is_ascii_digit())
                    .next()
                    .unwrap_or("")
            } else {
                head
            };
            if let Ok(p) = num.parse::<u8>() {
                if p <= 100 {
                    self.pct = Some(p);
                    if !rar {
                        return;
                    }
                }
            }
        }
        let t = t.split('\x08').next().unwrap_or("").trim();
        if !t.is_empty() {
            self.append(t)
        }
    }
}
#[derive(Default)]
pub struct Progress {
    pub stream: Mutex<Stream>,
    pub cancel: AtomicBool,
}
pub fn reserve(src: &Path) -> io::Result<PathBuf> {
    let s = src.file_stem().unwrap_or_default().to_string_lossy();
    let s = s.trim_end_matches(['.', ' ']);
    let s = if s.is_empty() { "Архив" } else { s };
    for i in 1..10000 {
        let p = src.with_file_name(if i == 1 {
            s.to_string()
        } else {
            format!("{s} ({i})")
        });
        match fs::create_dir(&p) {
            Ok(()) => return Ok(p),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::other("Нет свободного имени папки"))
}
fn decode(b: &[u8], rar: bool) -> String {
    if !rar {
        return String::from_utf8_lossy(b).into_owned();
    }
    let mut w = vec![0u16; b.len()];
    let n = unsafe {
        MultiByteToWideChar(
            CP_OEMCP,
            0,
            b.as_ptr(),
            b.len() as _,
            w.as_mut_ptr(),
            w.len() as _,
        )
    };
    String::from_utf16_lossy(&w[..n as usize])
}
fn read_log(mut f: impl Read, p: &Progress, rar: bool) -> io::Result<()> {
    let mut b = [0; 8192];
    let mut line = Vec::new();
    loop {
        let n = f.read(&mut b)?;
        for &c in &b[..n] {
            if c == 13 || c == 10 || line.len() >= 8192 {
                if !line.is_empty() {
                    p.stream.lock().unwrap().line(&decode(&line, rar), rar);
                    line.clear()
                }
            } else {
                line.push(c);
                if rar && c == b'%' {
                    p.stream.lock().unwrap().line(&decode(&line, true), true);
                    line.clear()
                }
            }
        }
        if n == 0 {
            break;
        }
    }
    if !line.is_empty() {
        p.stream.lock().unwrap().line(&decode(&line, rar), rar)
    }
    Ok(())
}
fn listing(f: impl Read) -> io::Result<Vec<Row>> {
    let mut rows: Vec<Row> = vec![];
    let mut input = BufReader::new(f);
    let mut s = String::new();
    loop {
        s.clear();
        if input.read_line(&mut s)? == 0 {
            break;
        }
        let Some((key, val)) = s.trim_end_matches(['\r', '\n']).split_once(" = ") else {
            continue;
        };
        if key == "Path" {
            rows.push(Row {
                name: val.to_owned(),
                ..Default::default()
            })
        } else if let Some(r) = rows.last_mut() {
            match key {
                "Size" => r.bytes = val.parse().unwrap_or_default(),
                "Attributes" if val.starts_with('D') => r.folder = true,
                "Folder" if val == "+" => r.folder = true,
                "Modified" => r.date = val.chars().take(16).collect(),
                _ => {}
            }
        }
    }
    Ok(rows)
}
pub fn run(
    mode: Mode,
    src: &Path,
    dst: &Path,
    files: &[PathBuf],
    progress: Arc<Progress>,
) -> io::Result<Vec<Row>> {
    let rar = mode == Mode::Pack
        && src
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("rar"));
    let app = if cfg!(test) && !rar {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("engine/7z.exe")
    } else if rar {
        PathBuf::from(r"C:\Program Files\WinRAR\Rar.exe")
    } else {
        std::env::current_exe()?
            .with_file_name("engine")
            .join("7z.exe")
    };
    let mut c = Command::new(app);
    match mode {
        Mode::Pack => {
            if src.try_exists()? {
                return Err(io::Error::other("Файл с таким именем уже существует"));
            }
            let base = files
                .first()
                .and_then(|f| f.parent())
                .ok_or(io::Error::other("Выберите файлы"))?;
            c.current_dir(base);
            if rar {
                c.args(["a", "-cfg-", "-ep1", "--"]);
            } else {
                c.args(["a", "-bsp1", "-bb1", "-sccUTF-8", "-spd", "-mmt=4", "--"]);
            }
            c.arg(src);
            for f in files {
                if f.parent() != Some(base) || f.file_name().is_none() {
                    return Err(io::Error::other("Выберите объекты из одной папки"));
                }
                c.arg(Path::new(".").join(f.file_name().unwrap()));
            }
        }
        Mode::Test => {
            c.args(["t", "-bsp1", "-bb1", "-sccUTF-8", "--"]).arg(src);
        }
        Mode::List => {
            c.args(["l", "-slt", "-ba", "-sccUTF-8", "--"]).arg(src);
        }
        Mode::Extract => {
            c.args(["x", "-bsp1", "-bb1", "-aou", "-sccUTF-8"])
                .arg(format!("-o{}", dst.display()))
                .arg("--")
                .arg(src);
        }
    }
    let mut child = c
        .creation_flags(0x08000000)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let out = child.stdout.take().unwrap();
    let err = child.stderr.take().unwrap();
    let p = progress.clone();
    let errthread = thread::spawn(move || read_log(err, &p, rar));
    let p = progress.clone();
    let reader = thread::spawn(move || {
        if mode == Mode::List {
            listing(out)
        } else {
            read_log(out, &p, rar).map(|_| vec![])
        }
    });
    let status = loop {
        if let Some(s) = child.try_wait()? {
            break s;
        }
        if progress.cancel.load(Ordering::Relaxed) {
            let _ = child.kill();
            break child.wait()?;
        }
        thread::sleep(Duration::from_millis(40))
    };
    let result = reader
        .join()
        .map_err(|_| io::Error::other("Ошибка чтения"))?;
    errthread
        .join()
        .map_err(|_| io::Error::other("Ошибка журнала"))??;
    if progress.cancel.load(Ordering::Relaxed) {
        return Err(io::Error::other("Операция отменена"));
    }
    if !status.success() {
        return Err(io::Error::other(format!(
            "Ошибка архиватора   ·   Код {}",
            status.code().unwrap_or(-1)
        )));
    }
    result
}
pub fn selftest(root: &Path) -> io::Result<()> {
    for ext in ["7z", "rar", "tar", "zip"] {
        let src = root.join(format!("test.{ext}"));
        let op = |m, d: &Path| run(m, &src, d, &[root.join("Папка")], Arc::default());
        op(Mode::Pack, root)?;
        let rows = op(Mode::List, root)?;
        if !rows.iter().any(|r| r.name.ends_with("пример.txt")) {
            return Err(io::Error::other("Пустой архив"));
        }
        op(Mode::Test, root)?;
        op(Mode::Extract, &reserve(&src)?)?;
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn bounded() {
        let mut s = Stream::default();
        for _ in 0..100000 {
            s.line("файл в архиве.txt", false)
        }
        assert!(s.log.len() <= 98304);
        s.line("  37% data", false);
        assert_eq!(s.pct, Some(37))
    }
    #[test]
    fn parse() {
        let v = listing("Path = папка\r\nAttributes = D\r\nPath = x\r\nSize = 42\r\n".as_bytes())
            .unwrap();
        assert!(v[0].folder);
        assert_eq!(v[1].bytes, 42)
    }
}
