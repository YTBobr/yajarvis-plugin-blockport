use super::*;
use std::{
    io::{BufRead, BufReader},
    os::unix::{
        fs::{PermissionsExt, chown},
        process::CommandExt,
    },
    path::PathBuf,
    process::{Command, Stdio},
};
const UID: u32 = 42167;
pub fn java(n: u64) -> Result<Command> {
    let root = std::env::current_dir()?;
    let j = root.join(format!("java{n}"));
    let exe = j.join("bin/java");
    let mut c = if runtime::arch() == "arm64" {
        let mut c = Command::new(root.join("deps/ld-musl-aarch64.so.1"));
        let d = j.display();
        c.arg(exe).env(
            "LD_LIBRARY_PATH",
            format!("{d}/lib/server:{d}/lib:{d}/../lib:{}/deps", root.display()),
        );
        c
    } else {
        Command::new(exe)
    };
    c.env("JAVA_HOME", &j)
        .env("LANG", "C.UTF-8")
        .env("PATH", "/usr/bin:/bin");
    // Never let a downloaded JVM inherit root, extra groups, or a terminal.
    unsafe {
        c.pre_exec(|| {
            if libc::geteuid() == 0
                && (libc::setgroups(0, std::ptr::null()) != 0
                    || libc::setgid(UID) != 0
                    || libc::setuid(UID) != 0)
            {
                return Err(std::io::Error::last_os_error());
            }
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
                return Err(std::io::Error::last_os_error());
            }
            libc::umask(0o077);
            Ok(())
        });
    }
    Ok(c)
}
pub fn budget(mem: u64) -> u64 {
    if mem < 624 {
        return 0;
    }
    (mem.saturating_sub(224) / 32 * 32).min(1536)
}
pub fn capacity(v: &str, mem: u64) -> u64 {
    if v == "1.12.2" && mem >= 352 && mem < 624 {
        return ((mem - 192) / 32 * 32).min(320);
    }
    budget(mem)
}
fn home(v: &str) -> PathBuf {
    Path::new("servers").join(v).join("live")
}
fn safe_dir(p: &Path) -> Result<()> {
    if !p.exists() {
        fs::create_dir(p)?
    }
    ensure!(p.symlink_metadata()?.is_dir(), "Ожидалась обычная папка");
    Ok(())
}
fn subfolder(p: &str) -> bool {
    p.is_empty()
        || (p.len() <= 500
            && p.split('/').count() <= 18
            && p.split('/')
                .all(|c| !c.is_empty() && c != "." && c != ".." && !c.contains(['\\', '\0'])))
}
pub fn files(v: &str, path: &str) -> Result<Value> {
    ensure!(subfolder(path), "Неизвестная папка");
    let mut dir = home(v);
    let mut rows = Vec::new();
    if dir.exists() {
        safe_dir(&dir)?;
        for component in path.split('/').filter(|s| !s.is_empty()) {
            dir.push(component);
            ensure!(
                dir.symlink_metadata()?.is_dir(),
                "Возможен просмотр только папок мира"
            );
        }
        for item in fs::read_dir(dir)?.take(100) {
            let e = item?;
            let t = e.file_type()?;
            if t.is_symlink() {
                continue;
            }
            rows.push(json!({"name":e.file_name().to_string_lossy(),"dir":t.is_dir(),"size":e.metadata()?.len()}))
        }
    }
    let file = fs::metadata(format!("backups/{v}.tar.gz")).ok();
    Ok(json!({"entries":rows,"backup":file.map(|m|m.len()),"ready":runtime::ready(v)}))
}
fn add_world(
    t: &mut tar::Builder<impl Write>,
    path: &Path,
    base: &Path,
    s: &Port,
    depth: u8,
) -> Result<()> {
    ensure!(depth <= 20, "Слишком много вложенных папок");
    for entry in fs::read_dir(path)? {
        s.check()?;
        let e = entry?;
        let f = e.file_type()?;
        if f.is_dir() {
            add_world(t, &e.path(), base, s, depth + 1)?
        } else if f.is_file() {
            ensure!(resources().2 > 150, "Мало места для копии");
            t.append_path_with_name(e.path(), e.path().strip_prefix(base)?)?;
        }
    }
    Ok(())
}
pub fn backup(s: &Port, v: &str) -> Result<String> {
    let base = home(v);
    let world = base.join("world");
    ensure!(
        world.symlink_metadata().is_ok_and(|m| m.is_dir()),
        "Сначала создайте мир"
    );
    fs::create_dir_all("backups")?;
    s.update("Архивация мира");
    let tmp = "backups/partial";
    let mut t = tar::Builder::new(flate2::write::GzEncoder::new(
        fs::File::create(tmp)?,
        flate2::Compression::fast(),
    ));
    let result = add_world(&mut t, &world, &base, s, 0).and_then(|_| {
        t.into_inner()?.finish()?.sync_all()?;
        Ok(())
    });
    if let Err(e) = result {
        let _ = fs::remove_file(tmp);
        return Err(e);
    }
    fs::rename(tmp, format!("backups/{v}.tar.gz"))?;
    Ok("Резервная копия готова к скачиванию".into())
}
pub fn check_party(q: &Value) -> Result<()> {
    let slots = q["players"].as_u64().unwrap_or(1);
    ensure!((1..=2).contains(&slots), "Доступно одно или два места");
    let list = q["users"]
        .as_str()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .collect::<Vec<_>>();
    ensure!(
        list.len() <= 2 && (list.len() != 2 || !list[0].eq_ignore_ascii_case(list[1])),
        "Укажите не больше двух разных ников"
    );
    if q["share"] == true {
        ensure!(
            slots == 2 && list.len() == 2 && list.iter().all(|n| player(n)),
            "Для приглашения укажите два разных ника"
        );
    }
    Ok(())
}
pub fn limit_heap(id: &str, v: &str, players: u64, cap: u64) -> u64 {
    if v != "1.12.2" {
        return cap;
    }
    match id {
        "lite" | "mini1" => cap.min(if players == 1 { 256 } else { 320 }),
        "lite2" | "mini2" | "street" => cap.min(if players == 1 { 320 } else { 384 }),
        _ => cap,
    }
}
// Vanilla 1.12.2 can discard existing animals with spawn-animals=false.
// Only change natural spawning when the console confirms the previous value.
fn minimal_mobs(lite: bool, q: &Value) -> bool {
    lite && q["lite_animals"] != true
}
fn spawning_enabled(line: &str) -> bool {
    line.ends_with("[Server thread/INFO]: doMobSpawning = true")
}
pub fn allowed_console(line: &str) -> bool {
    matches!(line, "list" | "save-all")
        || line.strip_prefix("say ").is_some_and(|text| {
            !text.trim().is_empty()
                && text.chars().count() <= 160
                && !text.chars().any(|c| c.is_control() || c == '@')
        })
}
fn config(q: &Value, ip: Ipv4Addr, small: bool) -> Result<String> {
    let mode = match q["mode"].as_str() {
        Some("creative") => "creative",
        Some("adventure") => "adventure",
        _ => "survival",
    };
    let level = if runtime::legacy(q["version"].as_str().unwrap_or("")) || q["version"] == "1.18.2"
    {
        if q["flat"] == false {
            "default"
        } else {
            "flat"
        }
    } else if q["flat"] == false {
        "minecraft:normal"
    } else {
        "minecraft:flat"
    };
    let players = q["players"].as_u64().unwrap_or(2).clamp(1, 2);
    let distance = q["view"]
        .as_u64()
        .unwrap_or(3)
        .clamp(2, if small { 4 } else { 8 });
    let difficulty = match q["difficulty"].as_str() {
        Some("normal") => "normal",
        Some("easy") => "easy",
        Some("hard") => "hard",
        _ => "peaceful",
    };
    let (mode, difficulty) = if q["version"] == "1.12.2" {
        (
            match mode {
                "creative" => "1",
                "adventure" => "2",
                _ => "0",
            },
            match difficulty {
                "easy" => "1",
                "normal" => "2",
                "hard" => "3",
                _ => "0",
            },
        )
    } else {
        (mode, difficulty)
    };
    let pvp = q["pvp"] == true;
    Ok(format!(
        "server-ip={ip}\nserver-port=25565\nlevel-name=world\nlevel-type={level}\nmax-players={players}\ngamemode={mode}\ndifficulty={difficulty}\nview-distance={distance}\nsimulation-distance=3\nspawn-protection=0\nonline-mode=true\nwhite-list=true\nenforce-whitelist=true\nenable-rcon=false\nenable-query=false\nsync-chunk-writes=true\nuse-native-transport=false\nentity-broadcast-range-percentage=50\nnetwork-compression-threshold=512\nmax-world-size=1500\npvp={pvp}\nmotd=CraftNet | Java Edition\n"
    ))
}
pub fn player(n: &str) -> bool {
    (3..=16).contains(&n.len()) && n.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_')
}
pub fn preflight(s: &Port, v: &str) -> Result<String> {
    ensure!(runtime::ready(v), "Подготовьте версию");
    ensure!(
        resources().1 >= if v == "1.12.2" { 352 } else { 440 } && resources().2 >= 250,
        "Для проверки нужно 352 МБ памяти на 1.12.2 или 440 МБ на других версиях и 250 МБ места"
    );
    let dir = home(v);
    safe_dir(&dir)?;
    let d = dir.canonicalize()?;
    let base = d.parent().unwrap();
    let n = fs::read_to_string(base.join("ready"))?.parse::<u64>()?;
    chown(&d, Some(UID), Some(UID))?;
    fs::set_permissions(&d, fs::Permissions::from_mode(0o700))?;
    if runtime::legacy(v) {
        let flag = runtime::logging(base)?;
        ensure!(
            base.join("server.jar").metadata()?.len() > 0
                && java(n)?
                    .arg(flag)
                    .args(["-Xmx80M", "-version"])
                    .current_dir(&d)
                    .output()?
                    .status
                    .success(),
            "Проверьте установку Java"
        );
        return Ok("Java запускается, файл сервера на месте, защита Log4j проверена".into());
    }
    s.update("Тест Java и серверного файла · без создания мира");
    let mut child = java(n)?
        .current_dir(&d)
        .env("HOME", &d)
        .env("TMPDIR", &d)
        .args([
            "-Xms48M",
            "-Xmx224M",
            "-XX:+UseSerialGC",
            "-XX:ActiveProcessorCount=2",
            "-XX:-UsePerfData",
            "-Djava.awt.headless=true",
            "-Djava.io.tmpdir=.",
            "-jar",
        ])
        .arg(base.join("server.jar"))
        .arg("--help")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let start = Instant::now();
    loop {
        if child.try_wait()?.is_some() {
            break;
        }
        if start.elapsed().as_secs() > 120 || s.lock().stop || resources().1 < 90 {
            let _ = child.kill();
            let _ = child.wait();
            bail!("Проверка прервана")
        }
        std::thread::sleep(Duration::from_millis(500));
    }
    let output = child.wait_with_output()?;
    let text = format!(
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
    for line in text
        .lines()
        .rev()
        .take(35)
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
    {
        s.lock().log.push_back(line.chars().take(200).collect());
    }
    ensure!(
        output.status.success() && text.contains("nogui"),
        "Проверка не прошла. См. журнал"
    );
    Ok(format!(
        "Java {n} и сервер {v} отвечают. Мир не запускался."
    ))
}
pub fn run(s: &Port, v: &str, q: &Value) -> Result<String> {
    let ip = local()?;
    let (total, mem, free) = resources();
    check_party(q)?;
    let cap = limit_heap(
        station().id,
        v,
        q["players"].as_u64().unwrap_or(1),
        capacity(v, mem),
    );
    let minimum = if v == "1.12.2" { 160 } else { 320 };
    let compact = mem < 624;
    let lite = v == "1.12.2" && (q["lite"] == true || compact);
    let minimal = minimal_mobs(lite, q);
    let cap = if lite {
        cap.min(if q["players"] == 2 { 320 } else { 192 })
    } else {
        cap
    };
    if compact && v == "1.12.2" {
        ensure!(
            q["flat"] != false
                && q["players"].as_u64().unwrap_or(1) == 1
                && q["view"].as_u64().unwrap_or(3) == 2,
            "Для экономного запуска нажмите 01. Нужен плоский мир, один игрок и два чанка."
        );
    }
    ensure!(free >= 360, "Нужно минимум 360 МБ свободного места");
    ensure!(
        cap >= minimum,
        "Недостаточно памяти. Нужно 352 МБ для 1.12.2 или 624 МБ для остальных версий."
    );
    let heap = q["heap"]
        .as_u64()
        .filter(|v| *v > 0)
        .unwrap_or(cap)
        .clamp(minimum, cap);
    let users = q["users"]
        .as_str()
        .unwrap_or("")
        .split(',')
        .map(str::trim)
        .filter(|n| !n.is_empty())
        .collect::<Vec<_>>();
    ensure!(
        (q["private_test"] == true || !users.is_empty())
            && users.len() <= 2
            && users.iter().all(|u| player(u)),
        "Укажите один или два ника Java Edition через запятую"
    );
    let dir = home(v);
    safe_dir(&dir)?;
    let n = fs::read_to_string(dir.parent().unwrap().join("ready"))?.parse::<u64>()?;
    let jar = dir.parent().unwrap().join("server.jar").canonicalize()?;
    let dir = dir.canonicalize()?;
    let tmp = dir.parent().unwrap().join("config.tmp");
    for (name, data) in [
        ("server.properties", {
            let mut profile = q.clone();
            if lite {
                profile["difficulty"] = json!("peaceful");
                profile["view"] = json!(2);
            }
            let mut props = config(&profile, ip, total < 1400)?;
            if q["flat"] != false && runtime::legacy(v) {
                props.push_str("generate-structures=false\n");
            } else if q["flat"] != false {
                props.push_str("generate-structures=false\ngenerator-settings={\"layers\":[{\"block\":\"minecraft:bedrock\",\"height\":1},{\"block\":\"minecraft:dirt\",\"height\":2},{\"block\":\"minecraft:grass_block\",\"height\":1}],\"biome\":\"minecraft:plains\",\"structures\":{\"structures\":{}}}\n");
            }
            if lite {
                props = props.replace(
                    "network-compression-threshold=512",
                    "network-compression-threshold=1024",
                );
                props.push_str("snooper-enabled=false\nspawn-monsters=false\n");
            }
            props
        }),
        ("eula.txt", "eula=true\n".to_owned()),
        ("whitelist.json", "[]".to_owned()),
    ] {
        fs::write(&tmp, data)?;
        chown(&tmp, Some(UID), Some(UID))?;
        fs::rename(&tmp, dir.join(name))?;
    }
    chown(&dir, Some(UID), Some(UID))?;
    fs::set_permissions(&dir, fs::Permissions::from_mode(0o700))?;
    s.check()?;
    let mut c = java(n)?;

    if runtime::legacy(v) {
        c.arg(runtime::logging(dir.parent().unwrap())?);
    }
    if runtime::arch() == "arm64" {
        c.arg("-XX:TieredStopAtLevel=1");
    }
    c.current_dir(&dir)
        .env("HOME", &dir)
        .env("TMPDIR", &dir)
        .args([
            if lite { "-Xms48M" } else { "-Xms96M" },
            &format!("-Xmx{heap}M"),
            "-XX:+UseSerialGC",
            "-XX:ActiveProcessorCount=2",
            "-XX:ReservedCodeCacheSize=32m",
            if lite {
                "-XX:MaxNewSize=32m"
            } else {
                "-XX:MaxNewSize=48m"
            },
            if lite {
                "-XX:MaxDirectMemorySize=32m"
            } else {
                "-XX:MaxDirectMemorySize=64m"
            },
            "-XX:+ExitOnOutOfMemoryError",
            "-XX:-UsePerfData",
            "-Djava.awt.headless=true",
            "-Djava.io.tmpdir=.",
            "-Dfile.encoding=UTF-8",
            "-Dlog4j2.formatMsgNoLookups=true",
            "-jar",
        ])
        .arg(jar)
        .arg("nogui")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    let mut proc = c.spawn().context("Не удалось запустить Java")?;
    let mut stdin = proc.stdin.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel::<String>();
    let initial = tx.clone();
    let reader = |reader: Box<dyn Read + Send>| {
        let s = s.clone();
        let tx = tx.clone();
        std::thread::spawn(move || {
            for line in BufReader::new(reader).lines().map_while(Result::ok) {
                if line.contains("Done (") && line.contains("For help") {
                    let _ = tx.send("@ready".into());
                } else if spawning_enabled(&line) {
                    let _ = tx.send("@spawning".into());
                }
                let mut m = s.lock();
                if m.log.len() >= 60 {
                    m.log.pop_front();
                }
                m.log.push_back(line.chars().take(250).collect());
            }
        })
    };
    reader(Box::new(proc.stdout.take().unwrap()));
    reader(Box::new(proc.stderr.take().unwrap()));
    let start = Instant::now();
    {
        let mut m = s.lock();
        m.cmd = Some(initial);
        m.phase = "starting".into();
        m.since = Some(start);
        m.msg = format!("Подготовка мира · {heap} МБ Java");
    }
    let mut heartbeat = None;
    let mut reason = None;
    let mut stopping = None;
    let mut low = 0;
    let mut ready = false;
    let restore = dir.parent().unwrap().join("restore-mob-spawning");
    let mut changed = v == "1.12.2" && restore.is_file();
    let mut restore_sent = false;
    let mut queried = false;
    loop {
        if let Some(code) = proc.try_wait()? {
            if restore_sent && stopping.is_some() && code.success() {
                let _ = fs::remove_file(&restore);
            }
            if let Some(msg) = reason {
                return Ok(msg);
            }
            if stopping.is_some() && code.success() {
                return Ok("Сервер остановлен, мир сохранён".into());
            }
            return Ok(format!("Java завершилась ({code}). Проверьте журнал."));
        }
        if heartbeat.is_none_or(|t: Instant| t.elapsed().as_secs() >= 8) {
            let _ = fs::write("playing", "1");
            heartbeat = Some(Instant::now());
        }
        let rss = fs::read_to_string(format!("/proc/{}/status", proc.id()))
            .unwrap_or_default()
            .lines()
            .find(|l| l.starts_with("VmRSS:"))
            .and_then(|l| l.split_whitespace().nth(1)?.parse::<u64>().ok())
            .unwrap_or(0)
            / 1024;
        s.lock().rss = rss;
        let (_, free, disk) = resources();
        low = if free < 92 { low + 1 } else { 0 };
        if stopping.is_none() {
            if disk < 128 {
                reason = Some("Остановка для защиты диска. Осталось меньше 128 МБ.".into());
            } else if low >= 3 || free < 54 {
                reason = Some("Мало ОЗУ. Сервер остановлен для защиты Станции.".into());
            } else if !ready && start.elapsed().as_secs() > 420 {
                reason = Some("Мир не запустился за 7 минут. Проверьте журнал.".into());
            }
            if reason.is_some() || s.lock().stop {
                s.lock().friend.close();
                if ready && changed {
                    restore_sent = writeln!(stdin, "gamerule doMobSpawning true").is_ok();
                }
                let _ = writeln!(stdin, "stop");
                stopping = Some(Instant::now());
                s.lock().phase = "stopping".into();
            }
        }
        if stopping.is_some_and(|t| t.elapsed().as_secs() > 75) {
            let _ = proc.kill();
            let _ = proc.wait();
            bail!("Java не ответила на stop. Проверьте сохранность мира.")
        }
        match rx.recv_timeout(Duration::from_secs(1)) {
            Ok(line) if stopping.is_none() && line == "@ready" && !ready => {
                ready = true;
                if changed {
                    // Recover a Lite session interrupted before its normal shutdown.
                    let _ = writeln!(stdin, "gamerule doMobSpawning {}", !minimal);
                } else if minimal {
                    queried = writeln!(stdin, "gamerule doMobSpawning").is_ok();
                }
                for u in &users {
                    let _ = writeln!(stdin, "whitelist add {u}");
                }
                let mut m = s.lock();
                m.phase = "online".into();
                m.msg = "Сервер запущен. Проверьте добавление ников в журнале.".into();
                drop(m);
                if q["share"] == true {
                    if let Err(e) = friend::start(s) {
                        let mut m = s.lock();
                        m.log.push_back(format!("Tailscale · {e}"));
                        m.msg = e.to_string();
                    }
                }
            }
            Ok(line) if stopping.is_none() && queried && line == "@spawning" => {
                queried = false;
                if fs::write(&restore, "true").is_ok() {
                    changed = true;
                    let _ = writeln!(stdin, "gamerule doMobSpawning false");
                }
            }
            Ok(line) if ready && stopping.is_none() && allowed_console(&line) => {
                let _ = writeln!(stdin, "{line}");
            }
            _ => {}
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn lite_spawn_and_chat() {
        assert!(minimal_mobs(true, &json!({})));
        assert!(!minimal_mobs(true, &json!({"lite_animals": true})));
        assert!(!minimal_mobs(false, &json!({})));
        assert!(spawning_enabled(
            "[17:50:01] [Server thread/INFO]: doMobSpawning = true"
        ));
        assert!(!spawning_enabled(
            "[17:50:01] [Server thread/INFO]: doMobSpawning = false"
        ));
        assert!(!spawning_enabled(
            "[Server thread/INFO]: <Alex> doMobSpawning = true"
        ));
        assert!(allowed_console("say Привет, друг!"));
        for line in ["say ", "say @a", "say a\nop user", "stop", "op user"] {
            assert!(!allowed_console(line));
        }
    }
    #[test]
    fn party_limits() {
        for n in [0, 3, 8, 99] {
            assert!(check_party(&json!({"players":n})).is_err())
        }
        assert!(check_party(&json!({"players":2,"users":"Alex,Steve","share":true})).is_ok());
        assert!(check_party(&json!({"players":2,"users":"Alex,alex"})).is_err());
        assert!(check_party(&json!({"players":2,"users":"Alex,Bob,Ted"})).is_err());
        assert_eq!(limit_heap("lite", "1.12.2", 1, 500), 256);
        assert_eq!(limit_heap("lite2", "1.12.2", 2, 500), 384);
        assert_eq!(limit_heap("lite", "1.12.2", 1, 192), 192);
        assert!(
            config(&json!({"players":99}), Ipv4Addr::LOCALHOST, false)
                .unwrap()
                .contains("max-players=2")
        );
    }
    #[test]
    fn limits() {
        assert!(subfolder("world/region"));
        for bad in ["../", "/etc", "x/../../a", "a//b", "..", "hello/./sub"] {
            assert!(!subfolder(bad));
        }
        assert_eq!(budget(100), 0);
        assert_eq!(capacity("1.12.2", 351), 0);
        assert_eq!(capacity("1.12.2", 352), 160);
        assert_eq!(capacity("1.12.2", 384), 192);
        assert_eq!(capacity("1.16.5", 500), 0);
        assert_eq!(capacity("1.12.2", 512), 320);
        assert_eq!(budget(624), 384);
        assert_eq!(budget(16000), 1536);
        assert!(player("Nick_1"));
        assert!(!player("Bob\nop Bob"));
        assert!(!player(""));
    }
    #[test]
    fn light_profile() {
        let p = config(
            &json!({"version":"1.12.2","players":1,"view":2}),
            Ipv4Addr::LOCALHOST,
            true,
        )
        .unwrap();
        for line in [
            "gamemode=0",
            "difficulty=0",
            "level-type=flat",
            "max-players=1",
            "view-distance=2",
            "white-list=true",
        ] {
            assert!(p.lines().any(|l| l == line))
        }
    }
    #[test]
    fn defaults() {
        let p = config(
            &json!({"players":99,"view":99,"mode":"a\nop"}),
            Ipv4Addr::LOCALHOST,
            true,
        )
        .unwrap();
        for key in [
            "max-players=2",
            "online-mode=true",
            "view-distance=4",
            "white-list=true",
            "enable-rcon=false",
            "level-type=minecraft:flat",
        ] {
            assert!(p.contains(key))
        }
    }
}
