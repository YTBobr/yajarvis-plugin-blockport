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
            // Only the child changes priority. Keep the system audio scheduler responsive.
            libc::setpriority(libc::PRIO_PROCESS, 0, -3);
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
    root(v).join(profile(v))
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
pub fn allowed_console(line: &str) -> bool {
    !line.trim().is_empty() && line.chars().count() <= 200 && !line.chars().any(|c| c.is_control())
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
            base.join(engine(v)).metadata()?.len() > 0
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
        .arg(base.join(engine(v)))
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
    let jar = dir.parent().unwrap().join(engine(v)).canonicalize()?;
    let dir = dir.canonicalize()?;
    let tmp = dir.parent().unwrap().join("config.tmp");
    for (name, data) in [
        ("server.properties", {
            let mut props = config(q, ip, total < 1400)?;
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
                props.push_str("snooper-enabled=false\n");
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
            if std::thread::available_parallelism().is_ok_and(|n| n.get() >= 4) {
                "-XX:ActiveProcessorCount=3"
            } else {
                "-XX:ActiveProcessorCount=2"
            },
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
    loop {
        if let Some(code) = proc.try_wait()? {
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
                if q["private_test"] != true && !users.is_empty() {
                    let mut last = json!({});
                    for key in [
                        "version",
                        "players",
                        "users",
                        "view",
                        "lite",
                        "flat",
                        "mode",
                        "difficulty",
                        "pvp",
                        "heap",
                    ] {
                        last[key] = q[key].clone();
                    }
                    if fs::write("launch.tmp", last.to_string()).is_ok() {
                        let _ = fs::rename("launch.tmp", "last-launch.json");
                    }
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
    fn lite_keeps_mobs_and_chat() {
        let p = config(
            &json!({"version":"1.12.2","lite":true,"difficulty":"hard"}),
            Ipv4Addr::LOCALHOST,
            true,
        )
        .unwrap();
        assert!(
            p.contains("difficulty=3")
                && !p.contains("spawn-monsters=")
                && !p.contains("spawn-animals=")
        );
        assert!(allowed_console("say Hello") && !allowed_console("say test\nstop"));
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

fn root(v: &str) -> PathBuf {
    Path::new("servers").join(v)
}
fn profile(v: &str) -> String {
    fs::read_to_string(root(v).join("active"))
        .ok()
        .filter(|x| matches!(x.as_str(), "paper" | "fabric" | "map"))
        .unwrap_or("live".into())
}
fn engine(v: &str) -> &'static str {
    match profile(v).as_str() {
        "paper" => "paper.jar",
        "fabric" => "fabric.jar",
        _ => "server.jar",
    }
}
fn addon_dir(v: &str) -> Result<PathBuf> {
    let sub = match profile(v).as_str() {
        "paper" => "plugins",
        "fabric" => "mods",
        _ => bail!("Выберите Paper или Fabric"),
    };
    let path = home(v);
    safe_dir(&path)?;
    let d = path.join(sub);
    safe_dir(&d)?;
    chown(&d, Some(UID), Some(UID))?;
    Ok(d)
}
fn slug(x: &str) -> bool {
    !x.is_empty()
        && x.len() <= 64
        && x.bytes()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'-' | b'_'))
}
pub fn inventory(v: &str) -> Result<Value> {
    let mut files = vec![];
    if matches!(profile(v).as_str(), "fabric" | "paper") {
        for f in fs::read_dir(home(v).join(if profile(v) == "paper" {
            "plugins"
        } else {
            "mods"
        }))
        .into_iter()
        .flatten()
        .flatten()
        {
            let name = f.file_name().to_string_lossy().to_string();
            if name.starts_with("cn-") && name.ends_with(".jar") {
                files.push(name)
            }
        }
    }
    files.sort();
    Ok(
        json!({"active":profile(v),"files":files,"map":root(v).join("map/world/level.dat").is_file(),"ready":runtime::ready(v)}),
    )
}
pub fn library(s: &Port, v: &str, q: &Value) -> Result<Value> {
    ensure!(runtime::ready(v), "Подготовьте версию на вкладке сервера");
    let base = root(v);
    let active = profile(v);
    let action = q["action"].as_str().unwrap_or("");
    let mut next = active.clone();
    match action {
        "switch" => {
            next = q["target"].as_str().unwrap_or("").into();
            match next.as_str() {
                "live" => {}
                "map" => ensure!(base.join("map/world/level.dat").is_file(), "Загрузите ZIP"),
                "paper" | "fabric" => {
                    ensure!(v == "1.18.2", "Ядра доступны для 1.18.2");
                    let (url, hash) = if next == "paper" {
                        (
                            "https://fill-data.papermc.io/v1/objects/0578f18f4d632b494b468ec56b3b414b5b56fea087ee7d39cf6dcdf4c9d01f05/paper-1.18.2-388.jar",
                            "0578f18f4d632b494b468ec56b3b414b5b56fea087ee7d39cf6dcdf4c9d01f05",
                        )
                    } else {
                        (
                            "https://meta.fabricmc.net/v2/versions/loader/1.18.2/0.16.14/1.0.3/server/jar",
                            "00bb5ba31240969b57f755abbbc92a0d296332083e1c51be7db52e919bf4c1ce",
                        )
                    };
                    ensure!(resources().2 > 520, "Нужно 520 МБ места");
                    let src = runtime::fetch(s, url, hash, &next)?;
                    fs::copy(src, base.join("engine.tmp"))?;
                    fs::rename(base.join("engine.tmp"), base.join(format!("{next}.jar")))?;
                    let dir = base.join(&next);
                    safe_dir(&dir)?;
                    if next == "fabric" {
                        let dest = dir.join("server.jar");
                        if !dest.exists() && !dest.is_symlink() {
                            fs::copy(base.join("server.jar"), dest)?;
                        }
                    }
                }
                _ => bail!("Нет такого профиля"),
            }
        }
        "install" | "uninstall" => {
            let id = q["project"].as_str().unwrap_or("");
            ensure!(
                slug(id) && q["loader"] == active && q["game"] == v,
                "Проверьте версию и ядро"
            );
            let target = addon_dir(v)?.join(format!("cn-{id}.jar"));
            if action == "install" {
                ensure!(resources().2 > 450, "Мало места");
                let (_, bytes) = mod_download(q)?;
                let tmp = base.join("addon.tmp");
                fs::write(&tmp, bytes)?;
                fs::rename(tmp, target)?;
            } else {
                fs::remove_file(target)?;
            }
        }
        "chunk" => {
            let path = base.join("upload.zip");
            let off = q["offset"].as_u64().context("Нет позиции")?;
            let data = q["data"].as_str().unwrap_or("");
            ensure!(
                resources().2 > 510
                    && off <= 67108864
                    && off + data.len() as u64 / 2 <= 67108864
                    && data.len() % 2 == 0
                    && data.is_ascii(),
                "Лимит ZIP 64 МБ, нужно 510 МБ места"
            );
            let buf = (0..data.len())
                .step_by(2)
                .map(|i| u8::from_str_radix(&data[i..i + 2], 16))
                .collect::<std::result::Result<Vec<_>, _>>()?;
            let mut f = if off == 0 {
                fs::File::create(path)?
            } else {
                fs::OpenOptions::new().append(true).open(path)?
            };
            ensure!(f.metadata()?.len() == off, "Повторите передачу");
            f.write_all(&buf)?;
            return Ok(json!({"ok":true}));
        }
        "import" => {
            ensure!(
                !base.join("map").exists(),
                "Карта уже установлена. Сначала сохраните её и удалите из библиотеки."
            );
            let path = base.join("upload.zip");
            let stage = base.join("map-stage");
            if stage.exists() {
                fs::remove_dir_all(&stage)?;
            }
            let result = unpack(&path, &stage);
            let _ = fs::remove_file(path);
            if let Err(e) = result {
                let _ = fs::remove_dir_all(stage);
                return Err(e);
            }
            fs::rename(stage, base.join("map"))?;
            next = "map".into();
        }
        "delete-map" => {
            ensure!(
                active != "map" && q["confirm"] == v,
                "Сначала вернитесь к Vanilla"
            );
            fs::remove_dir_all(base.join("map"))?;
        }
        _ => bail!("Неизвестное действие"),
    }
    if active != next {
        fs::write(base.join("active.tmp"), next)?;
        fs::rename(base.join("active.tmp"), base.join("active"))?;
    }
    inventory(v)
}
fn map_file(name: &str) -> bool {
    if name == "level.dat" {
        return true;
    }
    let Some((folder, file)) = name.rsplit_once('/') else {
        return false;
    };
    let folder = folder
        .strip_prefix("DIM-1/")
        .or_else(|| folder.strip_prefix("DIM1/"))
        .unwrap_or(folder);
    matches!(folder, "region" | "entities" | "poi")
        && file.starts_with("r.")
        && file.ends_with(".mca")
        && file
            .bytes()
            .all(|x| x.is_ascii_alphanumeric() || matches!(x, b'.' | b'-'))
}
fn unpack(path: &Path, stage: &Path) -> Result<()> {
    let mut zip = zip::ZipArchive::new(fs::File::open(path)?).context("Нужен ZIP Java Edition")?;
    ensure!(zip.len() <= 4096, "Слишком много файлов");
    let roots = zip
        .file_names()
        .filter(|x| *x == "level.dat" || x.ends_with("/level.dat"))
        .map(|x| x.trim_end_matches("level.dat").to_owned())
        .collect::<Vec<_>>();
    ensure!(
        roots.len() == 1,
        "В архиве нужен ровно один мир с level.dat"
    );
    let world = stage.join("world");
    fs::create_dir_all(&world)?;
    let mut left = 128 * 1024 * 1024u64;
    let mut region = false;
    for i in 0..zip.len() {
        let mut f = zip.by_index(i)?;
        let Some(name) = f.name().strip_prefix(&roots[0]) else {
            continue;
        };
        if !map_file(name) {
            continue;
        }
        ensure!(f.size() <= left, "Карта больше 128 МБ");
        let out = world.join(name);
        let parent = out.parent().unwrap();
        fs::create_dir_all(parent)?;
        for d in parent.ancestors().take_while(|d| *d != stage) {
            chown(d, Some(UID), Some(UID))?;
        }
        let mut dest = fs::File::create_new(&out)?;
        let len = std::io::copy(&mut (&mut f).take(left + 1), &mut dest)?;
        ensure!(len == f.size() && len <= left, "Ошибка размера");
        left -= len;
        chown(&out, Some(UID), Some(UID))?;
        region |= out.starts_with(world.join("region")) && len >= 8192;
    }
    ensure!(
        region && {
            let mut header = [0u8; 2];
            fs::File::open(world.join("level.dat"))?.read_exact(&mut header)?;
            header == [31, 139]
        },
        "Нужны level.dat и регионы Java Edition"
    );
    Ok(())
}
#[test]
fn map_paths() {
    assert!(map_file("DIM-1/region/r.-1.0.mca"));
    for name in [
        "../level.dat",
        "region/../../r.1.mca",
        "plugins/a.jar",
        "/region/r.0.0.mca",
    ] {
        assert!(!map_file(name))
    }
}
