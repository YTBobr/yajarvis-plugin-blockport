use super::*;
use flate2::read::MultiGzDecoder;
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::os::unix::fs::PermissionsExt;
const INDEX: &str = "https://piston-meta.mojang.com/mc/game/version_manifest_v2.json";
pub fn arch() -> &'static str {
    if cfg!(target_arch = "arm") {
        "armv7"
    } else {
        "arm64"
    }
}
const SAFE: &str = "29534615b561487bccd3f2ec859b172bc642096cef4f8606754ead7eca5050dd";
pub fn legacy(v: &str) -> bool {
    matches!(v, "1.12.2" | "1.15.2" | "1.16.5")
}
pub fn logging(base: &Path) -> Result<String> {
    let path = base.join("log4j-safe.xml");
    ensure!(
        format!("{:x}", Sha256::digest(fs::read(&path)?)) == SAFE,
        "Повторите подготовку версии для защиты Log4j"
    );
    Ok(format!("-Dlog4j.configurationFile={}", path.display()))
}
pub fn valid_version(v: &str) -> bool {
    valid(v)
}
fn valid(v: &str) -> bool {
    if legacy(v) {
        return true;
    }
    if v.len() > 20 || !v.bytes().all(|c| c.is_ascii_digit() || c == b'.') {
        return false;
    }
    let Ok(p) = v
        .split('.')
        .map(str::parse::<u16>)
        .collect::<std::result::Result<Vec<_>, _>>()
    else {
        return false;
    };
    matches!(
        p.as_slice(),
        [1, 18, 2..=65535] | [1, 19..=65535, ..] | [26..=65535, _, ..]
    ) && p.len() <= 3
}
pub fn id(q: &Value) -> Result<&str> {
    let v = q["version"].as_str().unwrap_or("");
    ensure!(valid(v), "Выберите поддерживаемый релиз Java Edition");
    Ok(v)
}
pub fn ready(v: &str) -> bool {
    valid(v) && Path::new(&format!("servers/{v}/ready")).is_file()
}
pub fn installed() -> Vec<String> {
    fs::read_dir("servers")
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|f| f.file_name().into_string().ok())
        .filter(|v| ready(v))
        .collect()
}
fn client(seconds: u64) -> Result<reqwest::blocking::Client> {
    Ok(reqwest::blocking::Client::builder()
        .user_agent("CraftNet/2.5 (github.com/YTBobr/yajarvis-plugin-blockport)")
        .https_only(true)
        .redirect(reqwest::redirect::Policy::none())
        .connect_timeout(Duration::from_secs(14))
        .timeout(Duration::from_secs(seconds))
        .build()?)
}
fn metadata(url: &str) -> Result<Value> {
    ensure!(
        url.starts_with("https://piston-meta.mojang.com/"),
        "Неизвестный источник версий"
    );
    let mut bytes = Vec::new();
    client(25)?
        .get(url)
        .send()?
        .error_for_status()?
        .take(5_000_000)
        .read_to_end(&mut bytes)?;
    Ok(serde_json::from_slice(&bytes)?)
}
fn index() -> Result<Value> {
    if let Ok(d) = fs::read("versions.json")
        && let Ok(v) = serde_json::from_slice(&d)
    {
        return Ok(v);
    }
    Ok(serde_json::from_str(include_str!("versions.json"))?)
}
fn entries(m: &Value) -> impl Iterator<Item = &Value> {
    m["versions"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|v| v["type"] == "release" && v["id"].as_str().is_some_and(valid))
}
pub fn catalog() -> Result<Value> {
    let m = index()?;
    let versions = entries(&m)
        .filter_map(|r| r["id"].as_str())
        .filter(|v| {
            arch() == "arm64"
                || legacy(v)
                || match v.split('.').collect::<Vec<_>>().as_slice() {
                    ["1", "18" | "19", ..] | ["1", "20"] => true,
                    ["1", "20", p] => p.parse::<u16>().is_ok_and(|n| n <= 4),
                    _ => false,
                }
        })
        .collect::<Vec<_>>();
    Ok(json!({"versions":versions}))
}
pub fn refresh() -> Result<String> {
    let data = metadata(INDEX)?;
    ensure!(entries(&data).count() > 10, "Неполный список Mojang");
    fs::write("versions.tmp", serde_json::to_vec(&data)?)?;
    fs::rename("versions.tmp", "versions.json")?;
    Ok("Каталог обновлён".into())
}
pub fn fetch(s: &Port, url: &str, hash: &str, label: &str) -> Result<std::path::PathBuf> {
    ensure!(
        matches!(hash.len(), 40 | 64) && hash.bytes().all(|b| b.is_ascii_hexdigit()),
        "Нет контрольной суммы"
    );
    ensure!(
        [
            "https://launcher.mojang.com/v1/objects/",
            "https://piston-data.mojang.com/",
            "https://cdn.azul.com/zulu/bin/",
            "https://meta.fabricmc.net/",
            "https://fill-data.papermc.io/",
            "https://dl-cdn.alpinelinux.org/"
        ]
        .iter()
        .any(|a| url.starts_with(a)),
        "Этот источник загрузки не поддерживается"
    );
    fs::create_dir_all("cache")?;
    let file = std::path::PathBuf::from("cache").join(hash);
    s.check()?;
    s.update(&format!("{label} · подключение"));
    for attempt in 0..2 {
        let mut h1 = Sha1::new();
        let mut h2 = Sha256::new();
        let mut out = None;
        let mut input: Box<dyn Read> = if file.is_file() {
            Box::new(fs::File::open(&file)?)
        } else {
            out = Some(fs::File::create("cache/partial")?);
            Box::new(client(600)?.get(url).send()?.error_for_status()?)
        };
        let mut total = 0usize;
        let mut buf = [0u8; 65536];
        loop {
            s.check()?;
            let n = input.read(&mut buf)?;
            if n == 0 {
                break;
            }
            total += n;
            ensure!(total < 180 * 1024 * 1024, "Файл слишком большой");
            if hash.len() == 40 {
                h1.update(&buf[..n]);
            } else {
                h2.update(&buf[..n]);
            }
            if let Some(o) = &mut out {
                o.write_all(&buf[..n])?
            }
            s.update(&format!("{} · {} МБ", label, total / 1048576));
        }
        let actual = if hash.len() == 40 {
            format!("{:x}", h1.finalize())
        } else {
            format!("{:x}", h2.finalize())
        };
        if actual == hash {
            if out.is_some() {
                drop(out);
                fs::rename("cache/partial", &file)?
            }
            return Ok(file);
        }
        if file.is_file() && attempt == 0 {
            fs::remove_file(&file)?;
            continue;
        }
        bail!("Не совпала контрольная сумма. Запуск отменён.")
    }
    bail!("Ошибка загрузки")
}
fn install_java(s: &Port, n: u64) -> Result<()> {
    let base = format!("java{n}");
    let all: Value = serde_json::from_str(include_str!("runtime.json"))?;
    let package = |key: &str, title: &str| -> Result<_> {
        let p = &all[key];
        let url = p[0]
            .as_str()
            .context("Нет совместимой Java для этой архитектуры")?;
        fetch(s, url, p[1].as_str().context("Нет суммы Java")?, title)
    };
    if arch() == "arm64" && !Path::new("deps/complete").exists() {
        fs::create_dir_all("deps")?;
        for (k, name) in [
            ("musl", "ld-musl-aarch64.so.1"),
            ("libgcc", "libgcc_s.so.1"),
            ("libstdc++", "libstdc++.so.6"),
            ("zlib", "libz.so.1"),
        ] {
            let source = package(k, "Библиотеки Alpine")?;
            let mut t = tar::Archive::new(MultiGzDecoder::new(fs::File::open(&source)?));
            t.set_ignore_zeros(true);
            let mut found = false;
            for item in t.entries()? {
                let mut e = item?;
                if e.header().entry_type().is_file()
                    && e.path()?
                        .file_name()
                        .is_some_and(|x| x.to_string_lossy().starts_with(name))
                {
                    let dest = Path::new("deps").join(name);
                    std::io::copy(&mut e, &mut fs::File::create(&dest)?)?;
                    fs::set_permissions(dest, fs::Permissions::from_mode(0o755))?;
                    found = true;
                    break;
                }
            }
            ensure!(found, "Не найдена библиотека {name}");
        }
        fs::write("deps/complete", "1")?;
    }
    if !Path::new(&base).join("bin/java").exists() {
        let source = package(&format!("{}{n}", arch()), &format!("Java {n}"))?;
        s.update("Распаковка Java");
        let temp = Path::new("java-stage");
        if temp.exists() {
            fs::remove_dir_all(temp)?
        }
        fs::create_dir(temp)?;
        let mut t = tar::Archive::new(MultiGzDecoder::new(fs::File::open(&source)?));
        t.unpack(temp)?;
        let dir = fs::read_dir(temp)?
            .next()
            .context("Пустой архив Java")??
            .path();
        ensure!(dir.join("bin/java").is_file(), "Некорректная Java");
        fs::rename(dir, &base)?;
        let _ = fs::remove_file(source);
    }
    s.update("Проверяю Java на Станции");
    let output = server::java(n)?
        .arg("-Xmx80M")
        .arg("-version")
        .output()
        .context("Не удалось запустить Java на этой прошивке")?;
    ensure!(
        output.status.success(),
        "Java не прошла проверку. {}",
        String::from_utf8_lossy(&output.stderr)
            .chars()
            .take(130)
            .collect::<String>()
    );
    Ok(())
}
pub fn prepare(s: &Port, v: &str) -> Result<String> {
    ensure!(
        resources().2 > 520,
        "Для установки освободите хотя бы 520 МБ"
    );
    let dir = Path::new("servers").join(v);
    fs::create_dir_all(&dir)?;
    let m = index()?;
    let entry = entries(&m)
        .find(|e| e["id"] == v)
        .context("Нет в каталоге Mojang")?;
    s.update("Получаю описание версии");
    let data = metadata(entry["url"].as_str().context("Нет адреса версии")?)?;
    ensure!(data["id"] == v, "Ошибка версии");
    let n = if legacy(v) {
        let xml = fetch(
            s,
            "https://launcher.mojang.com/v1/objects/02937d122c86ce73319ef9975b58896fc1b491d1/log4j2_112-116.xml",
            SAFE,
            "Защита Log4j · Mojang",
        )?;
        fs::rename(xml, dir.join("log4j-safe.xml"))?;
        17
    } else {
        data["javaVersion"]["majorVersion"]
            .as_u64()
            .context("Неизвестная версия Java")?
    };
    ensure!(
        matches!(n, 17 | 21 | 25),
        "Нужна ещё не поддерживаемая Java {n}"
    );
    install_java(s, n)?;
    let obj = &data["downloads"]["server"];
    let file = fetch(
        s,
        obj["url"].as_str().context("Нет серверного файла")?,
        obj["sha1"].as_str().context("Нет хеша Mojang")?,
        "Сервер Mojang",
    )?;
    s.check()?;
    fs::rename(file, dir.join("server.jar"))?;
    fs::write(dir.join("ready"), n.to_string())?;
    Ok(format!("{v} · Java {n} проверена. Можно запускать"))
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn paths() {
        for v in [
            "",
            "../1",
            "1.18.1",
            "1.20/1",
            "1..2",
            "1.20.1.jar",
            "1.21;ls",
        ] {
            assert!(!valid(v))
        }
        assert!(
            valid("1.15.2")
                && valid("1.12.2")
                && valid("1.16.5")
                && valid("1.18.2")
                && valid("26.1")
        );
    }
    #[test]
    fn list() {
        assert!(catalog().unwrap()["versions"].as_array().unwrap().len() > 10);
    }
}

// Only managed downloads can be removed. Never descend into live or backups.
pub fn remove_downloads(root: &Path, v: &str, cleanup: bool) -> Result<String> {
    ensure!(valid(v), "Неверная версия");
    let servers = root.join("servers");
    let dir = servers.join(v);
    for p in [&servers, &dir] {
        ensure!(p.symlink_metadata()?.is_dir(), "Ожидалась папка версии");
    }
    let major = fs::read_to_string(dir.join("ready"))?;
    ensure!(
        matches!(major.as_str(), "17" | "21" | "25"),
        "Неизвестный пакет Java"
    );
    let mut shared = false;
    let mut other = false;
    for f in fs::read_dir(&servers)? {
        let f = f?;
        if f.path() == dir || !f.path().join("ready").exists() {
            continue;
        }
        other = true;
        if fs::read_to_string(f.path().join("ready"))? == major {
            shared = true
        }
    }
    for name in ["ready", "server.jar", "log4j-safe.xml"] {
        let p = dir.join(name);
        if p.try_exists()? {
            fs::remove_file(p)?
        }
    }
    if cleanup {
        let cache = root.join("cache");
        if cache.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            for f in fs::read_dir(cache)? {
                let f = f?;
                let name = f.file_name();
                let n = name.to_string_lossy();
                if f.file_type()?.is_file()
                    && (n == "partial"
                        || matches!(n.len(), 40 | 64) && n.bytes().all(|c| c.is_ascii_hexdigit()))
                {
                    fs::remove_file(f.path())?
                }
            }
        }
        let java = root.join(format!("java{major}"));
        if !shared && java.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            fs::remove_dir_all(java)?
        }
        let deps = root.join("deps");
        if !other && deps.symlink_metadata().is_ok_and(|m| m.is_dir()) {
            fs::remove_dir_all(deps)?
        }
    }
    let note = if cleanup && shared {
        " Общая Java нужна другой версии."
    } else {
        ""
    };
    Ok(format!(
        "Файлы сервера {v} удалены. Мир и копии сохранены.{note}"
    ))
}
#[cfg(test)]
mod cleanup_tests {
    use super::*;
    #[test]
    fn cleanup_preserves_world() {
        let root = std::env::temp_dir().join(format!("craftnet-check-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        for v in ["1.12.2", "1.18.2"] {
            let d = root.join("servers").join(v);
            fs::create_dir_all(d.join("live/world")).unwrap();
            for n in ["live/world/level.dat", "server.jar", "ready"] {
                fs::write(d.join(n), "17").unwrap();
            }
        }
        for name in ["java17", "deps", "backups", "cache"] {
            fs::create_dir(root.join(name)).unwrap();
        }
        assert!(remove_downloads(&root, "../", true).is_err());
        remove_downloads(&root, "1.12.2", true).unwrap();
        assert!(root.join("java17").exists() && !root.join("servers/1.12.2/server.jar").exists());
        remove_downloads(&root, "1.18.2", true).unwrap();
        assert!(!root.join("java17").exists() && !root.join("deps").exists());
        assert!(
            root.join("servers/1.12.2/live/world/level.dat").exists()
                && root.join("backups").exists()
        );
        fs::remove_dir_all(root).unwrap();
    }
}
